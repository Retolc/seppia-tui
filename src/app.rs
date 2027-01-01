//! App state: selected model, form, panes, background-message handling.

use crate::config::{config_path, effective_model_roots, exe_file_path, resolve_exe, save_config, Settings};
use crate::launch::{parse_supported_flags, probe_model_facts, KNOWN_GOOD_FLAGS};
use crate::capabilities::ModelFacts;
use crate::discovery::{scan_roots, template_for, ModelEntry};
use crate::gpu::{budget_arg, probe_nvidia_smi, GpuInfo};
use crate::http::{get_json, snapshot_from_json, HealthSnapshot};
use crate::keys::Pane;
use crate::launch::{run_plan, spawn_serve, stop_child, PlanResult, RunningChild};
use crate::launch::Form;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

pub enum Msg {
    Log(String),
    Plan { generation: u64, exe: String, form: Form, result: PlanResult, gpu: Option<GpuInfo> },
    Health { generation: u64, snapshot: HealthSnapshot },
    Gpu { generation: u64, info: GpuInfo },
    ChildExit(i32),
    /// Engine-reported facts for one model (`seppia doctor <model> --json`).
    /// `facts: None` means the probe failed — unknown, never unsupported.
    Capabilities { exe: String, model_path: PathBuf, facts: Option<ModelFacts> },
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

/// Dropdown shown under a Configure field when Enter is pressed.
#[derive(Clone, Debug)]
pub struct Dropdown {
    pub field: Field,
    pub options: Vec<String>,
    pub selected: usize,
}

/// A gated launch waiting on its preflight: `l` spawns only when the plan
/// for exactly this form comes back feasible. `!` bypasses the gate.
/// The generation tracks the latest preflight (`do_dry_run` keeps it in
/// sync); any form edit voids it via `invalidate_plan`.
#[derive(Clone, Debug)]
pub struct PendingLaunch {
    pub generation: u64,
}

pub struct SettingsEdit {
    pub field: SettingsField,
    pub buffer: String,
}

pub struct App {
    pub settings: Settings,
    pub config_path: std::path::PathBuf,
    pub exe: String,
    pub supported: Option<Vec<String>>,
    pub models: Vec<ModelEntry>,
    pub selected: usize,
    pub form: Form,
    pub field_index: usize,
    pub pane: Pane,
    pub log: Vec<String>,
    pub plan: Option<PlanResult>,
    pub plan_generation: u64,
    pub active_plan_generation: Option<u64>,
    /// Gated launch waiting on its preflight (`l`); `!` bypasses it.
    pub pending_launch: Option<PendingLaunch>,
    pub dirty: bool,
    pub health: HealthSnapshot,
    pub gpu: Option<GpuInfo>,
    pub gpu_probe: fn() -> Option<GpuInfo>,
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
    /// Capability facts cached per model path. Valid only while `exe` is
    /// unchanged — cleared on rescan and engine change.
    pub cap_cache: HashMap<PathBuf, ModelFacts>,
    /// Capability probe currently in flight for this (exe, model path).
    pub cap_pending: Option<(String, PathBuf)>,
    /// Injectable for tests; defaults to the real engine probe.
    pub cap_probe: fn(&str, &str) -> Option<ModelFacts>,
    pub monitor_stop: Arc<AtomicBool>,
    pub monitor_handle: Option<JoinHandle<()>>,
    pub monitor_generation: u64,
    pub active_monitor_generation: Option<u64>,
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

fn is_error_status(status: &str) -> bool {
    status.starts_with("save settings failed:")
        || status.starts_with("invalid port:")
        || status.starts_with("launch failed:")
}

fn apply_settings_to_form(
    form: &mut Form,
    settings: &Settings,
    gpu: Option<&GpuInfo>,
    profile_active: bool,
) {
    form.host = settings.host.clone();
    form.port = settings.port;
    form.profile = settings.profile.clone();
    form.prefill_chunk = settings.prefill_chunk.clone();
    // A loaded profile is authoritative for its memory fields: global
    // settings must not stomp them (a GPU refresh silently reverted a
    // profile's moe-host-budget off -> auto).
    if !profile_active {
        form.kv_host_budget = settings.kv_host_budget.clone();
        form.moe_host_budget = settings.moe_host_budget.clone();
        form.vram_budget = budget_arg(
            &settings.budget_mode,
            settings.budget_percent,
            settings.budget_mib,
            gpu.map(|g| g.total_mib),
        );
    }
}

impl App {
    pub fn new(settings: Settings, exe: String, supported: Option<Vec<String>>) -> Self {
        let (msg_tx, rx) = channel();
        let (log_tx, log_rx) = channel();
        let mut app = Self {
            settings,
            config_path: config_path(),
            exe,
            supported,
            models: Vec::new(),
            selected: 0,
            form: Form::default(),
            field_index: 0,
            pane: Pane::Models,
            log: Vec::new(),
            plan: None,
            plan_generation: 0,
            active_plan_generation: None,
            dirty: false,
            health: HealthSnapshot::default(),
            gpu: None,
            gpu_probe: probe_nvidia_smi,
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
            monitor_generation: 0,
            active_monitor_generation: None,
            rx,
            log_rx,
            log_tx,
            msg_tx,
            quit: false,
            pending_launch: None,
            cap_cache: HashMap::new(),
            cap_pending: None,
            cap_probe: probe_model_facts,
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
        apply_settings_to_form(
            &mut self.form,
            &self.settings,
            self.gpu.as_ref(),
            self.profile_active,
        );
    }

    /// Cached capability facts for a model path under the current engine.
    pub fn caps_for(&self, model_path: &str) -> Option<&ModelFacts> {
        self.cap_cache.get(&PathBuf::from(model_path))
    }

    /// Configure fields that apply to the selected model: form-state
    /// dependents hide with their master flag; capability dependents hide
    /// only on a positive negative (unknown keeps everything visible).
    pub fn visible_configure_fields(&self) -> Vec<Field> {
        let facts = self.caps_for(&self.form.model_path);
        configure_fields()
            .iter()
            .copied()
            .filter(|field| crate::capabilities::configure_field_visible(facts, &self.form, *field))
            .collect()
    }

    /// Settings fields that apply to the selected model. Setup-only and
    /// hardware-policy settings are always visible; model-dependent ones
    /// hide only on a positive negative (none exist yet → all visible).
    pub fn visible_settings_fields(&self) -> Vec<SettingsField> {
        let facts = self.caps_for(&self.form.model_path);
        settings_fields()
            .iter()
            .copied()
            .filter(|field| crate::capabilities::settings_field_visible(facts, *field))
            .collect()
    }

    /// Smart Start summary: the small set of facts a user needs before
    /// launching, with honest unknowns for anything the engine has not
    /// reported. Pure formatting — ui.rs just renders the lines.
    pub fn smart_summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.models.is_empty() {
            lines.push("no models found — press r to rescan".to_string());
            return lines;
        }
        let name = self.models.get(self.selected).map(|m| m.display_name.as_str()).unwrap_or("?");
        lines.push(format!("model:     {name}"));
        lines.push(format!("context:   {}", self.form.ctx));
        let drafter = if self.form.drafter == "none" {
            "none".to_string()
        } else {
            let mut s = self.form.drafter.clone();
            if let Some(p) = &self.form.drafter_path {
                s.push_str(&format!(" ({p})"));
            }
            s
        };
        lines.push(format!("drafter:   {drafter}"));
        lines.push(format!("kv:        {}", self.form.kv_quant));
        let vision = if self.form.vision == "off" { "off".to_string() } else { self.form.vision.clone() };
        lines.push(format!("vision:    {vision}"));
        // Capability line: engine-reported facts only; unknown stays unknown.
        let facts = self.caps_for(&self.form.model_path);
        let family = facts
            .and_then(|f| f.architecture.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let dflash2 = match facts {
            Some(f) if f.dflash2.is_some() => "discovered",
            Some(_) => "not found",
            None => "unknown",
        };
        let sidecar = match facts {
            Some(f) if f.mmproj.is_some() => "found",
            Some(_) => "none",
            None => "unknown",
        };
        let mtp = match facts.map(|f| f.mtp).unwrap_or_default() {
            crate::capabilities::Support::Yes => "yes",
            crate::capabilities::Support::No => "no",
            crate::capabilities::Support::Unknown => "unknown",
        };
        let kv = match facts.and_then(|f| f.kv_formats.as_ref()) {
            Some(list) => list.join(","),
            None => "unknown".to_string(),
        };
        lines.push(format!(
            "caps:      family={family} dflash2={dflash2} vision-sidecar={sidecar} mtp={mtp} kv={kv}"
        ));
        // Preflight/launch state.
        let plan = match &self.plan {
            Some(p) if p.feasible => "FEASIBLE".to_string(),
            Some(p) => format!(
                "INFEASIBLE{}",
                p.shortfall_mib.map_or(String::new(), |s| format!(" (shortfall {s} MiB)"))
            ),
            None => "not run yet".to_string(),
        };
        let pending = if self.pending_launch.is_some() { " — running…" } else { "" };
        lines.push(format!("preflight: {plan}{pending}"));
        lines
    }

    /// Kick a background `doctor <model> --json` probe for the selected
    /// model when it is not cached yet. A bare-name exe fallback is not a
    /// concrete binary: probing it would just burn time, so skip it.
    fn maybe_probe_caps(&mut self) {
        let Some(entry) = self.models.get(self.selected) else { return };
        let model_path = entry.path.clone();
        if !exe_file_path(&self.exe).map_or(false, |p| p.is_file()) {
            return;
        }
        if self.cap_cache.contains_key(&model_path) {
            return;
        }
        if self.cap_pending.as_ref().map_or(false, |(exe, path)| *exe == self.exe && *path == model_path) {
            return;
        }
        self.cap_pending = Some((self.exe.clone(), model_path.clone()));
        let exe = self.exe.clone();
        let tx = self.msg_tx.clone();
        let probe_path = model_path.clone();
        let probe = self.cap_probe;
        std::thread::spawn(move || {
            let facts = probe(&exe, &probe_path.to_string_lossy());
            let _ = tx.send(Msg::Capabilities { exe, model_path: probe_path, facts });
        });
        // Progress in the status area — but never clobber a real error,
        // and not an in-flight preflight/dry-run either.
        if !is_error_status(&self.status) && self.active_plan_generation.is_none() {
            self.status = "probing capabilities…".into();
        }
    }

    fn invalidate_plan(&mut self) {
        self.plan_generation = self.plan_generation.wrapping_add(1);
        self.active_plan_generation = None;
        self.plan = None;
        // A form change voids any gated launch waiting on a preflight.
        self.pending_launch = None;
        self.dirty = true;
    }

    pub fn rescan(&mut self) {
        // Capability facts are engine+roots specific: a rescan can change
        // both, so drop the cache and any in-flight probe with it.
        self.cap_cache.clear();
        self.cap_pending = None;
        // Explicit model-roots win; otherwise fall back to the engine's
        // own `models/` folder derived from the resolved exe location.
        let roots = effective_model_roots(&self.settings, &self.exe);
        self.models = scan_roots(&roots);
        self.selected = 0;
        self.profile_active = false;
        if self.models.is_empty() {
            self.form = Form::default();
            self.editing = None;
            self.dropdown = None;
            self.apply_settings();
        }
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
        self.invalidate_plan();
        self.maybe_probe_caps();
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
            self.invalidate_plan();
            self.maybe_probe_caps();
        }
    }

