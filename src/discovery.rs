//! Model discovery: scan roots for *.gguf, pair drafter/vision siblings.

use crate::launch::Form;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelEntry {
    pub path: PathBuf,
    pub display_name: String,
    pub model_id: String,
    pub drafter_path: Option<PathBuf>,
    pub vision_path: Option<PathBuf>,
    pub is_sharded: bool,
}

fn stem_of(file_name: &str) -> &str {
    file_name.strip_suffix(".gguf").unwrap_or(file_name)
}

pub fn is_main_gguf(file_name: &str) -> bool {
    if !file_name.ends_with(".gguf") {
        return false;
    }
    if file_name.starts_with("mmproj-") || file_name.starts_with("dflash-") {
        return false;
    }
    if file_name.contains("-DFlash2") || file_name.contains("DFlash2") {
        return false;
    }
    true
}

pub fn is_first_shard(file_name: &str) -> bool {
    file_name.contains("-00001-of-")
}

pub fn is_any_shard(file_name: &str) -> bool {
    file_name.contains("-of-")
}

fn strip_shard_suffix(stem: &str) -> &str {
    if let Some(idx) = stem.find("-000") {
        // Only treat as shard if the segment before "-of-" looks numeric.
        if stem[idx + 1..].contains("-of-") {
            return &stem[..idx];
        }
    }
    stem
}

fn is_quant_segment(seg: &str) -> bool {
    seg.starts_with("Q") && seg.as_bytes().get(1).map_or(false, |b| b.is_ascii_digit())
        || seg.starts_with("IQ")
        || seg.starts_with("UD-")
        || seg.starts_with("GSQ")
        || seg.starts_with("UD")
        || seg.contains('_') && (seg.starts_with("Q") || seg.starts_with("IQ"))
}

pub fn display_name_from_file_name(file_name: &str) -> String {
    let stem = strip_shard_suffix(stem_of(file_name));
    // Drop from the first quant-looking segment onward (e.g. GSQ-RCO-IQ3_S).
    let mut cut = stem.len();
    let mut offset = 0;
    for seg in stem.split('-') {
        if is_quant_segment(seg) {
            cut = offset;
            break;
        }
        offset += seg.len() + 1;
    }
    if cut < stem.len() {
        stem[..cut].trim_end_matches('-').to_string()
    } else {
        stem.to_string()
    }
}

pub fn model_id_from_file_name(file_name: &str) -> String {
    strip_shard_suffix(stem_of(file_name)).to_string()
}

pub fn template_for(entry: &ModelEntry) -> Form {
    let mut f = Form {
        model_path: entry.path.to_string_lossy().into_owned(),
        model_id: entry.model_id.clone(),
        ..Default::default()
    };
    if let Some(d) = &entry.drafter_path {
        f.drafter = "dflash2".into();
        f.kv_quant = "seal2".into();
        f.drafter_path = Some(d.to_string_lossy().into_owned());
    } else {
        f.drafter = "none".into();
        f.kv_quant = "int8".into();
    }
    if let Some(v) = &entry.vision_path {
        f.vision = "dynamic".into();
        f.vision_path = Some(v.to_string_lossy().into_owned());
    } else {
        f.vision = "off".into();
    }
    f
}

