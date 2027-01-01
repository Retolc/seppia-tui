//! Per-model capability snapshot: engine-reported facts and the visibility
//! rules built on them.
//!
//! Authority: `seppia doctor <model> --json`. Engine v0.8.7 reports the model
//! family, a discovered DFlash2 drafter directory, and a discovered mmproj
//! vision sidecar — and nothing else per model. MTP support, supported KV
//! formats, and full backend capability lists are NOT reported for GGUF
//! models; the stable capability report that will carry them is a separate
//! engine prerequisite (see the Guided Smart Start spec). Until then those
//! dimensions are [`Support::Unknown`] / `None`, and the rules here never
//! turn unknown into a hidden or rejected choice.
//!
//! The one positive per-model KV signal available today is the engine's own
//! plan rejection ("unsupported by model (supported: …)"), folded in via
//! [`parse_kv_supported_list`] and cached by the app.

use crate::app::{Field, SettingsField, KV_QUANTS};
use crate::launch::Form;
use std::io::Read;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Support {
    #[default]
    Unknown,
    Yes,
    No,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ModelFacts {
    /// `doctor model.family` (e.g. `qwen4`) or the GGUF's own architecture;
    /// `None` when unknown.
    pub architecture: Option<String>,
    /// Engine-discovered DFlash2 drafter directory; `None` when not discovered.
    pub dflash2: Option<PathBuf>,
    /// Engine-discovered mmproj vision sidecar; `None` when not discovered.
    pub mmproj: Option<PathBuf>,
    /// KV formats the model accepts; `None` = unknown. Elicited from the
    /// engine's `kv=tq3` rejection ("supported: …") or a plan rejection.
    pub kv_formats: Option<Vec<String>>,
    /// Speculative backends, from the engine's own plan validation: a backend
    /// the engine rejects ("requested drafter unavailable") is `No`; one it
    /// accepts is `Yes`. Unknown = probe failed or not run.
    pub dspark: Support,
    pub mtp: Support,
    pub suffix: Support,
    pub hybrid: Support,
    /// The model's own declared context limit from its GGUF metadata
    /// (`<arch>.context_length`); `None` = unknown. Caps the Ctx choices.
    pub context_limit: Option<u64>,
}

impl ModelFacts {
    /// True when no probe learned anything — a failed probe, not a
    /// capability verdict.
    pub fn is_empty(&self) -> bool {
        self.architecture.is_none()
            && self.dflash2.is_none()
            && self.mmproj.is_none()
            && self.kv_formats.is_none()
            && self.context_limit.is_none()
            && self.dspark == Support::Unknown
            && self.mtp == Support::Unknown
            && self.suffix == Support::Unknown
            && self.hybrid == Support::Unknown
    }

    /// Fold probe results in: known values win, `Unknown` never erases what
    /// is already known.
    pub fn merge(&mut self, other: ModelFacts) {
        if other.architecture.is_some() {
            self.architecture = other.architecture;
        }
        if other.dflash2.is_some() {
            self.dflash2 = other.dflash2;
        }
        if other.mmproj.is_some() {
            self.mmproj = other.mmproj;
        }
        if other.kv_formats.is_some() {
            self.kv_formats = other.kv_formats;
        }
        if other.context_limit.is_some() {
            self.context_limit = other.context_limit;
        }
        for (dst, src) in [
            (&mut self.dspark, other.dspark),
            (&mut self.mtp, other.mtp),
            (&mut self.suffix, other.suffix),
            (&mut self.hybrid, other.hybrid),
        ] {
            if src != Support::Unknown {
                *dst = src;
            }
        }
    }
}

/// Model facts read straight from a GGUF header (no engine subprocess).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct GgufInfo {
    pub architecture: Option<String>,
    pub context_length: Option<u64>,
}

