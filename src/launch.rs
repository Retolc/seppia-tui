//! Form -> argv, dry-run (`plan --gpu-plan`), launch, guards.

use crate::gpu::GpuInfo;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Form {
    pub model_path: String,
    pub model_id: String,
    pub ctx: String,
    pub drafter: String,
    pub drafter_path: Option<String>,
    pub kv_quant: String,
    pub vision: String,
    pub vision_path: Option<String>,
    pub embed_host: String,
    pub kv_grow: bool,
    pub kv_resident: String,
    pub kv_disk: String,
    pub kv_host_budget: String,
    pub moe_host_budget: String,
    pub vram_budget: String,
    pub host: String,
    pub port: u16,
    pub profile: String,
    pub prefill_chunk: Option<String>,
    pub draft_tokens: Option<String>,
    pub min_confidence: Option<String>,
    pub max_batch: String,
    pub checkpoint_slots: String,
    pub extra_args: String,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            model_path: String::new(),
            model_id: String::new(),
            ctx: "262144".into(),
            drafter: "auto".into(),
            drafter_path: None,
            kv_quant: "seal2".into(),
            vision: "dynamic".into(),
            vision_path: None,
            embed_host: "auto".into(),
            kv_grow: true,
            kv_resident: "auto".into(),
            kv_disk: "off".into(),
            kv_host_budget: "auto".into(),
            moe_host_budget: "auto".into(),
            vram_budget: "auto".into(),
            host: "127.0.0.1".into(),
            port: 8003,
            profile: "auto".into(),
            prefill_chunk: None,
            draft_tokens: None,
            min_confidence: None,
            max_batch: "auto".into(),
            checkpoint_slots: "auto".into(),
            extra_args: String::new(),
        }
    }
}

pub const KNOWN_GOOD_FLAGS: &[&str] = &[
    "--quant", "--ctx", "--drafter", "--drafter-path", "--vision", "--vision-path",
    "--embed-host", "--kv-grow", "--kv-resident", "--kv-host-budget", "--vram-budget",
    "--gpu-plan", "--kv-disk", "--device", "--profile", "--prefill-chunk",
    "--moe-host-budget", "--spill-mode", "--vram-reserve", "--draft-tokens",
    "--min-confidence", "--max-batch", "--checkpoint-slots", "--host", "--port",
    "--model-id", "--stats-history", "--no-vision",
];

fn is_supported(supported: Option<&[String]>, flag: &str) -> bool {
    match supported {
        None => true,
        Some(list) => list.iter().any(|f| f == flag),
    }
}

fn push_flag(argv: &mut Vec<String>, supported: Option<&[String]>, flag: &str, value: &str) {
    if is_supported(supported, flag) {
        argv.push(flag.to_string());
        argv.push(value.to_string());
    }
}

pub fn parse_supported_flags(help_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in help_text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("--") {
            let flag = format!("--{}", rest.split(|c: char| c.is_whitespace() || c == ',').next().unwrap_or(""));
            if flag != "--help" && flag != "--help-all" && !flag.ends_with("--") && !out.contains(&flag) {
                out.push(flag);
            }
        }
    }
    out
}

/// Drop flag combinations the engine rejects at argv time — e.g.
/// `--vision-path` cannot be combined with `--vision off`, and a drafter
/// path is meaningless with `--drafter none`. Sanitizing here (not at commit
/// time) keeps the stored form intact: flip vision back on and the path
/// returns, but a launch can never die on an argument conflict.
pub fn sanitize_form(form: &Form) -> Form {
    let mut f = form.clone();
    if f.vision == "off" {
        f.vision_path = None;
    }
    if f.drafter == "none" {
        f.drafter_path = None;
    }
    // The engine rejects --kv-resident with sealed KV formats ("cannot be
    // combined with sealed KV format"): keep the two compatible.
    if f.kv_quant.starts_with("seal") {
        f.kv_resident = "off".into();
    }
    f
}