    pub fn drain_msgs(&mut self) {
        while let Ok(line) = self.log_rx.try_recv() {
            self.push_log(line);
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(line) => self.push_log(line),
                Msg::Plan { generation, exe, form, result, gpu } => {
                    if generation != self.plan_generation
                        || self.active_plan_generation != Some(generation)
                        || exe != self.exe
                    {
                        self.push_log("stale dry-run result ignored".into());
                        // A pending launch belonging to this superseded
                        // generation must not fire later.
                        if self.pending_launch.as_ref().is_some_and(|p| p.generation == generation) {
                            self.pending_launch = None;
                        }
                        continue;
                    }
                    // Apply the same GPU snapshot used to build the request
                    // form before checking it against the current form.
                    if let Some(info) = gpu {
                        self.gpu = Some(info);
                        self.apply_settings();
                    }
                    if form != self.form {
                        self.push_log("stale dry-run result ignored".into());
                        continue;
                    }
                    // Dry-run only reports; `l` gates the launch behind a
                    // feasible preflight for this exact form, `!` overrides.
                    self.plan = Some(result.clone());
                    self.active_plan_generation = None;
                    self.dirty = false;
                    // The engine's own rejection is a positive per-model KV
                    // signal: cache it so KvQuant choices narrow for this model.
                    if result.model_kv_supported.is_some() {
                        if let Some(list) = crate::capabilities::parse_kv_supported_list(&result.raw) {
                            self.cap_cache
                                .entry(PathBuf::from(&form.model_path))
                                .or_default()
                                .kv_formats = Some(list);
                        }
                    }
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
                    if is_error_status(&self.status) {
                        self.push_log(status);
                    } else {
                        self.status = status;
                    }
                    // Gated launch: this plan is the preflight an `l` press
                    // was waiting for. Feasible → launch; infeasible → stop
                    // with the reason. Form edits void the gate earlier, via
                    // `invalidate_plan`.
                    if let Some(pending) = self.pending_launch.take() {
                        if pending.generation != generation {
                            self.push_log("pending launch cancelled — superseded by a newer preflight".into());
                        } else if result.feasible {
                            self.spawn_serve_now();
                        } else {
                            let mut reason = String::from("preflight: INFEASIBLE");
                            if let Some(s) = result.shortfall_mib {
                                reason.push_str(&format!(" (shortfall {s} MiB)"));
                            }
                            if let Some(kv) = &result.model_kv_supported {
                                reason.push_str(&format!(" — model supports kv: {kv}"));
                            }
                            self.status = format!("{reason} — not launching; ! overrides");
                            self.push_log(format!(
                                "preflight refused launch — command was: {}",
                                crate::launch::preview_command(&self.form, self.supported_ref())
                            ));
                        }
                    }
                }
                Msg::Health { generation, snapshot } => {
                    if self.running.is_none()
                        || self.active_monitor_generation != Some(generation)
                        || generation != self.monitor_generation
                    {
                        continue;
                    }
                    self.health = snapshot;
                }
                Msg::ChildExit(code) => {
                    self.stop_monitor();
                    // The child died on its own: stop claiming "running".
                    self.running = None;
                    let exit_status = if code == 0 {
                        "seppia exited".into()
                    } else {
                        format!("seppia exited with code {code} — see log")
                    };
                    if is_error_status(&self.status) {
                        self.push_log(exit_status);
                    } else {
                        self.status = exit_status;
                    }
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
                Msg::Gpu { generation, info } => {
                    if generation != self.plan_generation
                        || self.active_plan_generation != Some(generation)
                    {
                        continue;
                    }
                    // The matching Plan message applies settings with this
                    // snapshot; never mutate the request form in between.
                    self.gpu = Some(info);
                }
                Msg::Capabilities { exe, model_path, facts } => {
                    // The cache belongs to the current engine only.
                    if exe != self.exe {
                        continue;
                    }
                    if self.cap_pending.as_ref().map_or(false, |(e, p)| *e == exe && *p == model_path) {
                        self.cap_pending = None;
                    }
                    let is_current = PathBuf::from(&self.form.model_path) == model_path;
                    let quiet = is_error_status(&self.status) || self.active_plan_generation.is_some();
                    match facts {
                        Some(facts) => {
                            self.cap_cache.insert(model_path, facts);
                            if is_current && !quiet {
                                self.status = "capabilities probed".into();
                            }
                        }
                        None => {
                            // A failed probe is unknown, not unsupported:
                            // never cache it, say so honestly.
                            if is_current && !quiet {
                                self.status = "capability probe failed — options unfiltered".into();
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn do_dry_run(&mut self) {
        self.plan_generation = self.plan_generation.wrapping_add(1);
        let generation = self.plan_generation;
        self.active_plan_generation = Some(generation);
        // A gated launch follows the latest preflight, whoever triggered it.
        if let Some(pending) = &mut self.pending_launch {
            pending.generation = generation;
        }
        self.plan = None;
        self.dirty = true;
        let exe = self.exe.clone();
        let form = self.form.clone();
        let supported = self.supported.clone();
        let settings = self.settings.clone();
        let profile_active = self.profile_active;
        let tx = self.msg_tx.clone();
        std::thread::spawn(move || {
            // Refresh GPU facts first: free VRAM changes behind our back when
            // other apps load models, and the plan verdict depends on it.
            let gpu = probe_nvidia_smi();
            if let Some(info) = &gpu {
                let _ = tx.send(Msg::Gpu { generation, info: info.clone() });
            }
            let mut request_form = form;
            if gpu.is_some() {
                apply_settings_to_form(
                    &mut request_form,
                    &settings,
                    gpu.as_ref(),
                    profile_active,
                );
            }
            let result = run_plan(&exe, &request_form, supported.as_deref());
            let _ = tx.send(Msg::Plan { generation, exe, form: request_form, result, gpu });
        });
        self.status = "dry-run running…".into();
    }

    fn stop_monitor(&mut self) {
        self.monitor_stop.store(true, Ordering::SeqCst);
        self.active_monitor_generation = None;
        if let Some(handle) = self.monitor_handle.take() {
            let _ = handle.join();
        }
    }

    fn start_monitor(&mut self) {
        self.stop_monitor();
        self.monitor_generation = self.monitor_generation.wrapping_add(1);
        let generation = self.monitor_generation;
        self.active_monitor_generation = Some(generation);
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
                if stop.load(Ordering::SeqCst) {
                    break;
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
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                if snap != HealthSnapshot::default() {
                    let _ = tx.send(Msg::Health { generation, snapshot: snap });
                }
                // Sleep in short slices so stop_monitor does not join behind
                // the full two-second delay.
                for _ in 0..200 {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }));
    }

    /// Spawn the engine now. Rollback semantics: a failed spawn restores
    /// the form, GPU snapshot, and dirty flag it found, so a launch error
    /// never leaves GPU-derived mutations or a lost dirty state behind.
    fn spawn_serve_now(&mut self) {
        // A launch supersedes any dry-run, including one whose form has not
        // changed yet. Invalidate before the launch probe can mutate state.
        let was_dirty = self.dirty;
        let previous_form = self.form.clone();
        let previous_gpu = self.gpu.clone();
        self.invalidate_plan();
        // Refresh GPU facts before spawning (not a gate, just truth): the
        // startup probe goes stale the moment another app loads a model.
        if let Some(gpu) = (self.gpu_probe)() {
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
            Err(e) => {
                self.form = previous_form;
                self.gpu = previous_gpu;
                self.status = format!("launch failed: {e}");
                self.dirty = was_dirty;
            }
        }
    }

    pub fn do_launch(&mut self, force: bool) {
        if self.running.is_some() {
            self.status = "already running".into();
            return;
        }
        if force {
            // `!`: the explicit immediate-launch override — no gate.
            self.spawn_serve_now();
            return;
        }
        // `l`: launch only after a preflight proves this exact form
        // feasible. A feasible plan that already covers the current form
        // (`!dirty`) skips the second preflight; anything else runs exactly
        // one preflight first, then launches on the result.
        let covered = self.plan.as_ref().map_or(false, |plan| plan.feasible) && !self.dirty;
        if covered {
            self.spawn_serve_now();
            return;
        }
        if self.active_plan_generation.is_none() {
            self.do_dry_run();
        }
        self.pending_launch = Some(PendingLaunch {
            generation: self.plan_generation,
        });
        if !is_error_status(&self.status) {
            self.status = "preflight running…".into();
        }
    }

    pub fn do_stop(&mut self) {
        self.stop_monitor();
        if let Some(mut running) = self.running.take() {
            let _ = stop_child(&mut running);
            self.status = "stopped".into();
        }
        // The monitor only emits non-default snapshots, so clear the pane
        // here instead of leaving a stale "running" health line behind.
        self.health = HealthSnapshot::default();
    }

    pub fn save_settings(&mut self) -> std::io::Result<()> {
        match save_config(&self.config_path, &self.settings) {
            Ok(()) => {
                if self.status.starts_with("save settings failed:")
                    || self.status.starts_with("invalid port:")
                {
                    self.status = "settings saved".into();
                }
                Ok(())
            }
            Err(e) => {
                if self.active_plan_generation.is_some() || self.plan.is_some() {
                    // A failed save must not let an already-queued plan replace
                    // the error. Quiesce it without inventing a dirty form.
                    let was_dirty = self.dirty;
                    self.invalidate_plan();
                    self.dirty = was_dirty;
                }
                let message = format!("save settings failed: {e}");
                self.status = message.clone();
                self.push_log(message);
                Err(e)
            }
        }
    }

    pub fn save_profile(&mut self) {
        let name = if self.form.model_id.is_empty() {
            format!("profile-{}", self.settings.profiles.len() + 1)
        } else {
            self.form.model_id.clone()
        };
        let previous_profiles = self.settings.profiles.clone();
        self.settings.profiles.retain(|p| p.name != name);
        self.settings.profiles.push(crate::config::SavedProfile { name: name.clone(), form: self.form.clone() });
        if self.save_settings().is_err() {
            self.settings.profiles = previous_profiles;
            return;
        }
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
        self.invalidate_plan();
        self.pane = Pane::Configure;
        self.status = format!("loaded profile {}", profile.name);
    }

    pub fn delete_profile(&mut self, index: usize) {
        let Some(name) = self.settings.profiles.get(index).map(|p| p.name.clone()) else {
            return;
        };
        let previous_profiles = self.settings.profiles.clone();
        let previous_index = self.profiles_index;
        self.settings.profiles.remove(index);
        // Keep the cursor on a valid row after the list shrinks.
        self.profiles_index = self.profiles_index.min(self.settings.profiles.len().saturating_sub(1));
        if self.save_settings().is_err() {
            self.settings.profiles = previous_profiles;
            self.profiles_index = previous_index;
            return;
        }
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
        // Model-aware choices: only a positive capability negative narrows a
        // backend/KV list; unknown keeps the engine's full set offered.
        let facts = self.caps_for(&self.form.model_path);
        match field {
            Field::Drafter => Some(crate::capabilities::drafter_options(facts)),
            Field::KvQuant => Some(crate::capabilities::kv_options(facts)),
            _ => field_options(field),
        }
    }

    /// Enter/Space on a Configure field: toggle bools, open the dropdown for
    /// choice fields, or start an inline text edit for free-text fields.
    fn activate_field(&mut self) {
        // Fields that do not apply (dependents with their master flag off,
        // or a known capability negative) are hidden from the list, so there
        // is no "(n/a)" refusal path here anymore.
        let fields = self.visible_configure_fields();
        let field = fields[self.field_index % fields.len()];
        if field == Field::KvGrow {
            self.form.kv_grow = !self.form.kv_grow;
            self.invalidate_plan();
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
        self.invalidate_plan();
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
                    if self.status.starts_with("invalid port:") {
                        self.status = "port updated".into();
                    }
                } else {
                    let message = format!("invalid port: {value}");
                    self.status = message.clone();
                    self.push_log(message);
                    return;
                }
            }
            Field::ExtraArgs => self.form.extra_args = value,
            _ => {}
        }
        self.invalidate_plan();
    }

    fn settings_cycle(&mut self) {
        let fields = self.visible_settings_fields();
        let field = fields[self.settings_index % fields.len()];
        let current = settings_value(&self.settings, field);
        let previous_settings = self.settings.clone();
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
        if self.save_settings().is_err() {
            self.settings = previous_settings;
            return;
        }
        self.apply_settings();
        self.invalidate_plan();
    }

    fn commit_settings_edit(&mut self) {
        let Some(edit) = self.settings_editing.take() else { return };
        let previous_settings = self.settings.clone();
        let value = edit.buffer;
        match edit.field {
            SettingsField::Host => self.settings.host = value,
            SettingsField::Port => {
                if let Ok(p) = value.parse::<u16>() {
                    self.settings.port = p;
                } else {
                    let message = format!("invalid port: {value}");
                    self.status = message.clone();
                    self.push_log(message);
                    return;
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
        if self.save_settings().is_err() {
            // Keep the displayed settings and runtime state on the last
            // successfully saved values; do not rescan or change the exe.
            self.settings = previous_settings;
            return;
        }
        self.apply_settings();
        self.invalidate_plan();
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
        let panes = [Pane::Models, Pane::Smart, Pane::Configure, Pane::Preview, Pane::Settings, Pane::Profiles];
        let idx = panes.iter().position(|p| *p == self.pane).unwrap_or(0);
        self.pane = panes[((idx as i32 + delta).rem_euclid(6)) as usize];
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
                        let len = self.visible_configure_fields().len();
                        self.field_index = (self.field_index.min(len - 1) + 1) % len;
                    }
                    Pane::Settings => {
                        let len = self.visible_settings_fields().len();
                        self.settings_index = (self.settings_index.min(len - 1) + 1) % len;
                    }
                    Pane::Profiles => {
                        self.profiles_index = (self.profiles_index + 1).min(self.settings.profiles.len().saturating_sub(1));
                    }
                    Pane::Preview | Pane::Smart => {}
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
                        let len = self.visible_configure_fields().len();
                        self.field_index = self.field_index.saturating_sub(1).min(len - 1);
                    }
                    Pane::Settings => {
                        let len = self.visible_settings_fields().len();
                        self.settings_index = self.settings_index.saturating_sub(1).min(len - 1);
                    }
                    Pane::Profiles => {
                        self.profiles_index = self.profiles_index.saturating_sub(1);
                    }
                    Pane::Preview | Pane::Smart => {}
                }
                false
            }
            KeyCode::Enter => {
                match self.pane {
                    Pane::Models => self.select_model(self.selected),
                    Pane::Smart => {}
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
            config_path: config_path(),
            exe: "seppia".into(),
            supported: None,
            models: Vec::new(),
            selected: 0,
            form: Form::default(),
            field_index: 0,
            pane: Pane::Models,
            log: Vec::new(),
            plan: None,
            plan_generation: 0,
            active_plan_generation: None,
            dirty: false,
            health: HealthSnapshot::default(),
            gpu: None,
            gpu_probe: probe_nvidia_smi,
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
            monitor_generation: 0,
            active_monitor_generation: None,
            rx,
            log_rx,
            log_tx,
            msg_tx,
            quit: false,
            pending_launch: None,
            cap_cache: HashMap::new(),
            cap_pending: None,
            cap_probe: |_, _| None,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent { code, modifiers: KeyModifiers::NONE, kind: KeyEventKind::Press, state: KeyEventState::NONE }
    }

    static PROBE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn recording_probe(_: &str, _: &str) -> Option<ModelFacts> {
        PROBE_CALLS.fetch_add(1, Ordering::SeqCst);
        None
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
    fn capability_message_caches_facts_for_current_exe() {
        let mut app = test_app();
        app.form.model_path = "/m/alpha.gguf".into();
        let facts = ModelFacts { architecture: Some("qwen4".into()), ..Default::default() };
        let _ = app.msg_tx.send(Msg::Capabilities {
            exe: app.exe.clone(),
            model_path: PathBuf::from("/m/alpha.gguf"),
            facts: Some(facts),
        });
        app.drain_msgs();
        assert_eq!(
            app.caps_for("/m/alpha.gguf").and_then(|f| f.architecture.as_deref()),
            Some("qwen4")
        );
        assert_eq!(app.status, "capabilities probed");
    }

    #[test]
    fn capability_message_from_other_exe_is_ignored() {
        let mut app = test_app();
        app.form.model_path = "/m/alpha.gguf".into();
        let _ = app.msg_tx.send(Msg::Capabilities {
            exe: "other-engine".into(),
            model_path: PathBuf::from("/m/alpha.gguf"),
            facts: Some(ModelFacts { architecture: Some("qwen4".into()), ..Default::default() }),
        });
        app.drain_msgs();
        assert!(app.caps_for("/m/alpha.gguf").is_none(), "facts from a different engine were cached");
    }

    #[test]
    fn rescan_clears_capability_cache() {
        let root = std::env::temp_dir().join(format!("seppia-tui-cap-rescan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let mut app = test_app();
        app.form.model_path = "/m/alpha.gguf".into();
        let _ = app.msg_tx.send(Msg::Capabilities {
            exe: app.exe.clone(),
            model_path: PathBuf::from("/m/alpha.gguf"),
            facts: Some(ModelFacts::default()),
        });
        app.drain_msgs();
        app.settings.model_roots = vec![empty.to_string_lossy().into_owned()];
        app.rescan();
        let cached = app.caps_for("/m/alpha.gguf").is_some();
        let _ = std::fs::remove_dir_all(&root);
        assert!(!cached, "capability cache survived rescan");
    }

    #[test]
    fn failed_probe_reports_unknown_and_caches_nothing() {
        let mut app = test_app();
        app.form.model_path = "/m/alpha.gguf".into();
        let _ = app.msg_tx.send(Msg::Capabilities {
            exe: app.exe.clone(),
            model_path: PathBuf::from("/m/alpha.gguf"),
            facts: None,
        });
        app.drain_msgs();
        assert!(app.caps_for("/m/alpha.gguf").is_none(), "a failed probe was cached");
        assert!(app.status.contains("probe failed"), "status was: {}", app.status);
    }

    #[test]
    fn probe_skipped_when_exe_is_not_a_concrete_file() {
        let before = PROBE_CALLS.load(Ordering::SeqCst);
        let mut app = test_app();
        // Nonexistent absolute path: concrete enough to be checked, but no
        // file behind it, so probing would be wasted work.
        app.exe = std::env::temp_dir().join("no-such-seppia.exe").to_string_lossy().into_owned();
        app.cap_probe = recording_probe;
        app.models = vec![entry("alpha")];
        app.select_model(0);
        assert_eq!(PROBE_CALLS.load(Ordering::SeqCst), before, "probe spawned for a non-concrete exe");
        assert!(app.cap_pending.is_none());
    }

    #[test]
    fn selecting_a_model_probes_once_and_reports_failure() {
        let before = PROBE_CALLS.load(Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("seppia-tui-cap-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(if cfg!(windows) { "seppia.exe" } else { "seppia" });
        std::fs::write(&exe, "").unwrap();
        let mut app = test_app();
        app.exe = exe.to_string_lossy().into_owned();
        app.cap_probe = recording_probe;
        app.models = vec![entry("alpha")];
        app.select_model(0);
        assert!(app.cap_pending.is_some(), "probe was not started");
        // The injected probe answers on the background thread; wait for it.
        for _ in 0..100 {
            if PROBE_CALLS.load(Ordering::SeqCst) > before {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(PROBE_CALLS.load(Ordering::SeqCst) > before, "probe never ran");
        for _ in 0..100 {
            app.drain_msgs();
            if app.cap_pending.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.cap_pending.is_none(), "pending probe was never cleared");
        assert!(app.status.contains("probe failed"), "status was: {}", app.status);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn next_plan(app: &mut App) -> Msg {
        for _ in 0..50 {
            match app.rx.try_recv() {
                Ok(msg @ Msg::Plan { .. }) => return msg,
                Ok(_) => continue,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => panic!("message channel disconnected"),
            }
        }
        panic!("dry-run did not finish");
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
    fn empty_rescan_clears_stale_form_and_transient_state() {
        let root = std::env::temp_dir().join(format!("seppia-tui-empty-rescan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let empty = root.join("empty");
        let bin = root.join("bin");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join(if cfg!(windows) { "seppia.exe" } else { "seppia" });
        std::fs::write(&exe, "").unwrap();
        let mut app = test_app();
        app.models = vec![entry("stale")];
        app.form = template_for(&entry("stale"));
        app.editing = Some(EditState { field: Field::ModelId, buffer: "stale".into() });
        app.dropdown = Some(Dropdown { field: Field::Ctx, options: vec!["auto".into()], selected: 0 });
        app.settings.model_roots = vec![empty.to_string_lossy().into_owned()];
        app.exe = exe.to_string_lossy().into_owned();
        app.rescan();
        let models_empty = app.models.is_empty();
        let stale_form = !app.form.model_id.is_empty();
        let editing_open = app.editing.is_some();
        let dropdown_open = app.dropdown.is_some();
        let status = app.status.clone();
        let _ = std::fs::remove_dir_all(&root);
        assert!(models_empty, "empty root still returned models");
        assert!(!stale_form, "stale form survived empty rescan");
        assert!(!editing_open, "editing state survived empty rescan");
        assert!(!dropdown_open, "dropdown state survived empty rescan");
        assert!(status.contains("no models in"), "status was: {status}");
        assert!(status.contains(empty.to_string_lossy().as_ref()), "status omitted the empty root: {status}");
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
    fn child_exit_stops_monitor() {
        let mut app = test_app();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        app.monitor_stop = Arc::clone(&stop);
        app.monitor_handle = Some(std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }));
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
        let handle_taken = app.monitor_handle.is_none();
        let stop_set = app.monitor_stop.load(Ordering::SeqCst);
        if let Some(handle) = app.monitor_handle.take() {
            app.monitor_stop.store(true, Ordering::SeqCst);
            let _ = handle.join();
        }
        assert!(handle_taken, "monitor handle was not cleaned up");
        assert!(stop_set, "monitor stop flag was not set");
    }

    #[test]
    fn monitor_stop_interrupts_sleep() {
        let mut app = test_app();
        app.form.host = "127.0.0.1".into();
        app.form.port = 9;
        app.start_monitor();
        // Let the monitor reach its sleep before requesting shutdown.
        std::thread::sleep(Duration::from_millis(200));
        let started = std::time::Instant::now();
        app.stop_monitor();
        let elapsed = started.elapsed();
        assert!(elapsed < Duration::from_secs(1), "monitor stop took {elapsed:?}");
    }

    #[test]
    fn start_monitor_stops_previous_monitor() {
        let mut app = test_app();
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread_finished = Arc::clone(&finished);
        app.monitor_stop = Arc::clone(&stop);
        app.monitor_handle = Some(std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            thread_finished.store(true, Ordering::SeqCst);
        }));
        app.form.host = "127.0.0.1".into();
        app.form.port = 9;
        app.start_monitor();
        let previous_stopped_at_replace = finished.load(Ordering::SeqCst);
        app.monitor_stop.store(true, Ordering::SeqCst);
        if let Some(handle) = app.monitor_handle.take() {
            let _ = handle.join();
        }
        for _ in 0..50 {
            if finished.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(previous_stopped_at_replace, "previous monitor was not stopped before replacement");
    }

    #[test]
    fn stale_dry_run_result_is_ignored_after_edit() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form.model_id = "before".into();
        app.dirty = true;
        app.do_dry_run();
        app.form.model_id = "after".into();
        app.dirty = true;
        let mut saw_result = false;
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(20));
            app.drain_msgs();
            if app.plan.is_some() || app.log.iter().any(|line| line.contains("stale")) {
                saw_result = true;
                break;
            }
        }
        let plan_applied = app.plan.is_some();
        let dirty = app.dirty;
        assert!(saw_result, "dry-run did not finish");
        assert!(!plan_applied, "stale plan was applied");
        assert!(dirty, "stale plan cleared the dirty flag");
    }

    #[test]
    fn health_after_child_exit_does_not_restore_stale_snapshot() {
        let mut app = test_app();
        let (kill_tx, _rx) = channel::<()>();
        app.running = Some(RunningChild {
            pid: 42,
            started: std::time::Instant::now(),
            stop: Arc::new(AtomicBool::new(false)),
            kill_tx,
            watcher: None,
        });
        let snapshot = HealthSnapshot {
            ready: true,
            model_id: Some("stale".into()),
            ..HealthSnapshot::default()
        };
        app.monitor_generation = 1;
        app.active_monitor_generation = Some(1);
        let _ = app.msg_tx.send(Msg::ChildExit(3));
        let _ = app.msg_tx.send(Msg::Health { generation: 1, snapshot });
        app.drain_msgs();
        assert_eq!(app.health, HealthSnapshot::default(), "stale health was restored");
    }

    #[test]
    fn launch_invalidates_in_flight_dry_run() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        app.dirty = true;
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: app.exe.clone(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.do_launch(true);
        app.drain_msgs();
        let status = app.status.clone();
        assert!(app.plan.is_none(), "launch left an older dry-run result applicable");
        assert!(app.dirty, "launch failure cleared the dirty flag");
        assert!(status.contains("launch failed"), "stale plan hid the launch error: {status}");
    }

    #[test]
    fn failed_launch_restores_form_after_gpu_refresh() {
        let mut app = test_app();
        app.gpu_probe = || Some(GpuInfo {
            name: "Test GPU".into(),
            total_mib: 16384,
            used_mib: 0,
            free_mib: 16384,
        });
        app.gpu = Some(GpuInfo {
            name: "Old GPU".into(),
            total_mib: 1024,
            used_mib: 0,
            free_mib: 1024,
        });
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.settings.budget_mode = "percent".into();
        app.settings.budget_percent = 50;
        app.profile_active = false;
        app.dirty = true;
        app.do_launch(true);
        let budget = app.form.vram_budget.clone();
        let dirty = app.dirty;
        let gpu_total = app.gpu.as_ref().map(|gpu| gpu.total_mib);
        let status = app.status.clone();
        assert!(status.contains("launch failed"), "launch failure was not reported: {status}");
        assert_eq!(budget, "auto", "failed launch kept a GPU-derived form mutation");
        assert!(dirty, "failed launch changed the dirty state");
        assert_eq!(gpu_total, Some(1024), "failed launch kept the refreshed GPU snapshot");
    }

    #[test]
    fn failed_launch_preserves_clean_dirty_state() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.dirty = false;
        app.do_launch(true);
        assert!(!app.dirty, "failed launch marked a clean form dirty");
    }

    #[test]
    fn gated_launch_does_not_launch_after_infeasible_preflight() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.dirty = true;
        app.do_launch(false);
        assert!(app.pending_launch.is_some(), "gated launch did not schedule its preflight");
        // The bogus exe fails the plan; the gate must refuse to launch.
        let mut saw_plan = false;
        for _ in 0..50 {
            app.drain_msgs();
            if app.plan.is_some() {
                saw_plan = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_plan, "preflight never finished");
        assert!(app.running.is_none(), "infeasible preflight still launched");
        assert!(app.pending_launch.is_none(), "pending launch survived an infeasible result");
        assert!(app.status.contains("not launching"), "status was: {}", app.status);
    }

    #[test]
    fn gated_launch_spawns_when_feasible_plan_covers_form() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        app.dirty = false;
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "definitely-not-a-seppia-binary".into(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.drain_msgs();
        assert!(app.plan.as_ref().map_or(false, |p| p.feasible));
        // A feasible plan that already covers the current form launches
        // without a second preflight.
        app.do_launch(false);
        let status = app.status.clone();
        assert!(status.contains("launch failed"), "covered form did not attempt launch: {status}");
        assert!(app.running.is_none());
    }

    #[test]
    fn bang_launch_overrides_infeasible_gate() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.dirty = true;
        // `!` skips the gate entirely: the spawn is attempted at once.
        app.do_launch(true);
        let status = app.status.clone();
        assert!(status.contains("launch failed"), "override launch did not attempt spawn: {status}");
        assert!(app.pending_launch.is_none());
    }

    #[test]
    fn form_edit_cancels_pending_launch() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.dirty = true;
        app.do_launch(false);
        assert!(app.pending_launch.is_some());
        // Editing the form voids the gate: the preflight no longer proves
        // the edited form feasible.
        app.form.kv_quant = "int8".into();
        app.invalidate_plan();
        assert!(app.pending_launch.is_none(), "form edit left a pending launch armed");
    }

    #[test]
    fn gated_launch_follows_a_newer_preflight() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form = Form::default();
        app.dirty = true;
        app.do_launch(false);
        let first = app.pending_launch.as_ref().unwrap().generation;
        // A manual dry-run supersedes the preflight; the gate follows it
        // instead of being orphaned on the stale generation.
        app.do_dry_run();
        let second = app.pending_launch.as_ref().unwrap().generation;
        assert!(second > first, "pending launch did not follow the newer preflight");
    }

    #[test]
    fn smart_summary_shows_honest_unknowns_without_facts() {
        let mut app = test_app();
        app.models = vec![entry("alpha")];
        app.select_model(0);
        let joined = app.smart_summary_lines().join("\n");
        assert!(joined.contains("alpha"), "model name missing:\n{joined}");
        assert!(joined.contains("family=unknown"), "capability unknowns were claimed:\n{joined}");
        assert!(joined.contains("mtp=unknown"), "mtp unknown was claimed:\n{joined}");
        assert!(joined.contains("kv=unknown"), "kv unknown was claimed:\n{joined}");
        assert!(joined.contains("preflight: not run yet"), "preflight state missing:\n{joined}");
    }

    #[test]
    fn smart_summary_shows_engine_facts_when_probed() {
        let mut app = test_app();
        app.models = vec![entry("alpha")];
        app.select_model(0);
        let facts = ModelFacts {
            architecture: Some("qwen4".into()),
            dflash2: Some(PathBuf::from("C:\\m\\DFlash2")),
            mmproj: None,
            kv_formats: None,
            mtp: crate::capabilities::Support::No,
        };
        app.cap_cache.insert(PathBuf::from("/m/alpha.gguf"), facts);
        let joined = app.smart_summary_lines().join("\n");
        assert!(joined.contains("family=qwen4"), "family missing:\n{joined}");
        assert!(joined.contains("dflash2=discovered"), "dflash2 discovery missing:\n{joined}");
        assert!(joined.contains("mtp=no"), "positive mtp negative missing:\n{joined}");
        assert!(joined.contains("vision-sidecar=none"), "sidecar absence missing:\n{joined}");
    }

    #[test]
    fn smart_summary_lists_cached_kv_formats() {
        let mut app = test_app();
        app.models = vec![entry("alpha")];
        app.select_model(0);
        let facts = ModelFacts {
            kv_formats: Some(vec!["bf16".into(), "int8".into()]),
            ..Default::default()
        };
        app.cap_cache.insert(PathBuf::from("/m/alpha.gguf"), facts);
        let joined = app.smart_summary_lines().join("\n");
        assert!(joined.contains("kv=bf16,int8"), "cached kv formats missing:\n{joined}");
    }

    #[test]
    fn smart_summary_without_models_says_rescan() {
        let app = test_app();
        let joined = app.smart_summary_lines().join("\n");
        assert!(joined.contains("no models"), "empty-model guidance missing:\n{joined}");
    }

    #[test]
    fn superseded_pending_launch_does_not_fire_on_stale_plan() {
        let mut app = test_app();
        app.exe = "engine".into();
        app.form = Form::default();
        // `l` scheduled a preflight for gen 7; a newer `d` superseded it.
        app.plan_generation = 8;
        app.active_plan_generation = Some(8);
        app.pending_launch = Some(PendingLaunch { generation: 7 });
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "engine".into(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.drain_msgs();
        assert!(app.pending_launch.is_none(), "stale plan left the pending launch armed");
        assert!(app.running.is_none(), "stale plan triggered a launch");
        assert!(app.plan.is_none(), "stale plan was applied");
    }

    #[test]
    fn failed_settings_save_preserves_error_when_current_plan_arrives() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-queued-plan-save-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.exe = "engine".into();
        app.form = Form::default();
        app.settings_index = 0; // BudgetMode
        app.settings.budget_mode = "auto".into();
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        app.dirty = false;
        app.settings_cycle();
        let save_status = app.status.clone();
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "engine".into(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.drain_msgs();
        let status = app.status.clone();
        let plan_applied = app.plan.is_some();
        let dirty = app.dirty;
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(save_status.contains("failed"), "save failure was not reported: {save_status}");
        assert_eq!(status, save_status, "queued plan hid the save error: {status}");
        assert!(!plan_applied, "queued plan was applied after the failed save");
        assert!(!dirty, "failed save changed the dirty state");
        assert_eq!(contents, invalid);
    }

    #[test]
    fn stale_plan_preserves_current_status() {
        for status in ["running (pid 42)", "save settings failed: disk"] {
            let mut app = test_app();
            app.exe = "engine".into();
            app.form = Form::default();
            app.status = status.into();
            app.plan_generation = 8;
            app.active_plan_generation = None;
            let result = PlanResult {
                feasible: true,
                shortfall_mib: None,
                model_kv_supported: None,
                raw: "GPU Memory Plan: FEASIBLE".into(),
            };
            let _ = app.msg_tx.send(Msg::Plan {
                generation: 7,
                exe: "engine".into(),
                form: Form::default(),
                result,
                gpu: None,
            });
            app.drain_msgs();
            assert_eq!(app.status, status, "stale plan overwrote current status");
        }
    }

    #[test]
    fn plan_from_a_different_executable_is_ignored() {
        let mut app = test_app();
        app.exe = "old-engine".into();
        app.form = Form::default();
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "old-engine".into(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.exe = "new-engine".into();
        app.drain_msgs();
        assert!(app.plan.is_none(), "plan from a different executable was applied");
    }

    #[test]
    fn gpu_refresh_does_not_make_current_plan_stale() {
        let mut app = test_app();
        app.exe = "engine".into();
        app.form = Form::default();
        app.settings.budget_mode = "percent".into();
        app.settings.budget_percent = 95;
        app.plan_generation = 4;
        app.active_plan_generation = Some(4);
        let gpu = GpuInfo {
            name: "new GPU".into(),
            total_mib: 1000,
            used_mib: 0,
            free_mib: 1000,
        };
        let mut request_form = app.form.clone();
        request_form.vram_budget = "950MiB".into();
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Gpu { generation: 4, info: gpu.clone() });
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 4,
            exe: "engine".into(),
            form: request_form,
            result,
            gpu: Some(gpu.clone()),
        });
        app.drain_msgs();
        assert!(app.plan.is_some(), "fresh plan was rejected after GPU refresh");
        assert_eq!(app.form.vram_budget, "950MiB");
    }

    #[test]
    fn stale_gpu_message_is_ignored() {
        let mut app = test_app();
        app.plan_generation = 2;
        app.active_plan_generation = Some(2);
        let info = GpuInfo {
            name: "old GPU".into(),
            total_mib: 1024,
            used_mib: 512,
            free_mib: 512,
        };
        let _ = app.msg_tx.send(Msg::Gpu { generation: 1, info });
        app.drain_msgs();
        assert!(app.gpu.is_none(), "GPU update from an older request was applied");
    }

    #[test]
    fn rescan_invalidates_in_flight_plan_even_when_form_is_unchanged() {
        let mut app = test_app();
        app.settings.model_roots = vec!["/definitely/not/a/model/root".into()];
        app.exe = "old-engine".into();
        app.form = Form::default();
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        app.rescan();
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "old-engine".into(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.drain_msgs();
        assert!(app.plan.is_none(), "plan from before rescan was applied");
    }

    #[test]
    fn plan_rejection_kv_list_narrows_kv_quant_choices() {
        let mut app = test_app();
        app.form.model_path = "/m/alpha.gguf".into();
        app.exe = "engine".into();
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        let result = PlanResult {
            feasible: false,
            shortfall_mib: None,
            model_kv_supported: Some("bf16, int8".into()),
            raw: "GPU Memory Plan: INFEASIBLE (requested kv format 'fp4' is unsupported by model (supported: bf16, int8))".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "engine".into(),
            form: app.form.clone(),
            result,
            gpu: None,
        });
        app.drain_msgs();
        // The engine positively named the model's KV formats: the dropdown
        // narrows to exactly those, in engine order.
        let opts = app.dropdown_options(Field::KvQuant).unwrap();
        assert_eq!(opts, vec!["bf16".to_string(), "int8".to_string()]);
        // A model without a cached rejection keeps the full engine list.
        let other = test_app();
        let full = other.dropdown_options(Field::KvQuant).unwrap();
        assert_eq!(full.len(), crate::app::KV_QUANTS.len());
    }

    #[test]
    fn tab_cycles_through_every_pane_and_returns() {
        let mut app = test_app();
        assert_eq!(app.pane, Pane::Models);
        let mut visited = vec![app.pane];
        for _ in 0..5 {
            app.handle_key(key(KeyCode::Tab));
            visited.push(app.pane);
        }
        let labels: Vec<String> = visited.iter().map(|p| format!("{p:?}")).collect();
        let mut sorted = labels.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 6, "pane cycle did not visit all six panes: {labels:?}");
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.pane, Pane::Models, "cycle did not return to the first pane");
    }

    #[test]
    fn smart_pane_ignores_navigation_keys() {
        let mut app = test_app();
        app.pane = Pane::Smart;
        app.models = vec![entry("alpha"), entry("beta")];
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.selected, 0, "Smart pane must not live-select models");
        assert!(app.editing.is_none());
        assert!(app.dropdown.is_none());
    }

    #[test]
    fn newer_dry_run_invalidates_older_request() {
        let mut app = test_app();
        app.exe = "definitely-not-a-seppia-binary".into();
        app.form.model_id = "same".into();
        app.dirty = true;
        app.do_dry_run();
        let first = next_plan(&mut app);
        app.do_dry_run();
        let _second = next_plan(&mut app);
        app.dirty = true;
        let _ = app.msg_tx.send(first);
        app.drain_msgs();
        let plan_applied = app.plan.is_some();
        let dirty = app.dirty;
        assert!(!plan_applied, "older request plan was applied");
        assert!(dirty, "older request plan cleared the dirty flag");
    }

    #[test]
    fn dependent_fields_hide_with_their_master_flag() {
        let mut app = test_app();
        app.pane = Pane::Configure;
        // test_app's default form: drafter auto, vision dynamic, kv seal2.
        let fields = app.visible_configure_fields();
        assert!(fields.contains(&Field::DrafterPath));
        assert!(fields.contains(&Field::VisionPath));
        assert!(fields.contains(&Field::DraftTokens));
        // Sealed KV cannot use a resident window: hidden, not "(n/a)".
        assert!(!fields.contains(&Field::KvResident));
        // Master flags off hide their dependents.
        app.form.drafter = "none".into();
        app.form.vision = "off".into();
        let fields = app.visible_configure_fields();
        assert!(!fields.contains(&Field::DrafterPath));
        assert!(!fields.contains(&Field::VisionPath));
        assert!(!fields.contains(&Field::DraftTokens));
        assert!(!fields.contains(&Field::MinConfidence));
        // ... and come back when the master flags return.
        app.form.drafter = "auto".into();
        app.form.vision = "dynamic".into();
        app.form.kv_quant = "int8".into();
        let fields = app.visible_configure_fields();
        assert!(fields.contains(&Field::DrafterPath));
        assert!(fields.contains(&Field::VisionPath));
        assert!(fields.contains(&Field::KvResident));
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
        app.field_index = app.visible_configure_fields().iter().position(|f| *f == Field::Ctx).unwrap();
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
        app.field_index = app.visible_configure_fields().iter().position(|f| *f == Field::KvQuant).unwrap();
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
        app.field_index = app.visible_configure_fields().iter().position(|f| *f == Field::DraftTokens).unwrap();
        app.handle_key(key(KeyCode::Enter));
        let drop = app.dropdown.as_ref().expect("open");
        assert_eq!(drop.selected, 0); // "(none)" for empty current
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.form.draft_tokens, None);
    }

    #[test]
    fn delete_profile_retains_isolated_config_destination() {
        let root = std::env::temp_dir().join(format!("seppia-tui-app-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let isolated = root.join("isolated");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&isolated).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let original = std::env::current_dir().unwrap();
        std::env::set_current_dir(&isolated).unwrap();
        let mut app = test_app();
        app.settings.profiles = vec![SavedProfile { name: "one".into(), form: Form::default() }];
        std::env::set_current_dir(&elsewhere).unwrap();
        app.delete_profile(0);
        let isolated_config = isolated.join("config.json");
        let saved = std::fs::read_to_string(&isolated_config).ok();
        let elsewhere_written = elsewhere.join("config.json").exists();
        let saved_profiles_empty = saved.as_deref().map(|text| {
            serde_json::from_str::<Settings>(text).map(|settings| settings.profiles.is_empty()).unwrap_or(false)
        }).unwrap_or(false);
        std::env::set_current_dir(&original).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(saved.is_some(), "app did not retain its isolated config destination");
        assert!(!elsewhere_written, "profile deletion wrote to the later working directory");
        assert!(saved_profiles_empty, "saved config did not contain the profile deletion");
    }

    #[test]
    fn failed_seppia_exe_edit_rolls_back_runtime_settings() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-exe-save-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.exe = "old-engine".into();
        app.settings.seppia_exe = Some("old-engine".into());
        app.settings_editing = Some(SettingsEdit {
            field: SettingsField::SeppiaExe,
            buffer: "new-engine".into(),
        });
        app.commit_settings_edit();
        let status = app.status.clone();
        let saved_exe = app.settings.seppia_exe.clone();
        let runtime_exe = app.exe.clone();
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.contains("failed"), "save failure was not reported: {status}");
        assert_eq!(saved_exe.as_deref(), Some("old-engine"), "failed edit remained in settings");
        assert_eq!(runtime_exe, "old-engine", "runtime executable changed after failed save");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn failed_model_roots_edit_rolls_back_runtime_settings() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-roots-save-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.exe = "old-engine".into();
        app.settings.model_roots = vec!["old-root".into()];
        app.models = vec![entry("old-model")];
        app.form = template_for(&entry("old-model"));
        app.settings_editing = Some(SettingsEdit {
            field: SettingsField::ModelRoots,
            buffer: "new-root".into(),
        });
        app.commit_settings_edit();
        let status = app.status.clone();
        let saved_roots = app.settings.model_roots.clone();
        let runtime_model = app.form.model_id.clone();
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.contains("failed"), "save failure was not reported: {status}");
        assert_eq!(saved_roots, vec!["old-root".to_string()], "failed edit remained in settings");
        assert_eq!(runtime_model, "old-model", "runtime model changed after failed save");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn invalid_configure_port_preserves_plan_and_logs_error() {
        let mut app = test_app();
        app.exe = "engine".into();
        app.form = Form::default();
        app.form.port = 8003;
        app.editing = Some(EditState {
            field: Field::Port,
            buffer: "bad-port".into(),
        });
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        app.dirty = false;
        app.commit_edit();
        let status = app.status.clone();
        let generation = app.plan_generation;
        let active = app.active_plan_generation;
        let dirty = app.dirty;
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "engine".into(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.drain_msgs();
        let final_status = app.status.clone();
        let log_has_error = app.log.iter().any(|line| line.contains("invalid port: bad-port"));
        assert_eq!(status, "invalid port: bad-port");
        assert_eq!(generation, 7, "invalid Configure port invalidated the plan generation");
        assert_eq!(active, Some(7), "invalid Configure port cleared the active plan");
        assert!(!dirty, "invalid Configure port changed the dirty state");
        assert_eq!(final_status, status, "queued plan hid the invalid Configure port error");
        assert!(log_has_error, "invalid Configure port was not retained in the log");
    }

    #[test]
    fn valid_configure_port_clears_invalid_port_error() {
        let mut app = test_app();
        app.form = Form::default();
        app.editing = Some(EditState {
            field: Field::Port,
            buffer: "bad-port".into(),
        });
        app.commit_edit();
        app.editing = Some(EditState {
            field: Field::Port,
            buffer: "8004".into(),
        });
        app.commit_edit();
        assert_eq!(app.form.port, 8004);
        assert_eq!(app.status, "port updated");
    }

    #[test]
    fn invalid_settings_port_does_not_save_or_invalidate_plan() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-invalid-port-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let mut app = test_app();
        app.config_path = path.clone();
        app.settings.port = 8003;
        app.form.port = 8003;
        app.settings_editing = Some(SettingsEdit {
            field: SettingsField::Port,
            buffer: "not-a-port".into(),
        });
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        app.dirty = false;
        app.commit_settings_edit();
        let status = app.status.clone();
        let form_port = app.form.port;
        let settings_port = app.settings.port;
        let generation = app.plan_generation;
        let active = app.active_plan_generation;
        let dirty = app.dirty;
        let config_exists = path.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(status, "invalid port: not-a-port");
        assert_eq!(form_port, 8003, "invalid port changed the form");
        assert_eq!(settings_port, 8003, "invalid port changed the settings");
        assert_eq!(generation, 7, "invalid port invalidated the plan generation");
        assert_eq!(active, Some(7), "invalid port cleared the active plan");
        assert!(!dirty, "invalid port changed the dirty state");
        assert!(!config_exists, "invalid port wrote a config file");
    }

    #[test]
    fn valid_settings_port_clears_invalid_port_error() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-valid-port-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = test_app();
        app.config_path = dir.join("config.json");
        app.settings.port = 8003;
        app.form.port = 8003;
        app.settings_editing = Some(SettingsEdit {
            field: SettingsField::Port,
            buffer: "bad-port".into(),
        });
        app.commit_settings_edit();
        app.settings_editing = Some(SettingsEdit {
            field: SettingsField::Port,
            buffer: "8004".into(),
        });
        app.commit_settings_edit();
        let status = app.status.clone();
        let port = app.settings.port;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(port, 8004);
        assert_eq!(status, "settings saved");
    }

    #[test]
    fn invalid_settings_port_error_is_retained_in_log_after_plan() {
        let mut app = test_app();
        app.exe = "engine".into();
        app.form = Form::default();
        app.settings_editing = Some(SettingsEdit {
            field: SettingsField::Port,
            buffer: "not-a-port".into(),
        });
        app.plan_generation = 7;
        app.active_plan_generation = Some(7);
        app.dirty = false;
        app.commit_settings_edit();
        let error_status = app.status.clone();
        let result = PlanResult {
            feasible: true,
            shortfall_mib: None,
            model_kv_supported: None,
            raw: "GPU Memory Plan: FEASIBLE".into(),
        };
        let _ = app.msg_tx.send(Msg::Plan {
            generation: 7,
            exe: "engine".into(),
            form: Form::default(),
            result,
            gpu: None,
        });
        app.drain_msgs();
        let final_status = app.status.clone();
        assert_eq!(final_status, error_status, "queued plan hid the invalid-port error");
        assert!(app.log.iter().any(|line| line.contains("invalid port: not-a-port")), "invalid port error disappeared when the plan arrived");
    }

    #[test]
    fn failed_save_error_is_retained_in_log_after_child_exit() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-save-error-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        let save_result = app.save_settings();
        let save_status = app.status.clone();
        let _ = app.msg_tx.send(Msg::ChildExit(3));
        app.drain_msgs();
        let final_status = app.status.clone();
        let log_has_save_error = app.log.iter().any(|line| line.contains("save settings failed:"));
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(save_result.is_err(), "settings save unexpectedly succeeded");
        assert!(save_status.contains("failed"), "save failure was not reported: {save_status}");
        assert_eq!(final_status, save_status, "child exit hid the save error");
        assert!(log_has_save_error, "save error disappeared when child exit arrived");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn failed_settings_cycle_rolls_back_settings() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-cycle-save-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.settings_index = 0; // BudgetMode
        app.settings.budget_mode = "auto".into();
        app.settings_cycle();
        let status = app.status.clone();
        let mode = app.settings.budget_mode.clone();
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.contains("failed"), "save failure was not reported: {status}");
        assert_eq!(mode, "auto", "failed cycle remained in settings");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn successful_settings_save_clears_previous_save_error() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-save-recovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = test_app();
        app.config_path = dir.join("config.json");
        app.status = "save settings failed: old error".into();
        let save_ok = app.save_settings().is_ok();
        let status = app.status.clone();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(save_ok, "settings save failed");
        assert!(!status.contains("failed"), "successful save retained an earlier error: {status}");
    }