/// Parse a `seppia doctor <model> --json` report into per-model facts.
/// `None` when the report is malformed or the model check itself failed —
/// a failed probe is "unknown", never "unsupported".
pub fn parse_doctor_model_json(json: &str) -> Option<ModelFacts> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let model = value.get("model")?;
    let truthy = |key: &str| model.get(key).and_then(serde_json::Value::as_bool).unwrap_or(false);
    if !truthy("ok") || !truthy("exists") {
        return None;
    }
    let path_field = |key: &str| {
        model
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    Some(ModelFacts {
        architecture: model
            .get("family")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        dflash2: path_field("dflash2"),
        mmproj: path_field("mmproj"),
        // The engine does not report supported KV formats per model; the
        // app fills this in from a plan rejection when one occurs.
        kv_formats: None,
        // No engine report covers MTP for GGUF models yet (separate
        // capability-report prerequisite). Never guess.
        mtp: Support::Unknown,
        ..Default::default()
    })
}

/// Read the model's own metadata from a GGUF header: architecture and the
/// declared context length. Pure file parsing — no engine subprocess. A
/// truncated or foreign file is `None` (unknown), never an error claim.
pub fn read_gguf_info(path: &std::path::Path) -> Option<GgufInfo> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).ok()?;
    if &magic != b"GGUF" {
        return None;
    }
    let version = read_u32_le(&mut f)?;
    if version > 3 {
        return None;
    }
    // v2/v3: tensor_count (u64), then metadata kv_count (u64), then pairs.
    let _tensor_count = read_u64_le(&mut f)?;
    let kv_count = read_u64_le(&mut f)?;
    let mut info = GgufInfo::default();
    for _ in 0..kv_count {
        let key = read_gguf_string(&mut f)?;
        let type_id = read_u32_le(&mut f)?;
        let want_arch = key == "general.architecture" && type_id == 8 && info.architecture.is_none();
        let want_ctx = key.ends_with(".context_length")
            && info.context_length.is_none()
            && matches!(type_id, 4 | 5 | 10);
        if want_arch {
            info.architecture = Some(read_gguf_string(&mut f)?);
        } else if want_ctx {
            info.context_length = Some(match type_id {
                4 => read_u32_le(&mut f)? as u64,
                5 => read_i32_le(&mut f)? as u64,
                _ => read_u64_le(&mut f)?,
            });
        } else {
            skip_gguf_value(&mut f, type_id)?;
        }
    }
    Some(info)
}

fn read_u32_le(f: &mut std::fs::File) -> Option<u32> {
    let mut b = [0u8; 4];
    f.read_exact(&mut b).ok()?;
    Some(u32::from_le_bytes(b))
}

fn read_i32_le(f: &mut std::fs::File) -> Option<i32> {
    let mut b = [0u8; 4];
    f.read_exact(&mut b).ok()?;
    Some(i32::from_le_bytes(b))
}