pub fn engine_argv(form: &Form, supported: Option<&[String]>) -> Vec<String> {
    let form = sanitize_form(form);
    let mut argv = Vec::new();
    if !form.model_path.is_empty() {
        argv.push(form.model_path.clone());
    }
    push_flag(&mut argv, supported, "--ctx", &form.ctx);
    push_flag(&mut argv, supported, "--drafter", &form.drafter);
    if let Some(p) = &form.drafter_path {
        if !p.is_empty() {
            push_flag(&mut argv, supported, "--drafter-path", p);
        }
    }
    // --quant: drafter quant only when a drafter is in play (plan §8).
    let quant = if form.drafter != "none" {
        format!("drafter=int4,kv={}", form.kv_quant)
    } else {
        format!("kv={}", form.kv_quant)
    };
    push_flag(&mut argv, supported, "--quant", &quant);
    if form.vision == "off" {
        if is_supported(supported, "--no-vision") {
            argv.push("--no-vision".into());
        } else {
            // Older builds without --no-vision take --vision off.
            push_flag(&mut argv, supported, "--vision", "off");
        }
    } else {
        push_flag(&mut argv, supported, "--vision", &form.vision);
    }
    if let Some(p) = &form.vision_path {
        if !p.is_empty() {
            push_flag(&mut argv, supported, "--vision-path", p);
        }
    }
    push_flag(&mut argv, supported, "--embed-host", &form.embed_host);
    if is_supported(supported, "--kv-grow") {
        argv.push("--kv-grow".into());
        argv.push(if form.kv_grow { "on".into() } else { "off".into() });
    }
    push_flag(&mut argv, supported, "--kv-resident", &form.kv_resident);
    push_flag(&mut argv, supported, "--kv-host-budget", &form.kv_host_budget);
    push_flag(&mut argv, supported, "--vram-budget", &form.vram_budget);
    push_flag(&mut argv, supported, "--kv-disk", &form.kv_disk);
    push_flag(&mut argv, supported, "--moe-host-budget", &form.moe_host_budget);
    push_flag(&mut argv, supported, "--profile", &form.profile);
    if let Some(v) = &form.prefill_chunk {
        push_flag(&mut argv, supported, "--prefill-chunk", v);
    }
    if let Some(v) = &form.draft_tokens {
        push_flag(&mut argv, supported, "--draft-tokens", v);
    }
    if let Some(v) = &form.min_confidence {
        push_flag(&mut argv, supported, "--min-confidence", v);
    }
    push_flag(&mut argv, supported, "--max-batch", &form.max_batch);
    push_flag(&mut argv, supported, "--checkpoint-slots", &form.checkpoint_slots);
    argv.extend(form.extra_args.split_whitespace().map(str::to_string));
    argv
}

pub fn serve_argv(form: &Form, supported: Option<&[String]>) -> Vec<String> {
    let mut argv = engine_argv(form, supported);
    push_flag(&mut argv, supported, "--host", &form.host);
    push_flag(&mut argv, supported, "--port", &form.port.to_string());
    if !form.model_id.is_empty() {
        push_flag(&mut argv, supported, "--model-id", &form.model_id);
    }
    argv
}

pub fn plan_argv(form: &Form, supported: Option<&[String]>) -> Vec<String> {
    let mut argv = engine_argv(form, supported);
    argv.push("--gpu-plan".into());
    argv
}

pub fn preview_command(form: &Form, supported: Option<&[String]>) -> String {
    let args: Vec<String> = serve_argv(form, supported)
        .into_iter()
        .map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a })
        .collect();
    format!("seppia serve {}", args.join(" "))
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanResult {
    pub feasible: bool,
    pub shortfall_mib: Option<f64>,
    /// KV formats the *selected model* accepts, when the engine rejects the
    /// requested one ("unsupported by model (supported: bf16, fp8, ...)").
    pub model_kv_supported: Option<String>,
    pub raw: String,
}