    #[test]
    fn failed_profile_replacement_restores_profiles() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-profile-replacement-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.settings.profiles = vec![
            SavedProfile { name: "one".into(), form: Form::default() },
            SavedProfile { name: "two".into(), form: Form::default() },
        ];
        app.form.model_id = "one".into();
        app.form.ctx = "new-context".into();
        app.save_profile();
        let status = app.status.clone();
        let names = app.settings.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let original_ctx = app.settings.profiles.iter().find(|p| p.name == "one").map(|p| p.form.ctx.clone());
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.contains("failed"), "save failure was not reported: {status}");
        assert_eq!(names, vec!["one".to_string(), "two".to_string()], "failed replacement changed the profile list");
        assert_eq!(original_ctx.as_deref(), Some("262144"), "failed replacement changed the saved form");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn save_profile_reports_config_failure_without_overwriting_invalid_file() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-save-profile-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.form.model_id = "new-profile".into();
        app.save_profile();
        let status = app.status.clone();
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.contains("failed"), "save failure was reported as success: {status}");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn failed_profile_deletion_restores_profiles_and_cursor() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-profile-deletion-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.settings.profiles = vec![
            SavedProfile { name: "one".into(), form: Form::default() },
            SavedProfile { name: "two".into(), form: Form::default() },
        ];
        app.profiles_index = 1;
        app.delete_profile(1);
        let status = app.status.clone();
        let names = app.settings.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let cursor = app.profiles_index;
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.contains("failed"), "save failure was not reported: {status}");
        assert_eq!(names, vec!["one".to_string(), "two".to_string()], "failed deletion changed the profile list");
        assert_eq!(cursor, 1, "failed deletion changed the profile cursor");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn delete_profile_reports_config_failure_without_overwriting_invalid_file() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-delete-profile-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&path, invalid).unwrap();
        let mut app = test_app();
        app.config_path = path.clone();
        app.settings.profiles = vec![SavedProfile { name: "one".into(), form: Form::default() }];
        app.delete_profile(0);
        let status = app.status.clone();
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.contains("failed"), "save failure was reported as success: {status}");
        assert_eq!(contents, invalid, "invalid config was overwritten");
    }

    #[test]
    fn delete_profile_removes_and_clamps_cursor() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-delete-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = test_app();
        app.config_path = dir.join("config.json");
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}
