//! GPU probing (nvidia-smi) and VRAM budget math.

use std::process::Command;

#[derive(Clone, Debug, PartialEq)]
pub struct GpuInfo {
    pub name: String,
    pub total_mib: u64,
    pub used_mib: u64,
    pub free_mib: u64,
}

fn parse_mib(s: &str) -> Option<u64> {
    s.trim().trim_end_matches(" MiB").trim_end_matches("MiB").trim().parse().ok()
}

pub fn parse_nvidia_smi_csv(text: &str) -> Option<GpuInfo> {
    let line = text.lines().find(|l| !l.trim().is_empty())?;
    let parts: Vec<&str> = line.split(',').collect();
    if parts.len() < 4 {
        return None;
    }
    Some(GpuInfo {
        name: parts[0].trim().to_string(),
        total_mib: parse_mib(parts[1])?,
        used_mib: parse_mib(parts[2])?,
        free_mib: parse_mib(parts[3])?,
    })
}

pub fn budget_mib(total: u64, percent: u64) -> u64 {
    // Nearest MiB: example 16384 * 95% -> 15565 (15564.8 rounds up).
    (total * percent + 50) / 100
}

pub fn budget_arg(mode: &str, percent: u64, absolute: u64, total: Option<u64>) -> String {
    match mode {
        "percent" => match total {
            Some(t) => format!("{}MiB", budget_mib(t, percent)),
            None => "auto".into(),
        },
        "absolute" => format!("{}MiB", absolute),
        _ => "auto".into(),
    }
}

pub fn guard_ok(free_mib: u64, guard_free_mib: u64) -> bool {
    free_mib >= guard_free_mib
}

/// Parse `nvidia-smi --query-compute-apps=pid,process_name,used_memory`
/// into (pid, process name) pairs — who is holding GPU memory right now.
pub fn parse_holders(text: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() >= 2 {
            if let Ok(pid) = parts[0].trim().parse() {
                out.push((pid, parts[1].trim().to_string()));
            }
        }
    }
    out
}

pub fn gpu_holders() -> Vec<(u32, String)> {
    let out = match Command::new("nvidia-smi")
        .args(["--query-compute-apps=pid,process_name,used_memory", "--format=csv,noheader"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    parse_holders(&String::from_utf8_lossy(&out.stdout))
}

pub fn probe_nvidia_smi() -> Option<GpuInfo> {
    let out = Command::new("nvidia-smi")
        .args(["--query-gpu=name,memory.total,memory.used,memory.free", "--format=csv,noheader"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_nvidia_smi_csv(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi_csv_row() {
        let info = parse_nvidia_smi_csv("Test GPU, 16384 MiB, 12900 MiB, 3484 MiB\n").unwrap();
        assert_eq!(info.name, "Test GPU");
        assert_eq!(info.total_mib, 16384);
        assert_eq!(info.used_mib, 12900);
        assert_eq!(info.free_mib, 3484);
    }

    #[test]
    fn parses_nvidia_smi_returns_none_on_garbage() {
        assert!(parse_nvidia_smi_csv("no gpu here").is_none());
    }

    #[test]
    fn budget_percent_floors() {
        assert_eq!(budget_mib(16384, 95), 15565);
        assert_eq!(budget_mib(100, 95), 95);
    }

    #[test]
    fn budget_arg_percent_uses_total() {
        assert_eq!(budget_arg("percent", 95, 15565, Some(16384)), "15565MiB");
    }

    #[test]
    fn budget_arg_absolute_and_auto() {
        assert_eq!(budget_arg("absolute", 95, 12000, Some(16384)), "12000MiB");
        assert_eq!(budget_arg("auto", 95, 15565, Some(16384)), "auto");
        assert_eq!(budget_arg("percent", 95, 15565, None), "auto");
    }

    #[test]
    fn parses_compute_app_rows() {
        let h = parse_holders("7140, C:\\path\\strata.exe, [N/A]\n12, other.exe, 100 MiB\n");
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].0, 7140);
        assert!(h[0].1.ends_with("strata.exe"));
        assert!(parse_holders("").is_empty());
        assert!(parse_holders("garbage line").is_empty());
    }

    #[test]
    fn guard_blocks_when_free_below_threshold() {
        assert!(!guard_ok(2984, 14000));
        assert!(guard_ok(15000, 14000));
    }
}