pub fn parse_plan_output(text: &str, exit_code: i32) -> PlanResult {
    // Only a verdict line determines feasibility. In particular, unrelated
    // warning text containing INFEASIBLE must not veto a valid FEASIBLE line.
    let infeasible = text.lines().any(|line| {
        let verdict = line.trim();
        verdict == "GPU Memory Plan: INFEASIBLE"
            || verdict.strip_prefix("GPU Memory Plan: INFEASIBLE").map_or(false, |rest| {
                rest.starts_with(' ') || rest.starts_with('\t')
            })
    });
    let feasible = exit_code == 0
        && text.lines().any(|line| line.trim() == "GPU Memory Plan: FEASIBLE")
        && !infeasible;
    let shortfall_mib = text
        .split("shortfall=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|s| s.parse::<f64>().ok());
    let model_kv_supported = text
        .split_once("unsupported by model (supported: ")
        .map(|(_, rest)| rest.split(')').next().unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty());
    PlanResult {
        feasible,
        shortfall_mib,
        model_kv_supported,
        raw: text.to_string(),
    }
}

pub fn run_plan(exe: &str, form: &Form, supported: Option<&[String]>) -> PlanResult {
    match Command::new(exe).arg("plan").args(plan_argv(form, supported)).output() {
        Ok(out) => {
            let mut raw = String::from_utf8_lossy(&out.stdout).into_owned();
            raw.push_str(&String::from_utf8_lossy(&out.stderr));
            parse_plan_output(&raw, out.status.code().unwrap_or(-1))
        }
        Err(e) => PlanResult { feasible: false, shortfall_mib: None, model_kv_supported: None, raw: format!("failed to run {exe}: {e}") },
    }
}

/// Probe engine-reported per-model facts: `seppia doctor <model> --json`.
/// Exit status is ignored — a healthy `model` section in stdout is the
/// truth. Any failure (spawn error, no parsable report) is `None`:
/// "unknown", never "unsupported".
pub fn probe_model_facts(exe: &str, model_path: &str) -> Option<crate::capabilities::ModelFacts> {
    let out = Command::new(exe).args(["doctor", model_path, "--json"]).output().ok()?;
    crate::capabilities::parse_doctor_model_json(&String::from_utf8_lossy(&out.stdout))
}

/// The engine's verdict on one speculative backend for one model:
/// `plan --drafter <backend>` validation is headers-only and fails fast.
/// "requested drafter unavailable" or a missing DFlash2 checkpoint is a
/// positive `No`; reaching the memory plan (any verdict) is `Yes`; anything
/// else is `None` (unknown).
pub fn probe_drafter_backend(exe: &str, model_path: &str, backend: &str) -> Option<crate::capabilities::Support> {
    use crate::capabilities::Support;
    let out = Command::new(exe)
        .args(["plan", model_path, "--drafter", backend, "--gpu-plan"])
        .output()
        .ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    if text.contains("requested drafter unavailable") || text.contains("DFlash2 checkpoint unavailable") {
        return Some(Support::No);
    }
    if text.contains("GPU Memory Plan:") {
        return Some(Support::Yes);
    }
    None
}

/// Elicit the model's supported KV formats: request a niche format (`tq3`)
/// the engine either accepts (no list — stays unknown) or rejects while
/// naming every format the model supports. The rejection is the engine's own
/// authority; nothing is guessed.
pub fn probe_model_kv_formats(exe: &str, model_path: &str) -> Option<Vec<String>> {
    let out = Command::new(exe)
        .args(["plan", model_path, "--quant", "kv=tq3", "--gpu-plan"])
        .output()
        .ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    crate::capabilities::parse_kv_supported_list(&text)
}

pub struct RunningChild {
    pub pid: u32,
    pub started: Instant,
    pub stop: Arc<AtomicBool>,
    pub kill_tx: Sender<()>,
    pub watcher: Option<JoinHandle<()>>,
}

impl RunningChild {
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.kill_tx.send(());
    }
}

pub fn spawn_serve(
    exe: &str,
    form: &Form,
    supported: Option<&[String]>,
    log_tx: Sender<String>,
    msg_tx: Sender<crate::app::Msg>,
) -> std::io::Result<RunningChild> {
    let mut cmd = Command::new(exe);
    cmd.arg("serve").args(serve_argv(form, supported)).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let pipes: Vec<Box<dyn std::io::Read + Send>> = [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    for pipe in pipes {
        let tx = log_tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines() {
                if let Ok(line) = line {
                    let _ = tx.send(line);
                }
            }
        });
    }
    // Exit watcher: the child can die on its own (bad args, OOM, crash).
    // Without this the UI keeps claiming "running" over a corpse.
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_app = Arc::clone(&stop);
    let (kill_tx, kill_rx) = channel::<()>();
    let watcher = std::thread::spawn(move || {
        loop {
            if stop.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            match kill_rx.try_recv() {
                Ok(()) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                Err(TryRecvError::Empty) => {}
                Err(_) => return,
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    let _ = msg_tx.send(crate::app::Msg::ChildExit(status.code().unwrap_or(-1)));
                    return;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(300)),
                Err(_) => {
                    let _ = msg_tx.send(crate::app::Msg::ChildExit(-1));
                    return;
                }
            }
        }
    });
    Ok(RunningChild { pid, started: Instant::now(), stop: stop_for_app, kill_tx, watcher: Some(watcher) })
}

pub fn stop_child(running: &mut RunningChild) -> std::io::Result<()> {
    running.request_stop();
    if let Some(handle) = running.watcher.take() {
        let _ = handle.join();
    }
    Ok(())
}

pub fn another_seppia_running() -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq seppia.exe"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("seppia.exe"))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("pgrep").arg("-x").arg("seppia").output().map(|o| o.status.success()).unwrap_or(false)
    }
}

