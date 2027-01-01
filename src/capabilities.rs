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
    /// `doctor model.family` (e.g. `qwen4`); `None` when unknown.
    pub architecture: Option<String>,
    /// Engine-discovered DFlash2 drafter directory; `None` when not discovered.
    pub dflash2: Option<PathBuf>,
    /// Engine-discovered mmproj vision sidecar; `None` when not discovered.
    pub mmproj: Option<PathBuf>,
    /// KV formats the model accepts; `None` = unknown. Filled from a plan
    /// rejection when the engine names the supported list.
    pub kv_formats: Option<Vec<String>>,
    /// MTP support. The engine does not report it for GGUF today → `Unknown`.
    pub mtp: Support,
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
    })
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

/// Drafter backend choices: the engine's full set, minus backends the model
/// is known not to support. Unknown support keeps the choice offered.
pub fn drafter_options(facts: Option<&ModelFacts>) -> Vec<String> {
    let base = ["auto", "none", "dspark", "dflash2", "mtp", "suffix", "hybrid"];
    base
        .iter()
        .filter(|backend| {
            // Only a positive "model lacks MTP" removes the choice.
            **backend != "mtp" || facts.map_or(true, |f| f.mtp != Support::No)
        })
        .map(|s| s.to_string())
        .collect()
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
    fn drafter_options_drops_mtp_when_model_lacks_it() {
        let facts = ModelFacts { mtp: Support::No, ..Default::default() };
        let opts = drafter_options(Some(&facts));
        assert!(!opts.contains(&"mtp".to_string()));
        assert_eq!(opts.len(), 6);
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