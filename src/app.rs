//! App state: selected model, form, panes, background-message handling.

use crate::config::{config_path, effective_model_roots, exe_file_path, resolve_exe, save_config, Settings};
use crate::launch::{parse_supported_flags, KNOWN_GOOD_FLAGS};
use crate::discovery::{scan_roots, template_for, ModelEntry};
use crate::gpu::{budget_arg, probe_nvidia_smi, GpuInfo};
use crate::http::{get_json, snapshot_from_json, HealthSnapshot};
use crate::keys::Pane;
use crate::launch::{run_plan, spawn_serve, stop_child, PlanResult, RunningChild};
use crate::launch::Form;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

pub enum Msg {
    Log(String),
    Plan(PlanResult),
    Health(HealthSnapshot),
    Gpu(GpuInfo),
    ChildExit(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    ModelId,
    Ctx,
    Drafter,
    DrafterPath,
    KvQuant,
    Vision,
    VisionPath,
    EmbedHost,
    KvGrow,
    KvResident,
    KvDisk,
    KvHostBudget,
    MoeHostBudget,
    VramBudget,
    Host,
    Port,
    Profile,
    PrefillChunk,
    DraftTokens,
    MinConfidence,
    MaxBatch,
    CheckpointSlots,
    ExtraArgs,
}

pub fn configure_fields() -> &'static [Field] {
    &[
        Field::ModelId, Field::Ctx, Field::Drafter, Field::DrafterPath, Field::KvQuant,
        Field::Vision, Field::VisionPath, Field::EmbedHost, Field::KvGrow, Field::KvResident,
        Field::KvDisk, Field::KvHostBudget, Field::MoeHostBudget, Field::VramBudget,
        Field::Host, Field::Port, Field::Profile, Field::PrefillChunk, Field::DraftTokens,
        Field::MinConfidence, Field::MaxBatch, Field::CheckpointSlots, Field::ExtraArgs,
    ]
}

pub fn field_label(field: Field) -> &'static str {
    match field {
        Field::ModelId => "model-id",
        Field::Ctx => "context",
        Field::Drafter => "drafter",
        Field::DrafterPath => "drafter-path",
        Field::KvQuant => "KV quant",
        Field::Vision => "vision",
        Field::VisionPath => "vision-path",
        Field::EmbedHost => "embed-host",
        Field::KvGrow => "kv-grow",
        Field::KvResident => "kv-resident",
        Field::KvDisk => "kv-disk",
        Field::KvHostBudget => "kv-host-budget",
        Field::MoeHostBudget => "moe-host-budget",
        Field::VramBudget => "vram-budget",
        Field::Host => "host",
        Field::Port => "port",
        Field::Profile => "profile",
        Field::PrefillChunk => "prefill-chunk",
        Field::DraftTokens => "draft-tokens",
        Field::MinConfidence => "min-confidence",
        Field::MaxBatch => "max-batch",
        Field::CheckpointSlots => "checkpoint-slots",
        Field::ExtraArgs => "extra-args",
    }
}