fn sibling_gguf(dir: &std::path::Path, prefix: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension().map_or(false, |e| e.eq_ignore_ascii_case("gguf"))
                && p.file_name().map_or(false, |n| n.to_string_lossy().starts_with(prefix))
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

fn drafter_dir_gguf(dir: &std::path::Path, base_stem: &str) -> Option<PathBuf> {
    for name in ["DFlash2", &format!("{base_stem}-DFlash2")] {
        let sub = dir.join(name);
        if sub.is_dir() {
            if let Some(first) = sibling_gguf(&sub, "") {
                return Some(first);
            }
        }
    }
    None
}

/// Collapse entries for the same model (`model_id`, shard suffix stripped)
/// found in several roots — the same downloaded model usually lives in
/// more than one place (e.g. `~/.lmstudio/models` and
/// `~/Documents/<app>/Models`). Prefer the copy with the most companions
/// (drafter and/or vision), so the best-configured copy wins; ties keep
/// the first root scanned. Different quant stems stay separate.
fn dedup_entries(entries: Vec<ModelEntry>) -> Vec<ModelEntry> {
    let mut best: Vec<ModelEntry> = Vec::new();
    let score = |e: &ModelEntry| (e.drafter_path.is_some() as u8) + (e.vision_path.is_some() as u8);
    for entry in entries {
        match best.iter_mut().find(|e| e.model_id == entry.model_id) {
            Some(existing) if score(&entry) > score(existing) => *existing = entry,
            Some(_) => {}
            None => best.push(entry),
        }
    }
    best.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    best
}

pub fn scan_roots(roots: &[PathBuf]) -> Vec<ModelEntry> {
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < 4 {
                        stack.push((path, depth + 1));
                    }
                } else if path.extension().map_or(false, |e| e.eq_ignore_ascii_case("gguf")) {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !is_main_gguf(&name) || (is_any_shard(&name) && !is_first_shard(&name)) {
                        continue;
                    }
                    if !seen.insert(path.clone()) {
                        continue;
                    }
                    let drafter = sibling_gguf(&dir, "dflash-")
                        .or_else(|| drafter_dir_gguf(&dir, &display_name_from_file_name(&name)));
                    let vision = sibling_gguf(&dir, "mmproj-");
                    entries.push(ModelEntry {
                        is_sharded: is_any_shard(&name),
                        path,
                        display_name: display_name_from_file_name(&name),
                        model_id: model_id_from_file_name(&name),
                        drafter_path: drafter,
                        vision_path: vision,
                    });
                }
            }
        }
    }
    dedup_entries(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn entry(path: &str, drafter: Option<&str>, vision: Option<&str>) -> ModelEntry {
        ModelEntry {
            path: PathBuf::from(path),
            display_name: "Test".into(),
            model_id: "test".into(),
            drafter_path: drafter.map(PathBuf::from),
            vision_path: vision.map(PathBuf::from),
            is_sharded: false,
        }
    }

    #[test]
    fn main_gguf_excludes_drafter_and_vision_files() {
        assert!(is_main_gguf("model-Q4_K.gguf"));
        assert!(!is_main_gguf("dflash-model.gguf"));
        assert!(!is_main_gguf("mmproj-model.gguf"));
        assert!(!is_main_gguf("model-DFlash2.gguf"));
        assert!(!is_main_gguf("model.done"));
    }

    #[test]
    fn first_shard_detection() {
        assert!(is_first_shard("model-UD-IQ4_XS-00001-of-00002.gguf"));
        assert!(!is_first_shard("model-UD-IQ4_XS-00002-of-00002.gguf"));
        assert!(is_any_shard("model-00002-of-00003.gguf"));
        assert!(!is_any_shard("model.gguf"));
    }

    #[test]
    fn display_name_strips_quant_suffix() {
        assert_eq!(display_name_from_file_name("Example-Model-1.5-30B-GSQ-RCO-IQ3_S.gguf"), "Example-Model-1.5-30B");
        assert_eq!(display_name_from_file_name("Example-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"), "Example-35B-A3B");
        assert_eq!(display_name_from_file_name("plain-model.gguf"), "plain-model");
    }

    #[test]
    fn model_id_is_filename_stem() {
        assert_eq!(model_id_from_file_name("Example-Model-1.5-30B-GSQ-RCO-IQ3_S.gguf"), "Example-Model-1.5-30B-GSQ-RCO-IQ3_S");
    }

    #[test]
    fn template_with_drafter_and_vision() {
        let f = template_for(&entry("/m/model.gguf", Some("/m/dflash-model.gguf"), Some("/m/mmproj-model.gguf")));
        assert_eq!(f.drafter, "dflash2");
        assert_eq!(f.kv_quant, "seal2");
        assert_eq!(f.vision, "dynamic");
        assert_eq!(f.drafter_path.as_deref(), Some("/m/dflash-model.gguf"));
        assert_eq!(f.vision_path.as_deref(), Some("/m/mmproj-model.gguf"));
    }

    #[test]
    fn template_without_drafter_or_vision_is_plain() {
        let f = template_for(&entry("/m/model.gguf", None, None));
        assert_eq!(f.drafter, "none");
        assert_eq!(f.vision, "off");
        assert_eq!(f.kv_quant, "int8");
    }

    #[test]
    fn scan_roots_dedups_same_model_across_roots_keeping_complete_copy() {
        let base = std::env::temp_dir().join(format!("seppia-tui-dedup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let plain = base.join("plain");
        let full = base.join("full");
        fs::create_dir_all(&plain).unwrap();
        fs::create_dir_all(&full).unwrap();
        // Same model_id in both roots; plain has vision only, full has both.
        fs::write(plain.join("model-Q4_K.gguf"), b"").unwrap();
        fs::write(plain.join("mmproj-model.gguf"), b"").unwrap();
        fs::write(full.join("model-Q4_K.gguf"), b"").unwrap();
        fs::write(full.join("dflash-model.gguf"), b"").unwrap();
        fs::write(full.join("mmproj-model.gguf"), b"").unwrap();

        let found = scan_roots(&[plain.clone(), full.clone()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, full.join("model-Q4_K.gguf"));
        assert_eq!(found[0].drafter_path, Some(full.join("dflash-model.gguf")));
        assert_eq!(found[0].vision_path, Some(full.join("mmproj-model.gguf")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_roots_keeps_different_quant_stems_and_shard_pair_as_one() {
        let base = std::env::temp_dir().join(format!("seppia-tui-shards-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        // Sharded pair: only the first shard is an entry.
        fs::write(base.join("model-UD-IQ4_XS-00001-of-00002.gguf"), b"").unwrap();
        fs::write(base.join("model-UD-IQ4_XS-00002-of-00002.gguf"), b"").unwrap();
        // A different quant of the same base name is a different model_id.
        fs::write(base.join("model-Q8_0.gguf"), b"").unwrap();

        let found = scan_roots(&[base.clone()]);
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|e| e.is_sharded && e.model_id == "model-UD-IQ4_XS"));
        assert!(found.iter().any(|e| e.model_id == "model-Q8_0"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_roots_pairs_siblings_and_ignores_done() {
        let dir = std::env::temp_dir().join(format!("seppia-tui-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("model-Q4_K.gguf"), b"").unwrap();
        fs::write(dir.join("dflash-model.gguf"), b"").unwrap();
        fs::write(dir.join("mmproj-model.gguf"), b"").unwrap();
        fs::write(dir.join("model-Q4_K.gguf.done"), b"").unwrap();
        fs::write(dir.join("other-00002-of-00002.gguf"), b"").unwrap();

        let found = scan_roots(&[dir.clone()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].display_name, "model");
        assert_eq!(found[0].drafter_path, Some(dir.join("dflash-model.gguf")));
        assert_eq!(found[0].vision_path, Some(dir.join("mmproj-model.gguf")));
        let _ = fs::remove_dir_all(&dir);
    }
}