pub fn check_guards(gpu: Option<&GpuInfo>, port_bound: bool, other_running: bool, guard_free_mib: u64) -> Option<String> {
    if other_running {
        return Some("another seppia.exe is already running — stop it first".into());
    }
    if port_bound {
        return Some("port is already bound".into());
    }
    if let Some(gpu) = gpu {
        if !crate::gpu::guard_ok(gpu.free_mib, guard_free_mib) {
            return Some(format!("GPU guard: only {} MiB free (< {} MiB guard)", gpu.free_mib, guard_free_mib));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Form {
        Form {
            model_path: "/models/claude.gguf".into(),
            model_id: "claude".into(),
            ..Default::default()
        }
    }

    #[test]
    fn engine_argv_starts_with_model_and_engine_flags() {
        let argv = engine_argv(&form(), None);
        assert_eq!(argv[0], "/models/claude.gguf");
        assert!(argv.contains(&"--ctx".to_string()));
        assert!(argv.contains(&"262144".to_string()));
        assert!(argv.contains(&"--drafter".to_string()));
        assert!(argv.contains(&"drafter=int4,kv=seal2".to_string()));
        assert!(!argv.contains(&"--host".to_string()));
    }

    #[test]
    fn serve_argv_adds_host_port_model_id() {
        let argv = serve_argv(&form(), None);
        assert!(argv.contains(&"--host".to_string()));
        assert!(argv.contains(&"--port".to_string()));
        assert!(argv.contains(&"8003".to_string()));
        assert!(argv.contains(&"--model-id".to_string()));
        assert!(argv.contains(&"claude".to_string()));
    }

    #[test]
    fn plan_argv_is_engine_plus_gpu_plan() {
        let argv = plan_argv(&form(), None);
        assert_eq!(argv.last().unwrap(), "--gpu-plan");
        assert!(!argv.contains(&"--host".to_string()));
    }

    #[test]
    fn drafter_none_uses_kv_only_quant_and_no_vision() {
        let f = Form { drafter: "none".into(), vision: "off".into(), ..form() };
        let argv = engine_argv(&f, None);
        assert!(argv.contains(&"kv=seal2".to_string()));
        assert!(argv.contains(&"--no-vision".to_string()));
        // Fallback list must also keep --no-vision.
        let supported: Vec<String> = KNOWN_GOOD_FLAGS.iter().map(|s| s.to_string()).collect();
        let argv = engine_argv(&f, Some(&supported));
        assert!(argv.contains(&"--no-vision".to_string()));
    }

    #[test]
    fn draft_tokens_emitted_when_set() {
        let f = Form { draft_tokens: Some("2".into()), ..form() };
        let argv = engine_argv(&f, None);
        let pos = argv.iter().position(|a| a == "--draft-tokens").unwrap();
        assert_eq!(argv[pos + 1], "2");
        // Unset (None) omits the flag entirely.
        assert!(!engine_argv(&form(), None).contains(&"--draft-tokens".to_string()));
    }

    #[test]
    fn extra_args_appended_verbatim() {
        let f = Form { extra_args: "--spill-mode hybrid --device 0".into(), ..form() };
        let argv = serve_argv(&f, None);
        assert!(argv.contains(&"--spill-mode".to_string()));
        assert!(argv.contains(&"hybrid".to_string()));
    }

    #[test]
    fn unsupported_flags_are_filtered() {
        let supported = vec!["--ctx".to_string()];
        let argv = engine_argv(&form(), Some(&supported));
        assert!(argv.contains(&"--ctx".to_string()));
        assert!(!argv.contains(&"--drafter".to_string()));
    }

    #[test]
    fn sanitize_drops_paths_conflicting_with_master_flags() {
        let f = Form {
            vision: "off".into(),
            vision_path: Some("/m/mmproj.gguf".into()),
            drafter: "none".into(),
            drafter_path: Some("/m/dflash.gguf".into()),
            ..form()
        };
        let s = sanitize_form(&f);
        assert_eq!(s.vision_path, None);
        assert_eq!(s.drafter_path, None);
        // The stored form is untouched by sanitizing.
        assert_eq!(f.vision_path.as_deref(), Some("/m/mmproj.gguf"));
    }

    #[test]
    fn engine_argv_never_emits_vision_path_with_vision_off() {
        let f = Form { vision: "off".into(), vision_path: Some("/m/mmproj.gguf".into()), ..form() };
        let argv = engine_argv(&f, None);
        assert!(argv.contains(&"--no-vision".to_string()));
        assert!(!argv.contains(&"--vision-path".to_string()));
        // With vision on, the path is emitted again.
        let g = Form { vision: "dynamic".into(), vision_path: Some("/m/mmproj.gguf".into()), ..form() };
        let argv = engine_argv(&g, None);
        let pos = argv.iter().position(|a| a == "--vision-path").unwrap();
        assert_eq!(argv[pos + 1], "/m/mmproj.gguf");
    }

    #[test]
    fn kv_resident_is_dropped_with_sealed_kv() {
        let f = Form { kv_quant: "seal4".into(), kv_resident: "auto".into(), ..form() };
        let argv = engine_argv(&f, None);
        let pos = argv.iter().position(|a| a == "--kv-resident").unwrap();
        assert_eq!(argv[pos + 1], "off");
        // Unsealed KV keeps the user's resident choice.
        let g = Form { kv_quant: "int8".into(), kv_resident: "auto".into(), ..form() };
        let argv = engine_argv(&g, None);
        let pos = argv.iter().position(|a| a == "--kv-resident").unwrap();
        assert_eq!(argv[pos + 1], "auto");
    }

    #[test]
    fn engine_argv_drops_drafter_path_when_drafter_none() {
        let f = Form { drafter: "none".into(), drafter_path: Some("/m/dflash.gguf".into()), ..form() };
        let argv = engine_argv(&f, None);
        assert!(!argv.contains(&"--drafter-path".to_string()));
    }

    #[test]
    fn parses_infeasible_with_shortfall() {
        let raw = "GPU Memory Plan: INFEASIBLE (insufficient VRAM)\n  requested_kv_format=seal2 ctx=0 shortfall=14230.4 MiB\n";
        let r = parse_plan_output(raw, 2);
        assert!(!r.feasible);
        assert_eq!(r.shortfall_mib, Some(14230.4));
    }

    #[test]
    fn parses_feasible() {
        let r = parse_plan_output("GPU Memory Plan: FEASIBLE\n", 0);
        assert!(r.feasible);
        assert_eq!(r.shortfall_mib, None);
    }

    #[test]
    fn no_verdict_exit_two_is_infeasible() {
        assert!(!parse_plan_output("boom", 2).feasible);
    }

    #[test]
    fn feasible_verdict_requires_zero_exit() {
        assert!(!parse_plan_output("GPU Memory Plan: FEASIBLE\n", 2).feasible);
    }

    #[test]
    fn unknown_plan_output_is_not_feasible() {
        assert!(!parse_plan_output("GPU Memory Plan: unknown\n", 0).feasible);
    }

    #[test]
    fn verdict_must_be_a_complete_output_line() {
        assert!(!parse_plan_output("warning: GPU Memory Plan: FEASIBLE\n", 0).feasible);
    }

    #[test]
    fn unrelated_infeasible_text_does_not_override_feasible_verdict() {
        let raw = "warning: INFEASIBLE\nGPU Memory Plan: FEASIBLE\n";
        assert!(parse_plan_output(raw, 0).feasible);
    }

    #[test]
    fn parses_per_model_supported_kv_list() {
        let raw = "GPU Memory Plan: INFEASIBLE (requested kv format 'fp4' is unsupported by model (supported: bf16, fp8, int8, seal4, seal42, seal3, seal2))\n";
        let r = parse_plan_output(raw, 1);
        assert!(!r.feasible);
        assert_eq!(
            r.model_kv_supported.as_deref(),
            Some("bf16, fp8, int8, seal4, seal42, seal3, seal2")
        );
        // A plain verdict carries no model-kv hint.
        assert_eq!(parse_plan_output("GPU Memory Plan: FEASIBLE\n", 0).model_kv_supported, None);
    }

    #[test]
    fn parses_supported_flags_from_help() {
        let flags = parse_supported_flags("options:\n  --ctx N|auto\n  --drafter {auto,none}\n  --help            show\n");
        assert!(flags.contains(&"--ctx".to_string()));
        assert!(flags.contains(&"--drafter".to_string()));
        assert!(!flags.contains(&"--help".to_string()));
    }

    #[test]
    fn capability_probe_failure_is_unknown_not_unsupported() {
        // A spawn error must surface as None ("unknown"), so callers never
        // treat a failed probe as proof the model lacks a capability.
        assert!(probe_model_facts("definitely-not-a-seppia-binary", "/m/model.gguf").is_none());
    }

    #[test]
    fn guards_block_on_low_free_vram() {
        let gpu = GpuInfo { name: "Test GPU".into(), total_mib: 16384, used_mib: 12900, free_mib: 3484 };
        assert!(check_guards(Some(&gpu), false, false, 14000).is_some());
    }

    #[test]
    fn guards_block_on_port_and_other_process() {
        assert!(check_guards(None, true, false, 14000).is_some());
        assert!(check_guards(None, false, true, 14000).is_some());
        assert!(check_guards(None, false, false, 14000).is_none());
    }
}