fn read_u64_le(f: &mut std::fs::File) -> Option<u64> {
    let mut b = [0u8; 8];
    f.read_exact(&mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

fn read_gguf_string(f: &mut std::fs::File) -> Option<String> {
    let len = read_u64_le(f)?;
    // Metadata strings we actually keep are small; a bogus huge length fails
    // the read and surfaces as `None` rather than an allocation bomb.
    if len > 1 << 20 {
        return None;
    }
    let mut b = vec![0u8; len as usize];
    f.read_exact(&mut b).ok()?;
    String::from_utf8(b).ok()
}

fn gguf_elem_size(type_id: u32) -> Option<u64> {
    match type_id {
        // 0 UINT8, 1 INT8, 7 BOOL are all one byte.
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4 | 5 | 6 => Some(4),
        8 => None, // variable length: handled per element
        9 => None, // nested array: handled per element
        10 | 11 | 12 => Some(8),
        _ => None,
    }
}

/// Skip a value without reading it: fixed sizes and strings seek past their
/// bytes, so huge metadata (tokenizer blobs, chat templates) costs nothing.
fn skip_gguf_value(f: &mut std::fs::File, type_id: u32) -> Option<()> {
    use std::io::Seek;
    match type_id {
        8 => {
            let len = read_u64_le(f)?;
            f.seek(std::io::SeekFrom::Current(len as i64)).ok()?;
            Some(())
        }
        9 => {
            let elem = read_u32_le(f)?;
            let n = read_u64_le(f)?;
            match gguf_elem_size(elem) {
                Some(size) => {
                    f.seek(std::io::SeekFrom::Current(size.saturating_mul(n) as i64)).ok()?;
                }
                None => {
                    for _ in 0..n {
                        skip_gguf_value(f, elem)?;
                    }
                }
            }
            Some(())
        }
        _ => {
            let size = gguf_elem_size(type_id)?;
            f.seek(std::io::SeekFrom::Current(size as i64)).ok()?;
            Some(())
        }
    }
}

/// Extract the model-supported KV list from a plan rejection
/// ("… unsupported by model (supported: bf16, fp8, …)"), if present.
pub fn parse_kv_supported_list(text: &str) -> Option<Vec<String>> {
    let (_, rest) = text.split_once("unsupported by model (supported: ")?;
    let list: Vec<String> = rest
        .split(')')
        .next()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if list.is_empty() { None } else { Some(list) }
}

/// Drafter backend choices, filtered to what the selected model can use:
/// `auto`/`none` always; `dflash2` only with discovered drafter weights;
/// `dspark`/`mtp`/`suffix`/`hybrid` hidden only when the engine positively
/// rejects them ("requested drafter unavailable"). Unknown keeps the choice
/// offered.
pub fn drafter_options(facts: Option<&ModelFacts>) -> Vec<String> {
    let mut out = vec!["auto".to_string(), "none".to_string()];
    match facts {
        Some(f) => {
            if f.dflash2.is_some() {
                out.push("dflash2".to_string());
            }
            if f.dspark != Support::No {
                out.push("dspark".to_string());
            }
            if f.mtp != Support::No {
                out.push("mtp".to_string());
            }
            if f.suffix != Support::No {
                out.push("suffix".to_string());
            }
            if f.hybrid != Support::No {
                out.push("hybrid".to_string());
            }
        }
        None => out.extend(["dflash2", "dspark", "mtp", "suffix", "hybrid"].into_iter().map(String::from)),
    }
    out
}

/// Context-window choices, capped at the model's own declared context length
/// from its GGUF metadata. `auto` always stays; unknown limit keeps every
/// engine choice.
pub fn ctx_options(facts: Option<&ModelFacts>) -> Vec<String> {
    const BASE: &[&str] = &["auto", "4096", "8192", "16384", "32768", "65536", "131072", "262144", "524288", "1048576"];
    match facts.and_then(|f| f.context_limit) {
        Some(limit) => BASE
            .iter()
            .filter(|choice| {
                **choice == "auto" || choice.parse::<u64>().map_or(true, |n| n <= limit)
            })
            .map(|s| s.to_string())
            .collect(),
        None => BASE.iter().map(|s| s.to_string()).collect(),
    }
}

/// KV quant choices: the engine's full list, narrowed to the formats the
/// selected model is known to accept. Unknown → full list.
pub fn kv_options(facts: Option<&ModelFacts>) -> Vec<String> {
    match facts.and_then(|f| f.kv_formats.as_ref()) {
        Some(supported) => KV_QUANTS
            .iter()
            .filter(|fmt| supported.iter().any(|s| s == *fmt))
            .map(|s| s.to_string())
            .collect(),
        None => KV_QUANTS.iter().map(|s| s.to_string()).collect(),
    }
}

/// Whether a Configure field applies to the selected model. Form-state
/// dependents hide with their master flag; capability dependents hide only
/// on a positive `Support::No` (unknown keeps the field visible).
pub fn configure_field_visible(_facts: Option<&ModelFacts>, form: &Form, field: Field) -> bool {
    match field {
        // Dependent on an active speculative backend.
        Field::DrafterPath | Field::DraftTokens | Field::MinConfidence => form.drafter != "none",
        // Dependent on vision being enabled.
        Field::VisionPath => form.vision != "off",
        // Sealed KV formats cannot use a resident window.
        Field::KvResident => !form.kv_quant.starts_with("seal"),
        // Capability-gated: hidden only on a positive negative for the
        // field's own capability. ModelFacts has no vision/MoE/checkpoint
        // negative yet (the engine does not report them per model), so these
        // stay visible; the hooks activate when the capability report lands.
        Field::Vision | Field::MoeHostBudget | Field::CheckpointSlots => true,
        _ => true,
    }
}

/// Whether a global Settings field applies to the selected model. Setup-only
/// and hardware-policy settings are always visible; model-dependent settings
/// hide only on a positive negative (none exist yet → all visible).
pub fn settings_field_visible(_facts: Option<&ModelFacts>, _field: SettingsField) -> bool {
    // moe-host-budget / kv-host-budget are the model-dependent candidates;
    // the engine reports no per-model support for them yet, so hiding would
    // be a guess. Keep everything visible until a positive negative exists.
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    // Real `seppia doctor <gguf> --json` output captured 2027-01-01
    // (seppia 0.8.7, Qwen4-35B-A3B UD-IQ4_XS shard 1), trimmed to the keys
    // this module reads.
    const DOCTOR_JSON: &str = r#"{
        "ok": true,
        "version": "0.8.7",
        "model": {
            "ok": true,
            "exists": true,
            "path": "C:\\models\\Qwen4-35B-A3B\\UD-IQ4_XS\\Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf",
            "format": "gguf",
            "family": "qwen4",
            "dflash2": "C:\\models\\Qwen4-35B-A3B\\DFlash2",
            "mmproj": "",
            "ple_env": ""
        }
    }"#;

    #[test]
    fn parses_real_doctor_model_report() {
        let facts = parse_doctor_model_json(DOCTOR_JSON).expect("valid report");
        assert_eq!(facts.architecture.as_deref(), Some("qwen4"));
        assert_eq!(facts.dflash2.as_deref(), Some(Path::new("C:\\models\\Qwen4-35B-A3B\\DFlash2")));
        // Empty string means "not discovered", not a path.
        assert_eq!(facts.mmproj, None);
        // The engine does not report these per model today.
        assert_eq!(facts.kv_formats, None);
        assert_eq!(facts.mtp, Support::Unknown);
    }

    #[test]
    fn vision_sidecar_becomes_a_path_when_present() {
        let json = DOCTOR_JSON.replace("\"mmproj\": \"\"", "\"mmproj\": \"C:\\\\m\\\\mmproj.gguf\"");
        let facts = parse_doctor_model_json(&json).unwrap();
        assert_eq!(facts.mmproj.as_deref(), Some(Path::new("C:\\m\\mmproj.gguf")));
    }

    #[test]
    fn missing_or_unhealthy_model_report_is_none() {
        assert!(parse_doctor_model_json("{}").is_none());
        assert!(parse_doctor_model_json(r#"{"model": {"ok": false, "exists": true}}"#).is_none());
        assert!(parse_doctor_model_json(r#"{"model": {"ok": true, "exists": false}}"#).is_none());
        assert!(parse_doctor_model_json("not json").is_none());
    }

    #[test]
    fn parses_kv_supported_list_from_plan_rejection() {
        let text = "GPU Memory Plan: INFEASIBLE (requested kv format 'fp4' is unsupported by model (supported: bf16, fp8, int8, seal4, seal42, seal3, seal2))\n";
        let list = parse_kv_supported_list(text).expect("kv list");
        let want = ["bf16", "fp8", "int8", "seal4", "seal42", "seal3", "seal2"];
        assert_eq!(list.len(), want.len());
        for (got, expected) in list.iter().zip(want) {
            assert_eq!(got, expected);
        }
        assert_eq!(parse_kv_supported_list("GPU Memory Plan: FEASIBLE"), None);
    }

    fn form(drafter: &str, vision: &str, kv: &str) -> Form {
        Form {
            drafter: drafter.into(),
            vision: vision.into(),
            kv_quant: kv.into(),
            ..Form::default()
        }
    }

    #[test]
    fn kv_options_unknown_keeps_full_engine_list() {
        let full: Vec<String> = KV_QUANTS.iter().map(|s| s.to_string()).collect();
        assert_eq!(kv_options(None), full);
        assert_eq!(full.len(), 12);
    }

    #[test]
    fn kv_options_known_filters_to_supported_formats_in_base_order() {
        let facts = ModelFacts {
            kv_formats: Some(vec!["int8".into(), "bf16".into()]),
            ..Default::default()
        };
        assert_eq!(kv_options(Some(&facts)), vec!["bf16".to_string(), "int8".to_string()]);
    }

    #[test]
    fn drafter_options_unknown_offers_every_backend_including_mtp() {
        let opts = drafter_options(None);
        assert_eq!(opts.len(), 7);
        assert!(opts.contains(&"mtp".to_string()));
    }

    #[test]
    fn drafter_options_drop_engine_rejected_and_undiscovered_backends() {
        // Probe verdicts: engine positively rejects dspark/mtp/hybrid;
        // dflash2 was never discovered. Only suffix survives.
        let facts = ModelFacts {
            dspark: Support::No,
            mtp: Support::No,
            hybrid: Support::No,
            suffix: Support::Yes,
            ..Default::default()
        };
        let opts = drafter_options(Some(&facts));
        assert_eq!(opts, vec!["auto".to_string(), "none".to_string(), "suffix".to_string()]);
    }

    #[test]
    fn drafter_options_need_discovery_for_dflash2() {
        // A model with no discovered drafter weights never offers dflash2,
        // even when the other backends are unknown.
        let facts = ModelFacts::default();
        let opts = drafter_options(Some(&facts));
        assert!(!opts.contains(&"dflash2".to_string()), "dflash2 offered without discovery: {opts:?}");
        assert_eq!(opts.len(), 6); // auto, none, dspark, mtp, suffix, hybrid
        // Discovered weights bring dflash2 back.
        let mut discovered = facts.clone();
        discovered.dflash2 = Some(PathBuf::from("C:\\m\\DFlash2"));
        let opts = drafter_options(Some(&discovered));
        assert!(opts.contains(&"dflash2".to_string()));
        assert_eq!(opts.len(), 7);
    }

    #[test]
    fn ctx_options_cap_at_the_models_declared_limit() {
        let facts = ModelFacts { context_limit: Some(32768), ..Default::default() };
        assert_eq!(
            ctx_options(Some(&facts)),
            ["auto", "4096", "8192", "16384", "32768"].into_iter().map(String::from).collect::<Vec<String>>()
        );
        let big = ModelFacts { context_limit: Some(262144), ..Default::default() };
        assert_eq!(ctx_options(Some(&big)).len(), 8); // auto..262144
        let tiny = ModelFacts { context_limit: Some(1024), ..Default::default() };
        assert_eq!(ctx_options(Some(&tiny)), vec!["auto".to_string()]);
        // Unknown limit keeps every engine choice.
        assert_eq!(ctx_options(None).len(), 10);
        assert_eq!(ctx_options(Some(&ModelFacts::default())).len(), 10);
    }

    fn gguf_pair(key: &str, type_id: u32, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(key.len() as u64).to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(&type_id.to_le_bytes());
        out.extend_from_slice(value);
        out
    }

    fn gguf_string(s: &str) -> Vec<u8> {
        let mut out = (s.len() as u64).to_le_bytes().to_vec();
        out.extend_from_slice(s.as_bytes());
        out
    }

    fn synth_gguf(pairs: Vec<Vec<u8>>) -> Vec<u8> {
        let mut out = b"GGUF".to_vec();
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes()); // tensor_count
        out.extend_from_slice(&(pairs.len() as u64).to_le_bytes());
        for pair in pairs {
            out.extend_from_slice(&pair);
        }
        out
    }

    fn write_temp_gguf(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("seppia-tui-{name}-{}.gguf", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn reads_architecture_and_context_length_from_gguf_header() {
        let mut array_value = 4u32.to_le_bytes().to_vec(); // element type u32
        array_value.extend_from_slice(&2u64.to_le_bytes()); // count
        array_value.extend_from_slice(&1u32.to_le_bytes());
        array_value.extend_from_slice(&2u32.to_le_bytes());
        let bytes = synth_gguf(vec![
            gguf_pair("general.architecture", 8, &gguf_string("nemochonk")),
            gguf_pair("general.name", 8, &gguf_string("skipped string")),
            gguf_pair("nemochonk.expert_weights_norm", 7, &[1u8]), // bool: one byte
            gguf_pair("nemochonk.context_length", 4, &32768u32.to_le_bytes()),
            gguf_pair("nemochonk.array", 9, &array_value),
            gguf_pair("nemochonk.trailing", 10, &7u64.to_le_bytes()),
        ]);
        let path = write_temp_gguf("gguf-read", &bytes);
        let info = read_gguf_info(&path).expect("valid gguf");
        let _ = std::fs::remove_file(&path);
        assert_eq!(info.architecture.as_deref(), Some("nemochonk"));
        assert_eq!(info.context_length, Some(32768));
    }

    #[test]
    fn gguf_reader_rejects_garbage_truncation_and_future_versions() {
        // Wrong magic.
        let mut bytes = synth_gguf(vec![]);
        bytes[0] = b'X';
        let path = write_temp_gguf("gguf-magic", &bytes);
        assert!(read_gguf_info(&path).is_none());
        let _ = std::fs::remove_file(&path);
        // Truncated mid-metadata.
        let bytes = synth_gguf(vec![gguf_pair("general.architecture", 8, &gguf_string("x"))]);
        let path = write_temp_gguf("gguf-trunc", &bytes[..bytes.len() - 3]);
        assert!(read_gguf_info(&path).is_none());
        let _ = std::fs::remove_file(&path);
        // Version beyond 3.
        let mut bytes = synth_gguf(vec![]);
        bytes[4..8].copy_from_slice(&4u32.to_le_bytes());
        let path = write_temp_gguf("gguf-version", &bytes);
        assert!(read_gguf_info(&path).is_none());
        let _ = std::fs::remove_file(&path);
        // Missing file.
        assert!(read_gguf_info(std::path::Path::new("no-such-model.gguf")).is_none());
    }

    #[test]
    fn gguf_u64_context_length_is_read() {
        let bytes = synth_gguf(vec![gguf_pair("test.context_length", 10, &262144u64.to_le_bytes())]);
        let path = write_temp_gguf("gguf-u64", &bytes);
        let info = read_gguf_info(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(info.context_length, Some(262144));
    }

    #[test]
    fn merge_keeps_known_values_and_never_erases_with_unknown() {
        let mut facts = ModelFacts {
            context_limit: Some(32768),
            mtp: Support::Yes,
            ..Default::default()
        };
        facts.merge(ModelFacts {
            context_limit: None,
            mtp: Support::Unknown,
            dspark: Support::No,
            kv_formats: Some(vec!["bf16".into()]),
            ..Default::default()
        });
        assert_eq!(facts.context_limit, Some(32768), "unknown erased a known value");
        assert_eq!(facts.mtp, Support::Yes, "unknown probe erased a known verdict");
        assert_eq!(facts.dspark, Support::No);
        assert_eq!(facts.kv_formats, Some(vec!["bf16".to_string()]));
    }

    #[test]
    fn empty_facts_mean_a_failed_probe() {
        assert!(ModelFacts::default().is_empty());
        let mut facts = ModelFacts::default();
        facts.context_limit = Some(1);
        assert!(!facts.is_empty());
        let mut all_unknown_verdicts = ModelFacts::default();
        all_unknown_verdicts.dspark = Support::No;
        assert!(!all_unknown_verdicts.is_empty());
    }

    #[test]
    fn unknown_facts_hide_no_configure_field() {
        let f = form("auto", "dynamic", "int8");
        for field in crate::app::configure_fields() {
            assert!(
                configure_field_visible(None, &f, *field),
                "{:?} hidden while capabilities are unknown",
                field
            );
        }
    }

    #[test]
    fn dependent_fields_follow_form_state() {
        let f = form("none", "off", "seal2");
        assert!(!configure_field_visible(None, &f, Field::DrafterPath));
        assert!(!configure_field_visible(None, &f, Field::VisionPath));
        assert!(!configure_field_visible(None, &f, Field::KvResident));
        assert!(!configure_field_visible(None, &f, Field::DraftTokens));
        assert!(!configure_field_visible(None, &f, Field::MinConfidence));
        // An active backend and non-sealed KV keep the dependents visible.
        let g = form("auto", "dynamic", "int8");
        assert!(configure_field_visible(None, &g, Field::DrafterPath));
        assert!(configure_field_visible(None, &g, Field::VisionPath));
        assert!(configure_field_visible(None, &g, Field::KvResident));
        assert!(configure_field_visible(None, &g, Field::DraftTokens));
        assert!(configure_field_visible(None, &g, Field::MinConfidence));
    }

    #[test]
    fn settings_visibility_is_unknown_safe() {
        for field in crate::app::settings_fields() {
            assert!(settings_field_visible(None, *field), "{:?} hidden with unknown facts", field);
        }
    }
}