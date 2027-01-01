//! config.json load/save and exe resolution.

use crate::launch::Form;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedProfile {
    pub name: String,
    pub form: Form,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub seppia_exe: Option<String>,
    pub host: String,
    pub port: u16,
    pub gpu_name: String,
    pub total_mib: Option<u64>,
    pub budget_mode: String,
    pub budget_percent: u64,
    pub budget_mib: u64,
    pub reserve_mib: u64,
    pub guard_free_mib: u64,
    pub kv_host_budget: String,
    pub moe_host_budget: String,
    pub profile: String,
    pub prefill_chunk: Option<String>,
    pub model_roots: Vec<String>,
    pub profiles: Vec<SavedProfile>,
}

pub fn default_settings() -> Settings {
    Settings {
        seppia_exe: None,
        host: "127.0.0.1".into(),
        port: 8003,
        gpu_name: "auto".into(),
        total_mib: None,
        // "auto" = engine cap of free VRAM: no self-imposed limit. A
        // percent cap below a model's static placement makes every launch
        // infeasible, so the shipped default must not invent one.
        budget_mode: "auto".into(),
        budget_percent: 95,
        budget_mib: 0,
        reserve_mib: 0,
        guard_free_mib: 0,
        kv_host_budget: "auto".into(),
        moe_host_budget: "auto".into(),
        profile: "auto".into(),
        prefill_chunk: None,
        // No PC-specific defaults: explicit roots come from Settings
        // (model-roots) or config.json; otherwise the engine's own
        // `models/` folder is derived from the engine location.
        model_roots: vec![],
        profiles: vec![],
    }
}

/// Built-in profiles shipped with the app. Machine-independent: no absolute
/// paths, the model is resolved by id from discovery at load time, so a
/// profile for a given model exists out of the box on every machine.
pub fn builtin_profiles() -> Vec<SavedProfile> {
    vec![
        // Measured on a free 16 GB card (RTX 5080): this configuration
        // reaches ready=true. With a dflash2 drafter loaded, open_engine
        // refuses at every context tested (8K..128K) on 16 GB in this
        // engine build, so the guaranteed-loads profile runs without one.
        SavedProfile {
            name: "Glimmer-128K".into(),
            form: Form {
                model_path: String::new(),
                model_id: "Muse-Glimmer-1.5-30B-GSQ-RCO-IQ3_S".into(),
                ctx: "131072".into(),
                drafter: "none".into(),
                drafter_path: None,
                kv_quant: "seal4".into(),
                vision: "off".into(),
                vision_path: None,
                embed_host: "on".into(),
                kv_grow: true,
                kv_resident: "off".into(),
                kv_disk: "auto".into(),
                kv_host_budget: "auto".into(),
                moe_host_budget: "off".into(),
                vram_budget: "auto".into(),
                extra_args: "--vram-reserve off".into(),
                ..Default::default()
            },
        },
        SavedProfile {
        name: "Glimmer-128K-dflash".into(),
        form: Form {
            model_path: String::new(),
            model_id: "Muse-Glimmer-1.5-30B-GSQ-RCO-IQ3_S".into(),
            // 128K context, dflash2 drafter, vision off, KV parked on NVMe
            // and embedding on host RAM so the weights keep their own VRAM.
            ctx: "131072".into(),
            drafter: "dflash2".into(),
            drafter_path: None,
            kv_quant: "seal4".into(),
            vision: "off".into(),
            vision_path: None,
            embed_host: "on".into(),
            kv_grow: true,
            kv_resident: "off".into(),
            kv_disk: "auto".into(),
            kv_host_budget: "auto".into(),
            moe_host_budget: "off".into(),
            vram_budget: "auto".into(),
            // Reclaim lever measured against this engine: drop the 1,280 MiB
            // safety floor. Combined with moe-host-budget off (a dense model
            // gains nothing from a host pin budget), the required placement
            // is 13,140 MiB — fits a free 16 GB card with ~2.8 GiB spare.
            extra_args: "--vram-reserve off".into(),
            ..Default::default()
        },
    }]
}

pub fn load_config(path: &Path) -> Settings {
    let mut settings = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Settings>(&text).ok())
        .unwrap_or_else(default_settings);
    // Migrate the untouched shipped default (95% percent cap): nobody chose
    // it, and a cap below a model's static placement makes launches fail
    // even with a completely free GPU. Explicit other percents stay.
    if settings.budget_mode == "percent" && settings.budget_percent == 95 && settings.budget_mib == 0 {
        settings.budget_mode = "auto".into();
    }
    // Built-ins are system presets: a missing one is seeded, and a stale
    // saved copy of one is replaced by the current definition (so a profile
    // fix ships to machines that already saved the old copy). User-created
    // profiles are never touched.
    for bp in builtin_profiles() {
        match settings.profiles.iter_mut().find(|p| p.name == bp.name) {
            Some(existing) => *existing = bp,
            None => settings.profiles.push(bp),
        }
    }
    settings
}

