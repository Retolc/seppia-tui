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
        budget_mode: "percent".into(),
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

pub fn load_config(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Settings>(&text).ok())
        .unwrap_or_else(default_settings)
}

pub fn save_config(path: &Path, settings: &Settings) -> std::io::Result<()> {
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
    // PATH search, then bare name.
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(std::path::MAIN_SEPARATOR) {
            for name in ["seppia.exe", "seppia"] {
                let candidate = PathBuf::from(dir).join(name);
                if candidate.is_file() {
                    return candidate.to_string_lossy().into_owned();
                }
            }
        }
    }
    "seppia".into()
}

/// Resolve the engine binary to a concrete file path, if possible.
/// Bare names are searched on PATH (same order as `resolve_exe`).
fn exe_file_path(exe: &str) -> Option<PathBuf> {
    let p = PathBuf::from(exe);
    if p.components().count() > 1 {
        return Some(p);
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(std::path::MAIN_SEPARATOR) {
            for name in ["seppia.exe", "seppia"] {
                let candidate = PathBuf::from(dir).join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Roots to scan for `*.gguf`.
///
/// Explicit user roots (Settings `model-roots` / `config.json`) always win.
/// Otherwise default to the engine's own `models/` folder: if the engine
/// lives in `<seppia>/bin/`, scan `<seppia>/models/`; if it lives directly
/// in `<seppia>/`, scan `<seppia>/models/`. This is derived from the user's
/// own engine location — never a hardcoded path.
pub fn effective_model_roots(settings: &Settings, exe: &str) -> Vec<PathBuf> {
    if !settings.model_roots.is_empty() {
        return settings.model_roots.iter().map(PathBuf::from).collect();
    }
    let Some(exe_path) = exe_file_path(exe) else {
        return Vec::new();
    };
    let Some(dir) = exe_path.parent() else {
        return Vec::new();
    };
    let root = if dir.file_name().map_or(false, |n| n == "bin") {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    let models = root.join("models");
    if models.is_dir() {
        vec![models]
    } else {
        vec![root.to_path_buf()]
    }
}

pub fn config_path() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join("config.json")
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn round_trip_preserves_settings() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-cfg-rt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let mut s = default_settings();
        s.port = 9000;
        s.profiles.push(SavedProfile { name: "example".into(), form: Form::default() });
        save_config(&p, &s).unwrap();
        assert_eq!(load_config(&p), s);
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
        assert_eq!(roots, vec![dir.join("seppia").join("models")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_roots_respect_explicit_settings() {
        let mut s = default_settings();
        s.model_roots = vec!["/my/models".into()];
        assert_eq!(effective_model_roots(&s, "seppia"), vec![PathBuf::from("/my/models")]);
    }

    #[test]
    fn resolve_exe_prefers_explicit_setting() {
        let mut s = default_settings();
        s.seppia_exe = Some("custom/seppia.exe".into());
        assert_eq!(resolve_exe(&s), "custom/seppia.exe");
    }
}
