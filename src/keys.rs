//! Single source of truth for panes and footer key hints.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Models,
    Smart,
    Configure,
    Preview,
    Settings,
    Profiles,
}

pub fn hints_for(pane: Pane) -> &'static [(&'static str, &'static str)] {
    match pane {
        Pane::Models => &[
            ("Tab", "next pane"),
            ("j/k", "move"),
            ("Enter", "select model"),
            ("r", "rescan"),
            ("?", "help"),
            ("q", "quit"),
        ],
        Pane::Smart => &[
            ("Tab", "next pane"),
            ("d", "preflight"),
            ("l", "preflight + launch"),
            ("!", "launch now"),
            ("s", "settings"),
            ("p", "profiles"),
            ("q", "quit/stop"),
        ],
        Pane::Configure => &[
            ("Tab", "next pane"),
            ("j/k", "move"),
            ("Enter", "options / edit"),
            ("d", "dry-run"),
            ("l", "launch"),
            ("!", "launch"),
            ("s", "settings"),
            ("p", "profiles"),
            ("q", "quit/stop"),
        ],
        Pane::Preview => &[
            ("Tab", "next pane"),
            ("d", "dry-run"),
            ("l", "launch"),
            ("!", "launch"),
            ("s", "settings"),
            ("p", "profiles"),
            ("q", "quit/stop"),
        ],
        Pane::Settings => &[
            ("Tab", "next pane"),
            ("j/k", "move"),
            ("Enter", "edit / +/-"),
            ("q", "quit/stop"),
        ],
        Pane::Profiles => &[
            ("Tab", "next pane"),
            ("j/k", "move"),
            ("Enter", "load profile"),
            ("Space", "save current"),
            ("x/Delete", "delete profile"),
            ("q", "quit/stop"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pane_has_hints() {
        for pane in [Pane::Models, Pane::Smart, Pane::Configure, Pane::Preview, Pane::Settings, Pane::Profiles] {
            assert!(!hints_for(pane).is_empty(), "{pane:?} has no hints");
        }
    }

    #[test]
    fn smart_hints_expose_the_gated_launch_flow() {
        let keys: Vec<&str> = hints_for(Pane::Smart).iter().map(|(k, _)| *k).collect();
        assert!(keys.contains(&"d"));
        assert!(keys.contains(&"l"));
        assert!(keys.contains(&"!"));
    }

    #[test]
    fn configure_hints_include_launch_and_dry_run() {
        let keys: Vec<&str> = hints_for(Pane::Configure).iter().map(|(k, _)| *k).collect();
        assert!(keys.contains(&"l"));
        assert!(keys.contains(&"d"));
    }
}