pub fn save_config(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if path.exists() {
        let existing = std::fs::read_to_string(path)?;
        serde_json::from_str::<Settings>(&existing).map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("refusing to overwrite invalid config {}: {e}", path.display()),
            )
        })?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(settings)?)
}

pub fn resolve_exe(settings: &Settings) -> String {
    if let Some(exe) = &settings.seppia_exe {
        if !exe.is_empty() {
            return exe.clone();
        }
    }
    if let Ok(exe) = std::env::var("SEPPIA_EXE") {
        if !exe.is_empty() {
            return exe;
        }
    }
    // PATH search, then a bounded search near the working directory
    // (cwd / ancestors / sibling folders, e.g. a sibling `seppia/bin/`),
    // then bare name.
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in ["seppia.exe", "seppia"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(found) = find_exe_near(&cwd) {
            return found.to_string_lossy().into_owned();
        }
    }
    "seppia".into()
}

/// Probe `dir/bin/seppia*` and `dir/seppia*` (deterministic order).
fn probe_exe(dir: &Path) -> Option<PathBuf> {
    for rel in ["bin/seppia.exe", "bin/seppia", "seppia.exe", "seppia"] {
        let candidate = dir.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Find `seppia` near `base`: the dir itself and up to two ancestors,
/// then sibling folders of the parent (and their children), so a layout
/// like `<Repos>/seppia-tui` next to `<Repos>/seppia/bin/seppia.exe`
/// resolves without any hardcoded path.
pub fn find_exe_near(base: &Path) -> Option<PathBuf> {
    let mut chain = Vec::new();
    let mut cur: Option<PathBuf> = Some(base.to_path_buf());
    for _ in 0..3 {
        let Some(d) = cur else { break };
        chain.push(d.clone());
        cur = d.parent().map(Path::to_path_buf);
    }
    for dir in &chain {
        if let Some(found) = probe_exe(dir) {
            return Some(found);
        }
    }
    // Siblings of the parent: parent/<sibling>[/<child>]/bin/seppia.*
    if let Some(parent) = base.parent() {
        let mut siblings: Vec<PathBuf> = std::fs::read_dir(parent)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        siblings.sort();
        for sibling in siblings {
            if let Some(found) = probe_exe(&sibling) {
                return Some(found);
            }
            let mut children: Vec<PathBuf> = std::fs::read_dir(&sibling)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            children.sort();
            for child in children {
                if let Some(found) = probe_exe(&child) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Resolve the engine binary to a concrete file path, if possible.
/// Bare names are searched on PATH, then near the working directory.
pub fn exe_file_path(exe: &str) -> Option<PathBuf> {
    let p = PathBuf::from(exe);
    if p.components().count() > 1 {
        return Some(p);
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in ["seppia.exe", "seppia"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    std::env::current_dir().ok().and_then(|cwd| find_exe_near(&cwd))
}

pub fn home_dir() -> PathBuf {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// Default roots to scan for `*.gguf` (only existing dirs are included):
/// 1. the engine's own `models/` (`<seppia>/bin/` → `<seppia>/models/`),
/// 2. `~/.lmstudio/models` (LM Studio's standard location),
/// 3. `~/models`,
/// 4. any `~/Documents/<app>/Models` folder — app-agnostic, so a
///    downloaded-models folder under Documents is found without naming it.
/// No username or absolute path is baked in: everything is home- or
/// engine-relative and filtered by `is_dir()`.
pub fn candidate_roots(home: &Path, exe_path: Option<&Path>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let push = |p: PathBuf, roots: &mut Vec<PathBuf>| {
        if p.is_dir() && !roots.contains(&p) {
            roots.push(p);
        }
    };
    if let Some(exe_path) = exe_path {
        if let Some(dir) = exe_path.parent() {
            let root = if dir.file_name().map_or(false, |n| n == "bin") {
                dir.parent().unwrap_or(dir)
            } else {
                dir
            };
            let models = root.join("models");
            if models.is_dir() {
                push(models, &mut roots);
            } else {
                push(root.to_path_buf(), &mut roots);
            }
        }
    }
    push(home.join(".lmstudio").join("models"), &mut roots);
    push(home.join("models"), &mut roots);
    let docs = home.join("Documents");
    if let Ok(entries) = std::fs::read_dir(&docs) {
        let mut subdirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();
        for sub in subdirs {
            for child in std::fs::read_dir(&sub).ok().into_iter().flatten().filter_map(|e| e.ok()) {
                let p = child.path();
                if p.is_dir() && child.file_name().to_string_lossy().eq_ignore_ascii_case("models") {
                    push(p, &mut roots);
                }
            }
        }
    }
    roots
}

/// Roots to scan for `*.gguf`.
///
/// Explicit user roots (Settings `model-roots` / `config.json`) always win.
/// Otherwise the home/engine-relative candidates above.
pub fn effective_model_roots(settings: &Settings, exe: &str) -> Vec<PathBuf> {
    if !settings.model_roots.is_empty() {
        return settings.model_roots.iter().map(PathBuf::from).collect();
    }
    candidate_roots(&home_dir(), exe_file_path(exe).as_deref())
}

pub fn config_path() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join("config.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_16gb_guaranteed_profile_exists() {
        let p = builtin_profiles().into_iter().find(|p| p.name == "Glimmer-128K").expect("16GB profile");
        assert_eq!(p.form.drafter, "none");
        assert_eq!(p.form.ctx, "131072");
        assert_eq!(p.form.kv_quant, "seal4");
        assert!(p.form.extra_args.contains("--vram-reserve off"));
        // The dflash variant remains for cards with headroom.
        assert!(builtin_profiles().iter().any(|p| p.name == "Glimmer-128K-dflash"));
    }

    #[test]
    fn builtin_glimmer_profile_ships_machine_independent() {
        let p = builtin_profiles().into_iter().find(|p| p.name == "Glimmer-128K-dflash").expect("builtin profile");
        assert!(p.form.model_path.is_empty(), "no absolute paths in shipped profiles");
        assert_eq!(p.form.ctx, "131072");
        assert_eq!(p.form.drafter, "dflash2");
        assert_eq!(p.form.vision, "off");
        assert_eq!(p.form.embed_host, "on");
        assert_eq!(p.form.kv_disk, "auto");
    }

    #[test]
    fn stale_saved_builtin_is_replaced_by_current() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        // Old saved copy of the built-in without the reclaim lever.
        let stale = SavedProfile { name: "Glimmer-128K-dflash".into(), form: Form::default() };
        let mut s = default_settings();
        s.profiles.push(stale);
        s.profiles.push(SavedProfile { name: "mine".into(), form: Form::default() });
        save_config(&path, &s).unwrap();
        let loaded = load_config(&path);
        let builtin = loaded.profiles.iter().find(|p| p.name == "Glimmer-128K-dflash").unwrap();
        assert!(builtin.form.extra_args.contains("--vram-reserve off"), "stale builtin was not replaced");
        assert!(loaded.profiles.iter().any(|p| p.name == "mine"), "user profiles must survive");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_config_seeds_missing_builtin_profiles() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-seed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"seppia_exe":null,"host":"127.0.0.1","port":8003,"gpu_name":"auto","total_mib":null,"budget_mode":"auto","budget_percent":95,"budget_mib":0,"reserve_mib":0,"guard_free_mib":0,"kv_host_budget":"auto","moe_host_budget":"auto","profile":"auto","prefill_chunk":null,"model_roots":[],"profiles":[]}"#,
        )
        .unwrap();
        let s = load_config(&path);
        assert!(s.profiles.iter().any(|p| p.name == "Glimmer-128K-dflash"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn untouched_percent_95_cap_migrates_to_auto() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-mig-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"seppia_exe":null,"host":"127.0.0.1","port":8003,"gpu_name":"auto","total_mib":null,"budget_mode":"percent","budget_percent":95,"budget_mib":0,"reserve_mib":0,"guard_free_mib":0,"kv_host_budget":"auto","moe_host_budget":"auto","profile":"auto","prefill_chunk":null,"model_roots":[],"profiles":[]}"#,
        )
        .unwrap();
        assert_eq!(load_config(&path).budget_mode, "auto");
        // An explicitly chosen percent survives.
        std::fs::write(
            &path,
            r#"{"seppia_exe":null,"host":"127.0.0.1","port":8003,"gpu_name":"auto","total_mib":null,"budget_mode":"percent","budget_percent":80,"budget_mib":0,"reserve_mib":0,"guard_free_mib":0,"kv_host_budget":"auto","moe_host_budget":"auto","profile":"auto","prefill_chunk":null,"model_roots":[],"profiles":[]}"#,
        )
        .unwrap();
        assert_eq!(load_config(&path).budget_mode, "percent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn defaults_match_plan() {
        let s = default_settings();
        assert_eq!(s.host, "127.0.0.1");
        assert_eq!(s.port, 8003);
        assert_eq!(s.budget_percent, 95);
        assert_eq!(s.budget_mib, 0);
        assert_eq!(s.guard_free_mib, 0);
        assert_eq!(s.seppia_exe, None);
        assert!(s.model_roots.is_empty());
    }

    #[test]
    fn load_missing_file_returns_defaults() {
        let s = load_config(&Path::new("/definitely/not/here/config.json"));
        assert_eq!(s.port, 8003);
    }

    #[test]
    fn load_invalid_json_returns_defaults() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        std::fs::write(&p, "{not json").unwrap();
        assert_eq!(load_config(&p).port, 8003);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_config_refuses_to_overwrite_invalid_existing_file() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-invalid-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let invalid = "{not json";
        std::fs::write(&p, invalid).unwrap();
        let result = save_config(&p, &default_settings());
        assert!(result.is_err(), "invalid config was overwritten");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), invalid);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trip_preserves_settings() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-cfg-rt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let mut s = default_settings();
        s.port = 9000;
        s.profiles.push(SavedProfile { name: "example".into(), form: Form::default() });
        save_config(&p, &s).unwrap();
        // load_config seeds built-in profiles; compare the user's own copy.
        let mut loaded = load_config(&p);
        let builtin: Vec<String> = builtin_profiles().iter().map(|b| b.name.clone()).collect();
        loaded.profiles.retain(|p| !builtin.contains(&p.name));
        assert_eq!(loaded, s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_roots_default_to_engine_models_folder() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("seppia").join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("seppia").join("models")).unwrap();
        let exe = dir.join("seppia").join("bin").join("seppia.exe");
        let roots = effective_model_roots(&default_settings(), &exe.to_string_lossy());
        // Engine models/ is first; home candidates may follow (real home).
        assert_eq!(roots.first(), Some(&dir.join("seppia").join("models")));
        assert!(roots.contains(&dir.join("seppia").join("models")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_roots_respect_explicit_settings() {
        let mut s = default_settings();
        s.model_roots = vec!["/my/models".into()];
        assert_eq!(effective_model_roots(&s, "seppia"), vec![PathBuf::from("/my/models")]);
    }

    #[test]
    fn find_exe_near_finds_sibling_bin() {
        // Layout: <base>/work (cwd) and <base>/other/seppia/bin/seppia.exe
        let dir = std::env::temp_dir().join(format!("seppia-tui-near-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let exe = dir.join("other").join("seppia").join("bin").join("seppia.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "").unwrap();
        std::fs::create_dir_all(dir.join("work")).unwrap();
        assert_eq!(find_exe_near(&dir.join("work")), Some(exe));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_exe_near_finds_own_bin() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-near2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let exe = dir.join("bin").join("seppia.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "").unwrap();
        assert_eq!(find_exe_near(&dir), Some(exe));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn candidate_roots_finds_home_and_documents_models() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-cand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(home.join(".lmstudio").join("models")).unwrap();
        std::fs::create_dir_all(home.join("Documents").join("SomeApp").join("Models")).unwrap();
        std::fs::create_dir_all(home.join("Documents").join("OtherApp")).unwrap(); // no Models child
        let exe = dir.join("seppia").join("bin").join("seppia.exe");
        std::fs::create_dir_all(dir.join("seppia").join("models")).unwrap();
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "").unwrap();
        let roots = candidate_roots(&home, Some(&exe));
        assert_eq!(
            roots,
            vec![
                dir.join("seppia").join("models"),
                home.join(".lmstudio").join("models"),
                home.join("Documents").join("SomeApp").join("Models"),
            ]
        );
        // Home candidates appear even when the engine is unresolved.
        assert_eq!(
            candidate_roots(&home, None),
            vec![
                home.join(".lmstudio").join("models"),
                home.join("Documents").join("SomeApp").join("Models"),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_exe_prefers_explicit_setting() {
        let mut s = default_settings();
        s.seppia_exe = Some("custom/seppia.exe".into());
        assert_eq!(resolve_exe(&s), "custom/seppia.exe");
    }

    #[test]
    fn path_discovery_uses_platform_path_separator() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let empty = dir.join("empty");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join(if cfg!(windows) { "seppia.exe" } else { "seppia" });
        std::fs::write(&exe, "").unwrap();
        let path = std::env::join_paths([empty.as_path(), bin.as_path()]).unwrap();
        let old_path = std::env::var_os("PATH");
        std::env::set_var("PATH", path);
        let found = exe_file_path("seppia");
        match old_path {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
        assert_eq!(found, Some(exe));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