pub fn field_value(form: &Form, field: Field) -> String {
    match field {
        Field::ModelId => form.model_id.clone(),
        Field::Ctx => form.ctx.clone(),
        Field::Drafter => form.drafter.clone(),
        Field::DrafterPath => form.drafter_path.clone().unwrap_or_default(),
        Field::KvQuant => form.kv_quant.clone(),
        Field::Vision => form.vision.clone(),
        Field::VisionPath => form.vision_path.clone().unwrap_or_default(),
        Field::EmbedHost => form.embed_host.clone(),
        Field::KvGrow => if form.kv_grow { "on" } else { "off" }.to_string(),
        Field::KvResident => form.kv_resident.clone(),
        Field::KvDisk => form.kv_disk.clone(),
        Field::KvHostBudget => form.kv_host_budget.clone(),
        Field::MoeHostBudget => form.moe_host_budget.clone(),
        Field::VramBudget => form.vram_budget.clone(),
        Field::Host => form.host.clone(),
        Field::Port => form.port.to_string(),
        Field::Profile => form.profile.clone(),
        Field::PrefillChunk => form.prefill_chunk.clone().unwrap_or_default(),
        Field::DraftTokens => form.draft_tokens.clone().unwrap_or_default(),
        Field::MinConfidence => form.min_confidence.clone().unwrap_or_default(),
        Field::MaxBatch => form.max_batch.clone(),
        Field::CheckpointSlots => form.checkpoint_slots.clone(),
        Field::ExtraArgs => form.extra_args.clone(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsField {
    BudgetMode,
    BudgetPercent,
    BudgetMib,
    ReserveMib,
    GuardFreeMib,
    Host,
    Port,
    SeppiaExe,
    KvHostBudget,
    MoeHostBudget,
    Profile,
    PrefillChunk,
    ModelRoots,
}

pub fn settings_fields() -> &'static [SettingsField] {
    &[
        SettingsField::BudgetMode, SettingsField::BudgetPercent, SettingsField::BudgetMib,
        SettingsField::ReserveMib, SettingsField::GuardFreeMib, SettingsField::Host,
        SettingsField::Port, SettingsField::SeppiaExe, SettingsField::KvHostBudget,
        SettingsField::MoeHostBudget, SettingsField::Profile, SettingsField::PrefillChunk,
        SettingsField::ModelRoots,
    ]
}

pub fn settings_label(field: SettingsField) -> &'static str {
    match field {
        SettingsField::BudgetMode => "budget-mode",
        SettingsField::BudgetPercent => "budget-percent",
        SettingsField::BudgetMib => "budget-mib",
        SettingsField::ReserveMib => "reserve-mib",
        SettingsField::GuardFreeMib => "guard-free-mib",
        SettingsField::Host => "host",
        SettingsField::Port => "port",
        SettingsField::SeppiaExe => "seppia-exe",
        SettingsField::KvHostBudget => "kv-host-budget",
        SettingsField::MoeHostBudget => "moe-host-budget",
        SettingsField::Profile => "profile",
        SettingsField::PrefillChunk => "prefill-chunk",
        SettingsField::ModelRoots => "model-roots",
    }
}

pub fn settings_value(settings: &Settings, field: SettingsField) -> String {
    match field {
        SettingsField::BudgetMode => settings.budget_mode.clone(),
        SettingsField::BudgetPercent => settings.budget_percent.to_string(),
        SettingsField::BudgetMib => settings.budget_mib.to_string(),
        SettingsField::ReserveMib => settings.reserve_mib.to_string(),
        SettingsField::GuardFreeMib => settings.guard_free_mib.to_string(),
        SettingsField::Host => settings.host.clone(),
        SettingsField::Port => settings.port.to_string(),
        SettingsField::SeppiaExe => settings.seppia_exe.clone().unwrap_or_default(),
        SettingsField::KvHostBudget => settings.kv_host_budget.clone(),
        SettingsField::MoeHostBudget => settings.moe_host_budget.clone(),
        SettingsField::Profile => settings.profile.clone(),
        SettingsField::PrefillChunk => settings.prefill_chunk.clone().unwrap_or_default(),
        SettingsField::ModelRoots => settings.model_roots.join(", "),
    }
}

pub struct EditState {
    pub field: Field,
    pub buffer: String,
}

/// KV quant formats accepted by `seppia serve --quant kv=...` (authoritative
/// list from the engine's `--help-all`). `nvfp4` is vision-tower-only in the
/// engine; it is deliberately absent here.
pub const KV_QUANTS: &[&str] = &[
    "bf16", "fp8", "int8", "k8v4", "int4", "fp4", "tq4", "tq3", "seal4", "seal42", "seal3", "seal2",
];

/// Option values for a field that has a fixed choice set (dropdown fields).
/// `None` means free-text (opened as an inline edit instead).
pub fn field_options(field: Field) -> Option<Vec<String>> {
    let opts: &[&str] = match field {
        Field::Ctx => &["auto", "4096", "8192", "16384", "32768", "65536", "131072", "262144", "524288", "1048576"],
        Field::Drafter => &["auto", "none", "dspark", "dflash2", "mtp", "suffix", "hybrid"],
        Field::KvQuant => KV_QUANTS,
        Field::Vision => &["auto", "on", "off", "resident", "dynamic"],
        Field::EmbedHost => &["auto", "on", "off"],
        Field::KvResident => &["auto", "off", "4096", "16384", "65536"],
        Field::KvDisk => &["off", "auto"],
        Field::KvHostBudget => &["auto", "off", "4G", "8G", "16G"],
        Field::MoeHostBudget => &["auto", "off", "4G", "8G", "16G"],
        Field::Profile => &["auto", "3090", "4090", "5090", "none"],
        Field::MaxBatch => &["auto", "1", "2", "4", "8"],
        Field::CheckpointSlots => &["auto", "0", "1", "2", "4"],
        Field::DraftTokens => &["(none)", "1", "2", "3", "4", "6", "8"],
        // VramBudget is auto<->computed-budget; built at open time.
        Field::VramBudget => return None,
        Field::KvGrow | Field::ModelId | Field::DrafterPath | Field::VisionPath | Field::PrefillChunk
        | Field::MinConfidence | Field::Host | Field::Port | Field::ExtraArgs => return None,
    };
    Some(opts.iter().map(|s| s.to_string()).collect())
}

/// Fields that are meaningless in the current form state: the engine rejects
/// them combined with their master flag, so the pane shows `(n/a)` and Enter
/// refuses to edit them until the master flag changes.
pub fn field_disabled(form: &Form, field: Field) -> bool {
    match field {
        Field::VisionPath => form.vision == "off",
        Field::DrafterPath => form.drafter == "none",
        Field::KvResident => form.kv_quant.starts_with("seal"),
        _ => false,
    }
}

/// Dropdown shown under a Configure field when Enter is pressed.
#[derive(Clone, Debug)]
pub struct Dropdown {
    pub field: Field,
    pub options: Vec<String>,
    pub selected: usize,
}

pub struct SettingsEdit {
    pub field: SettingsField,
    pub buffer: String,
}

pub struct App {
    pub settings: Settings,
    pub exe: String,
    pub supported: Option<Vec<String>>,
    pub models: Vec<ModelEntry>,
    pub selected: usize,
    pub form: Form,
    pub field_index: usize,
    pub pane: Pane,
    pub log: Vec<String>,
    pub plan: Option<PlanResult>,
    pub dirty: bool,
    pub health: HealthSnapshot,
    pub gpu: Option<GpuInfo>,
    pub running: Option<RunningChild>,
    pub status: String,
    pub help: bool,
    pub editing: Option<EditState>,
    pub dropdown: Option<Dropdown>,
    /// True while a saved profile owns the form's memory fields.
    pub profile_active: bool,
    pub settings_index: usize,
    pub settings_editing: Option<SettingsEdit>,
    pub profiles_index: usize,
    pub monitor_stop: Arc<AtomicBool>,
    pub monitor_handle: Option<JoinHandle<()>>,
    pub rx: Receiver<Msg>,
    pub log_rx: Receiver<String>,
    pub log_tx: Sender<String>,
    pub msg_tx: Sender<Msg>,
    pub quit: bool,
}

fn cycle_in(options: &[&str], current: &str) -> String {
    let idx = options.iter().position(|o| *o == current).unwrap_or(0);
    options[(idx + 1) % options.len()].to_string()
}

impl App {
    pub fn new(settings: Settings, exe: String, supported: Option<Vec<String>>) -> Self {
        let (msg_tx, rx) = channel();
        let (log_tx, log_rx) = channel();
        let mut app = Self {
            settings,
            exe,
            supported,
            models: Vec::new(),
            selected: 0,
            form: Form::default(),
            field_index: 0,
            pane: Pane::Models,
            log: Vec::new(),
            plan: None,
            dirty: false,
            health: HealthSnapshot::default(),
            gpu: None,
            running: None,
            status: "idle".into(),
            help: false,
            editing: None,
            dropdown: None,
            profile_active: false,
            settings_index: 0,
            settings_editing: None,
            profiles_index: 0,
            monitor_stop: Arc::new(AtomicBool::new(false)),
            monitor_handle: None,
            rx,
            log_rx,
            log_tx,
            msg_tx,
            quit: false,
        };
        app.gpu = probe_nvidia_smi();
        app.rescan();
        app
    }

    pub fn supported_ref(&self) -> Option<&[String]> {
        self.supported.as_deref()
    }

    pub fn push_log(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > 2000 {
            self.log.drain(..self.log.len() - 2000);
        }
    }

    fn apply_settings(&mut self) {
        self.form.host = self.settings.host.clone();
        self.form.port = self.settings.port;
        self.form.profile = self.settings.profile.clone();
        self.form.prefill_chunk = self.settings.prefill_chunk.clone();
        // A loaded profile is authoritative for its memory fields: global
        // settings must not stomp them (a GPU refresh silently reverted a
        // profile's moe-host-budget off -> auto).
        if !self.profile_active {
            self.form.kv_host_budget = self.settings.kv_host_budget.clone();
            self.form.moe_host_budget = self.settings.moe_host_budget.clone();
            self.form.vram_budget = budget_arg(
                &self.settings.budget_mode,
                self.settings.budget_percent,
                self.settings.budget_mib,
                self.gpu.as_ref().map(|g| g.total_mib),
            );
        }
    }

    pub fn rescan(&mut self) {
        // Explicit model-roots win; otherwise fall back to the engine's
        // own `models/` folder derived from the resolved exe location.
        let roots = effective_model_roots(&self.settings, &self.exe);
        self.models = scan_roots(&roots);
        self.selected = 0;
        self.profile_active = false;
        if let Some(entry) = self.models.first() {
            self.form = template_for(entry);
            self.apply_settings();
        } else if exe_file_path(&self.exe).map_or(false, |p| p.is_file()) {
            let scanned: Vec<String> = roots.iter().map(|r| r.to_string_lossy().into_owned()).collect();
            self.status = format!(
                "no models in {} — set Settings → model-roots (s) for your model folders",
                scanned.join(", ")
            );
        } else {
            // Root cause of the empty list: no concrete engine binary was
            // found, so no default `models/` root could be derived.
            self.status = "no models — seppia binary not found: set Settings → seppia-exe (s) or SEPPIA_EXE (models then default to <seppia>/models)".into();
        }
        self.dirty = true;
        self.plan = None;
    }

    /// Re-detect `seppia serve --help-all` flags for the current exe.
    fn redetect_supported(&mut self) {
        let detected = std::process::Command::new(&self.exe)
            .arg("serve")
            .arg("--help-all")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| {
                let flags = parse_supported_flags(&String::from_utf8_lossy(&out.stdout));
                if flags.is_empty() { None } else { Some(flags) }
            });
        self.supported = detected.or_else(|| Some(KNOWN_GOOD_FLAGS.iter().map(|s| s.to_string()).collect()));
    }

    pub fn select_model(&mut self, index: usize) {
        if let Some(entry) = self.models.get(index) {
            self.form = template_for(entry);
            self.profile_active = false;
            self.apply_settings();
            self.dirty = true;
            self.plan = None;
        }
    }

    pub fn drain_msgs(&mut self) {
        while let Ok(line) = self.log_rx.try_recv() {
            self.push_log(line);
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(line) => self.push_log(line),
                Msg::Plan(result) => {
                    // Dry-run only reports; `l` / `!` launch immediately
                    // with no gate (owner override).
                    self.plan = Some(result.clone());
                    self.dirty = false;
                    let mut status = if result.feasible {
                        "plan: FEASIBLE".to_string()
                    } else {
                        format!("plan: INFEASIBLE{}", result.shortfall_mib.map_or(String::new(), |s| format!(" (shortfall {s} MiB)")))
                    };
                    // KV formats are per-model: show what this model accepts
                    // so a rejected kv choice explains itself.
                    if let Some(kv) = &result.model_kv_supported {
                        status.push_str(&format!(" — model supports kv: {kv}"));
                    }
                    self.status = status;
                }
                Msg::Health(snapshot) => self.health = snapshot,
                Msg::ChildExit(code) => {
                    // The child died on its own: stop claiming "running".
                    self.running = None;
                    self.status = if code == 0 {
                        "seppia exited".into()
                    } else {
                        format!("seppia exited with code {code} — see log")
                    };
                    self.health = HealthSnapshot::default();
                    // Name the facts behind a VRAM death: what is free now,
                    // and which process is holding the rest.
                    let free = probe_nvidia_smi().map_or_else(|| "unknown".to_string(), |g| format!("{} MiB", g.free_mib));
                    let mut diag = format!("gpu free now: {free}");
                    let holders = crate::gpu::gpu_holders();
                    if !holders.is_empty() {
                        let named: Vec<String> = holders.iter().map(|(p, n)| format!("{n} (pid {p})")).collect();
                        diag.push_str(&format!("; vram held by: {}", named.join(", ")));
                    }
                    self.push_log(diag);
                }
                Msg::Gpu(info) => {
                    self.gpu = Some(info);
                    self.apply_settings();
                }
            }
        }
    }

    pub fn do_dry_run(&mut self) {
        let exe = self.exe.clone();
        let form = self.form.clone();
        let supported = self.supported.clone();
        let tx = self.msg_tx.clone();
        std::thread::spawn(move || {
            // Refresh GPU facts first: free VRAM changes behind our back when
            // other apps load models, and the plan verdict depends on it.
            if let Some(gpu) = probe_nvidia_smi() {
                let _ = tx.send(Msg::Gpu(gpu));
            }
            let result = run_plan(&exe, &form, supported.as_deref());
            let _ = tx.send(Msg::Plan(result));
        });
        self.status = "dry-run running…".into();
    }

    fn start_monitor(&mut self) {
        self.monitor_stop.store(false, Ordering::SeqCst);
        let stop = Arc::clone(&self.monitor_stop);
        let tx = self.msg_tx.clone();
        let host = self.form.host.clone();
        let port = self.form.port;
        self.monitor_handle = Some(std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let mut snap = HealthSnapshot::default();
                // Short timeouts keep `q`/Ctrl+C responsive: the join waits
                // for at most one in-flight probe.
                if let Some(v) = get_json(&host, port, "/health", Duration::from_millis(800)) {
                    snap = snapshot_from_json(&v);
                }
                if let Some(v) = get_json(&host, port, "/v1/stats", Duration::from_millis(800)) {
                    let stats = snapshot_from_json(&v);
                    if stats.model_id.is_some() {
                        snap.model_id = stats.model_id;
                    }
                    if stats.kv_format.is_some() {
                        snap.kv_format = stats.kv_format;
                    }
                    if stats.drafter_kind.is_some() {
                        snap.drafter_kind = stats.drafter_kind;
                    }
                    if stats.waiting.is_some() {
                        snap.waiting = stats.waiting;
                    }
                    if stats.running.is_some() {
                        snap.running = stats.running;
                    }
                    if stats.ready {
                        snap.ready = true;
                    }
                }
                if snap != HealthSnapshot::default() {
                    let _ = tx.send(Msg::Health(snap));
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }));
    }

    pub fn do_launch(&mut self, _override_plan: bool) {
        // No safeguards (owner override): launch immediately, no dry-run
        // gate, no GPU/port/other-process checks. `d` remains a manual
        // dry-run only.
        if self.running.is_some() {
            self.status = "already running".into();
            return;
        }
        // Refresh GPU facts before spawning (not a gate, just truth): the
        // startup probe goes stale the moment another app loads a model.
        if let Some(gpu) = probe_nvidia_smi() {
            self.gpu = Some(gpu);
            self.apply_settings();
        }
        // Log the exact argv that is about to run, so any future failure
        // report contains the truth about what was executed.
        self.push_log(format!(
            "launch argv: {} {}",
            self.exe,
            crate::launch::serve_argv(&self.form, self.supported_ref()).join(" ")
        ));
        match spawn_serve(&self.exe, &self.form, self.supported_ref(), self.log_tx.clone(), self.msg_tx.clone()) {
            Ok(running) => {
                let pid = running.pid;
                self.running = Some(running);
                self.start_monitor();
                self.status = format!("running (pid {pid})");
                self.dirty = false;
            }
            Err(e) => self.status = format!("launch failed: {e}"),
        }
    }

    pub fn do_stop(&mut self) {
        self.monitor_stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.monitor_handle.take() {
            let _ = handle.join();
        }
        if let Some(mut running) = self.running.take() {
            let _ = stop_child(&mut running);
            self.status = "stopped".into();
        }
        // The monitor only emits non-default snapshots, so clear the pane
        // here instead of leaving a stale "running" health line behind.
        self.health = HealthSnapshot::default();
    }

    pub fn save_settings(&mut self) {
        if let Err(e) = save_config(&config_path(), &self.settings) {
            self.status = format!("save settings failed: {e}");
        }
    }

    pub fn save_profile(&mut self) {
        let name = if self.form.model_id.is_empty() {
            format!("profile-{}", self.settings.profiles.len() + 1)
        } else {
            self.form.model_id.clone()
        };
        self.settings.profiles.retain(|p| p.name != name);
        self.settings.profiles.push(crate::config::SavedProfile { name: name.clone(), form: self.form.clone() });
        self.save_settings();
        self.status = format!("saved profile {name}");
    }

    pub fn load_profile(&mut self, index: usize) {
        let Some(profile) = self.settings.profiles.get(index).cloned() else { return };
        let mut form = profile.form.clone();
        // Built-in profiles carry no absolute path: resolve the model from
        // discovery by id so the profile works on any machine.
        if form.model_path.is_empty() {
            match self.models.iter().find(|m| m.model_id == form.model_id) {
                Some(entry) => {
                    let tpl = crate::discovery::template_for(entry);
                    form.model_path = tpl.model_path;
                    if form.drafter != "none" {
                        form.drafter_path = tpl.drafter_path;
                    }
                    if form.vision != "off" {
                        form.vision_path = tpl.vision_path;
                    }
                }
                None => {
                    self.status = format!(
                        "profile {} — model {} not found, press r to rescan",
                        profile.name, profile.form.model_id
                    );
                    return;
                }
            }
        }
        self.form = form;
        self.profile_active = true;
        self.dirty = true;
        self.plan = None;
        self.pane = Pane::Configure;
        self.status = format!("loaded profile {}", profile.name);
    }

    pub fn delete_profile(&mut self, index: usize) {
        let Some(name) = self.settings.profiles.get(index).map(|p| p.name.clone()) else {
            return;
        };
        self.settings.profiles.remove(index);
        // Keep the cursor on a valid row after the list shrinks.
        self.profiles_index = self.profiles_index.min(self.settings.profiles.len().saturating_sub(1));
        self.save_settings();
        self.status = format!("deleted profile {name}");
    }

    /// Options for a dropdown, with the auto<->budget pair built live for
    /// VramBudget (it depends on settings + detected GPU).
    fn dropdown_options(&self, field: Field) -> Option<Vec<String>> {
        if field == Field::VramBudget {
            let budget = budget_arg(
                &self.settings.budget_mode,
                self.settings.budget_percent,
                self.settings.budget_mib,
                self.gpu.as_ref().map(|g| g.total_mib),
            );
            // Without a detected GPU the budget collapses to "auto"; don't
            // show it twice.
            let mut opts = vec!["auto".to_string()];
            if budget != "auto" {
                opts.push(budget);
            }
            return Some(opts);
        }
        field_options(field)
    }

    /// Enter/Space on a Configure field: toggle bools, open the dropdown for
    /// choice fields, or start an inline text edit for free-text fields.
    fn activate_field(&mut self) {
        let field = configure_fields()[self.field_index % configure_fields().len()];
        if field_disabled(&self.form, field) {
            self.status = match field {
                Field::VisionPath => "vision-path is n/a while vision=off — set vision first".to_string(),
                Field::DrafterPath => "drafter-path is n/a while drafter=none — set drafter first".to_string(),
                Field::KvResident => "kv-resident is n/a with sealed KV — switch kv-quant off seal*".to_string(),
                _ => String::new(),
            };
            return;
        }
        if field == Field::KvGrow {
            self.form.kv_grow = !self.form.kv_grow;
            self.dirty = true;
            self.plan = None;
            return;
        }
        if let Some(options) = self.dropdown_options(field) {
            let current = field_value(&self.form, field);
            let shown = if field == Field::DraftTokens && current.is_empty() { "(none)".to_string() } else { current };
            let selected = options.iter().position(|o| *o == shown).unwrap_or(0);
            self.dropdown = Some(Dropdown { field, options, selected });
            return;
        }
        self.editing = Some(EditState { field, buffer: field_value(&self.form, field) });
    }

    fn commit_dropdown(&mut self) {
        let Some(drop) = self.dropdown.take() else { return };
        let Some(option) = drop.options.get(drop.selected) else { return };
        let value = if option == "(none)" { String::new() } else { option.clone() };
        match drop.field {
            Field::Ctx => self.form.ctx = value,
            Field::Drafter => self.form.drafter = value,
            Field::KvQuant => self.form.kv_quant = value,
            Field::Vision => self.form.vision = value,
            Field::EmbedHost => self.form.embed_host = value,
            Field::KvResident => self.form.kv_resident = value,
            Field::KvDisk => self.form.kv_disk = value,
            Field::KvHostBudget => self.form.kv_host_budget = value,
            Field::MoeHostBudget => self.form.moe_host_budget = value,
            Field::VramBudget => self.form.vram_budget = value,
            Field::Profile => self.form.profile = value,
            Field::MaxBatch => self.form.max_batch = value,
            Field::CheckpointSlots => self.form.checkpoint_slots = value,
            Field::DraftTokens => self.form.draft_tokens = if value.is_empty() { None } else { Some(value) },
            _ => {}
        }
        self.dirty = true;
        self.plan = None;
    }

    fn commit_edit(&mut self) {
        let Some(edit) = self.editing.take() else { return };
        let value = edit.buffer;
        match edit.field {
            Field::ModelId => self.form.model_id = value,
            Field::DrafterPath => self.form.drafter_path = if value.is_empty() { None } else { Some(value) },
            Field::VisionPath => self.form.vision_path = if value.is_empty() { None } else { Some(value) },
            Field::PrefillChunk => self.form.prefill_chunk = if value.is_empty() { None } else { Some(value) },
            Field::DraftTokens => self.form.draft_tokens = if value.is_empty() { None } else { Some(value) },
            Field::MinConfidence => self.form.min_confidence = if value.is_empty() { None } else { Some(value) },
            Field::Host => self.form.host = value,
            Field::Port => {
                if let Ok(p) = value.parse::<u16>() {
                    self.form.port = p;
                } else {
                    self.status = format!("invalid port: {value}");
                }
            }
            Field::ExtraArgs => self.form.extra_args = value,
            _ => {}
        }
        self.dirty = true;
        self.plan = None;
    }

    fn settings_cycle(&mut self) {
        let field = settings_fields()[self.settings_index % settings_fields().len()];
        let current = settings_value(&self.settings, field);
        match field {
            SettingsField::BudgetMode => self.settings.budget_mode = cycle_in(&["percent", "absolute", "auto"], &current),
            SettingsField::BudgetPercent => self.settings.budget_percent = (self.settings.budget_percent + 5).min(100),
            SettingsField::BudgetMib => self.settings.budget_mib += 256,
            SettingsField::ReserveMib => self.settings.reserve_mib += 64,
            SettingsField::GuardFreeMib => self.settings.guard_free_mib += 500,
            SettingsField::KvHostBudget => self.settings.kv_host_budget = cycle_in(&["auto", "off", "4G", "8G", "16G"], &current),
            SettingsField::MoeHostBudget => self.settings.moe_host_budget = cycle_in(&["auto", "off", "4G", "8G", "16G"], &current),
            SettingsField::Profile => self.settings.profile = cycle_in(&["auto", "3090", "4090", "5090", "none"], &current),
            SettingsField::Host | SettingsField::Port | SettingsField::SeppiaExe | SettingsField::PrefillChunk
            | SettingsField::ModelRoots => {
                self.settings_editing = Some(SettingsEdit { field, buffer: current });
                return;
            }
        }
        self.apply_settings();
        self.save_settings();
    }

    fn commit_settings_edit(&mut self) {
        let Some(edit) = self.settings_editing.take() else { return };
        let value = edit.buffer;
        match edit.field {
            SettingsField::Host => self.settings.host = value,
            SettingsField::Port => {
                if let Ok(p) = value.parse::<u16>() {
                    self.settings.port = p;
                } else {
                    self.status = format!("invalid port: {value}");
                }
            }
            SettingsField::SeppiaExe => self.settings.seppia_exe = if value.is_empty() { None } else { Some(value) },
            SettingsField::PrefillChunk => self.settings.prefill_chunk = if value.is_empty() { None } else { Some(value) },
            SettingsField::ModelRoots => {
                // Comma-separated list of base folders to scan for *.gguf.
                self.settings.model_roots = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            _ => {}
        }
        self.apply_settings();
        self.save_settings();
        if edit.field == SettingsField::SeppiaExe {
            // Changing the engine must take effect immediately: re-resolve,
            // re-detect flags, and rescan so <seppia>/models appears.
            self.exe = resolve_exe(&self.settings);
            self.redetect_supported();
            self.rescan();
        } else if edit.field == SettingsField::ModelRoots {
            self.rescan();
        }
    }

    fn move_pane(&mut self, delta: i32) {
        let panes = [Pane::Models, Pane::Configure, Pane::Preview, Pane::Settings, Pane::Profiles];
        let idx = panes.iter().position(|p| *p == self.pane).unwrap_or(0);
        self.pane = panes[((idx as i32 + delta).rem_euclid(5)) as usize];
    }

    /// Returns true when the app should quit.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.kind != crossterm::event::KeyEventKind::Press {
            return false;
        }
        // Ctrl+C always stops/quits, even mid-edit.
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.do_stop();
            self.quit = true;
            return true;
        }
        // Dropdown takes over next: navigate, confirm, or cancel.
        if self.dropdown.is_some() {
            match key.code {
                KeyCode::Char('k') | KeyCode::Up => {
                    if let Some(d) = &mut self.dropdown {
                        d.selected = d.selected.saturating_sub(1);
                    }
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if let Some(d) = &mut self.dropdown {
                        d.selected = (d.selected + 1).min(d.options.len().saturating_sub(1));
                    }
                }
                KeyCode::Enter => self.commit_dropdown(),
                KeyCode::Esc => self.dropdown = None,
                _ => {}
            }
            return false;
        }
        // Text editing takes over first.
        if self.editing.is_some() {
            match key.code {
                KeyCode::Char(c) => {
                    if let Some(e) = &mut self.editing {
                        e.buffer.push(c);
                    }
                    return false;
                }
                KeyCode::Backspace => {
                    if let Some(e) = &mut self.editing {
                        e.buffer.pop();
                    }
                    return false;
                }
                KeyCode::Enter => {
                    self.commit_edit();
                    return false;
                }
                KeyCode::Esc => {
                    self.editing = None;
                    return false;
                }
                _ => return false,
            }
        }
        if self.settings_editing.is_some() {
            match key.code {
                KeyCode::Char(c) => {
                    if let Some(e) = &mut self.settings_editing {
                        e.buffer.push(c);
                    }
                    return false;
                }
                KeyCode::Backspace => {
                    if let Some(e) = &mut self.settings_editing {
                        e.buffer.pop();
                    }
                    return false;
                }
                KeyCode::Enter => {
                    self.commit_settings_edit();
                    return false;
                }
                KeyCode::Esc => {
                    self.settings_editing = None;
                    return false;
                }
                _ => return false,
            }
        }
        match key.code {
            KeyCode::Char('q') => {
                self.do_stop();
                self.quit = true;
                true
            }
            KeyCode::Char('?') => {
                self.help = !self.help;
                false
            }
            KeyCode::Tab => {
                if key.modifiers.contains(KeyModifiers::SHIFT) {
                    self.move_pane(-1);
                } else {
                    self.move_pane(1);
                }
                false
            }
            KeyCode::Left => {
                self.move_pane(-1);
                false
            }
            KeyCode::Right => {
                self.move_pane(1);
                false
            }
            KeyCode::Char('j') | KeyCode::Down => {
                match self.pane {
                    // Live-select: load the highlighted model immediately so
                    // Configure/Preview reflect the arrow position, not just
                    // the last Enter.
                    Pane::Models => {
                        self.selected = (self.selected + 1).min(self.models.len().saturating_sub(1));
                        self.select_model(self.selected);
                    }
                    Pane::Configure => {
                        self.field_index = (self.field_index + 1) % configure_fields().len();
                    }
                    Pane::Settings => {
                        self.settings_index = (self.settings_index + 1) % settings_fields().len();
                    }
                    Pane::Profiles => {
                        self.profiles_index = (self.profiles_index + 1).min(self.settings.profiles.len().saturating_sub(1));
                    }
                    Pane::Preview => {}
                }
                false
            }
            KeyCode::Char('k') | KeyCode::Up => {
                match self.pane {
                    Pane::Models => {
                        self.selected = self.selected.saturating_sub(1);
                        self.select_model(self.selected);
                    }
                    Pane::Configure => {
                        self.field_index = self.field_index.saturating_sub(1);
                    }
                    Pane::Settings => {
                        self.settings_index = self.settings_index.saturating_sub(1);
                    }
                    Pane::Profiles => {
                        self.profiles_index = self.profiles_index.saturating_sub(1);
                    }
                    Pane::Preview => {}
                }
                false
            }
            KeyCode::Enter => {
                match self.pane {
                    Pane::Models => self.select_model(self.selected),
                    Pane::Configure => self.activate_field(),
                    Pane::Settings => self.settings_cycle(),
                    Pane::Profiles => self.load_profile(self.profiles_index),
                    Pane::Preview => self.do_dry_run(),
                }
                false
            }
            KeyCode::Char(' ') => {
                match self.pane {
                    Pane::Configure => self.activate_field(),
                    Pane::Profiles => self.save_profile(),
                    _ => {}
                }
                false
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                if self.pane == Pane::Profiles {
                    self.delete_profile(self.profiles_index);
                }
                false
            }
            KeyCode::Char('d') => {
                self.do_dry_run();
                false
            }
            KeyCode::Char('l') => {
                self.do_launch(false);
                false
            }
            KeyCode::Char('!') => {
                self.do_launch(true);
                false
            }
            KeyCode::Char('s') => {
                self.pane = Pane::Settings;
                false
            }
            KeyCode::Char('p') => {
                self.pane = Pane::Profiles;
                false
            }
            KeyCode::Char('r') => {
                self.rescan();
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_settings, SavedProfile};
    use crate::discovery::ModelEntry;
    use crossterm::event::{KeyEventKind, KeyEventState};
    use std::path::PathBuf;

    fn test_app() -> App {
        let (msg_tx, rx) = channel();
        let (log_tx, log_rx) = channel();
        App {
            settings: default_settings(),
            exe: "seppia".into(),
            supported: None,
            models: Vec::new(),
            selected: 0,
            form: Form::default(),
            field_index: 0,
            pane: Pane::Models,
            log: Vec::new(),
            plan: None,
            dirty: false,
            health: HealthSnapshot::default(),
            gpu: None,
            running: None,
            status: "idle".into(),
            help: false,
            editing: None,
            dropdown: None,
            profile_active: false,
            settings_index: 0,
            settings_editing: None,
            profiles_index: 0,
            monitor_stop: Arc::new(AtomicBool::new(false)),
            monitor_handle: None,
            rx,
            log_rx,
            log_tx,
            msg_tx,
            quit: false,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent { code, modifiers: KeyModifiers::NONE, kind: KeyEventKind::Press, state: KeyEventState::NONE }
    }

    fn entry(model_id: &str) -> ModelEntry {
        ModelEntry {
            path: PathBuf::from(format!("/m/{model_id}.gguf")),
            display_name: model_id.into(),
            model_id: model_id.into(),
            drafter_path: None,
            vision_path: None,
            is_sharded: false,
        }
    }

    #[test]
    fn arrow_down_live_selects_model_without_enter() {
        let mut app = test_app();
        app.models = vec![entry("alpha"), entry("beta")];
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.selected, 1);
        // Configure should already show the highlighted model, not the
        // one from before the arrow press.
        assert_eq!(app.form.model_id, "beta");
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.selected, 0);
        assert_eq!(app.form.model_id, "alpha");
    }

    #[test]
    fn apply_settings_does_not_stomp_loaded_profile() {
        let mut app = test_app();
        app.settings.moe_host_budget = "auto".into();
        app.settings.kv_host_budget = "16G".into();
        app.form.moe_host_budget = "off".into();
        app.form.kv_host_budget = "auto".into();
        app.profile_active = true;
        app.apply_settings();
        assert_eq!(app.form.moe_host_budget, "off");
        assert_eq!(app.form.kv_host_budget, "auto");
        // Without a profile, settings win again.
        app.profile_active = false;
        app.apply_settings();
        assert_eq!(app.form.moe_host_budget, "auto");
        assert_eq!(app.form.kv_host_budget, "16G");
    }

    #[test]
    fn builtin_profile_carries_vram_reclaim_lever() {
        let p = crate::config::builtin_profiles().into_iter().find(|p| p.name == "Glimmer-128K-dflash").unwrap();
        assert!(p.form.extra_args.contains("--vram-reserve off"));
        assert_eq!(p.form.moe_host_budget, "off");
    }

    #[test]
    fn builtin_profile_resolves_model_path_from_discovery() {
        let mut app = test_app();
        app.settings.profiles = crate::config::builtin_profiles();
        let idx = app.settings.profiles.iter().position(|p| p.name == "Glimmer-128K-dflash").unwrap();
        app.models = vec![ModelEntry {
            path: PathBuf::from("/m/Muse-Glimmer-1.5-30B-GSQ-RCO-IQ3_S.gguf"),
            display_name: "Muse-Glimmer-1.5-30B".into(),
            model_id: "Muse-Glimmer-1.5-30B-GSQ-RCO-IQ3_S".into(),
            drafter_path: Some(PathBuf::from("/m/dflash-Muse-Glimmer-1.5-30B-Q4_K.gguf")),
            vision_path: None,
            is_sharded: false,
        }];
        app.load_profile(idx);
        assert_eq!(app.form.model_path, "/m/Muse-Glimmer-1.5-30B-GSQ-RCO-IQ3_S.gguf");
        assert_eq!(app.form.drafter_path.as_deref(), Some("/m/dflash-Muse-Glimmer-1.5-30B-Q4_K.gguf"));
        assert_eq!(app.form.ctx, "131072");
        assert_eq!(app.form.vision, "off");
        assert_eq!(app.form.embed_host, "on");
        assert_eq!(app.status, "loaded profile Glimmer-128K-dflash");
    }

    #[test]
    fn builtin_profile_without_model_says_not_found() {
        let mut app = test_app();
        app.settings.profiles = crate::config::builtin_profiles();
        app.models = Vec::new();
        app.load_profile(0);
        assert!(app.status.contains("not found"), "status was: {}", app.status);
    }

    #[test]
    fn child_exit_clears_running_and_reports() {
        let mut app = test_app();
        let (kill_tx, _rx) = channel::<()>();
        app.running = Some(RunningChild {
            pid: 42,
            started: std::time::Instant::now(),
            stop: Arc::new(AtomicBool::new(false)),
            kill_tx,
            watcher: None,
        });
        let _ = app.msg_tx.send(Msg::ChildExit(3));
        app.drain_msgs();
        assert!(app.running.is_none());
        assert!(app.status.contains("exited"), "status was: {}", app.status);
    }

    #[test]
    fn disabled_path_field_refuses_edit_and_says_why() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.form.vision = "off".into();
        app.form.vision_path = Some("/m/mmproj.gguf".into());
        app.field_index = configure_fields().iter().position(|f| *f == Field::VisionPath).unwrap();
        app.handle_key(key(KeyCode::Enter));
        assert!(app.editing.is_none());
        assert!(app.status.contains("vision"), "status was: {}", app.status);
        // Same field becomes editable once vision is on again.
        app.form.vision = "dynamic".into();
        app.handle_key(key(KeyCode::Enter));
        assert!(app.editing.is_some());
    }

    #[test]
    fn kv_quant_options_match_engine_list() {
        let opts = field_options(Field::KvQuant).unwrap();
        assert_eq!(opts.len(), KV_QUANTS.len());
        for want in ["k8v4", "tq3", "tq4", "seal42", "fp4", "int8"] {
            assert!(opts.iter().any(|o| o == want), "missing {want}");
        }
        // nvfp4 is vision-tower-only in the engine; not a KV format.
        assert!(!opts.iter().any(|o| o == "nvfp4"));
    }

    #[test]
    fn enter_opens_dropdown_and_selecting_commits() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 1; // Ctx
        app.handle_key(key(KeyCode::Enter));
        let drop = app.dropdown.as_ref().expect("dropdown open");
        assert_eq!(drop.field, Field::Ctx);
        assert_eq!(drop.options.len(), 10);
        // Current ctx 262144 sits at index 7; move down and commit.
        assert_eq!(drop.selected, 7);
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.dropdown.is_none());
        assert_eq!(app.form.ctx, "524288");
    }

    #[test]
    fn dropdown_esc_cancels_without_change() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = 4; // KvQuant
        let before = app.form.kv_quant.clone();
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Esc));
        assert!(app.dropdown.is_none());
        assert_eq!(app.form.kv_quant, before);
    }

    #[test]
    fn draft_tokens_none_option_stores_unset() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        app.field_index = configure_fields().iter().position(|f| *f == Field::DraftTokens).unwrap();
        app.handle_key(key(KeyCode::Enter));
        let drop = app.dropdown.as_ref().expect("open");
        assert_eq!(drop.selected, 0); // "(none)" for empty current
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.form.draft_tokens, None);
    }

    #[test]
    fn delete_profile_removes_and_clamps_cursor() {
        let had_config = config_path().exists();
        let mut app = test_app();
        app.settings.profiles = vec![
            SavedProfile { name: "one".into(), form: Form::default() },
            SavedProfile { name: "two".into(), form: Form::default() },
        ];
        app.pane = Pane::Profiles;
        app.profiles_index = 1;
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.settings.profiles.len(), 1);
        assert_eq!(app.settings.profiles[0].name, "one");
        assert_eq!(app.profiles_index, 0);
        // Delete removes the last profile, then on an empty list is a
        // no-op, not a panic.
        app.handle_key(key(KeyCode::Delete));
        assert_eq!(app.settings.profiles.len(), 0);
        app.handle_key(key(KeyCode::Delete));
        assert_eq!(app.settings.profiles.len(), 0);
        if !had_config {
            let _ = std::fs::remove_file(config_path());
        }
    }
}
