# Fix reviewed TUI bugs

Status: implementation plan for the confirmed review findings. The Guided Smart Start design and engine capability-report prerequisite remain separate and unapproved; Loop is untouched.

## Approach

Use systematic debugging and strict TDD. Add a regression test, run it against the current code and confirm the failure, then make the smallest production change and rerun the focused test. Preserve the pre-existing `README.md` modification.

## Tasks

1. **Plan verdict parsing** (`src/launch.rs`)
   - Add failing tests for an explicit FEASIBLE verdict with a nonzero exit and for unknown plan output with exit 0.
   - Require an explicit FEASIBLE verdict and exit code 0; never infer feasibility from an unknown message.

2. **PATH executable discovery** (`src/config.rs`)
   - Add a regression test using the platform's `PATH` separator and a temporary executable.
   - Replace `MAIN_SEPARATOR` splitting with `std::env::split_paths` in both discovery paths.

3. **Invalid config preservation** (`src/config.rs`)
   - Add a failing test proving `save_config` must not overwrite an existing invalid config.
   - Validate an existing file before saving and return an error without modifying it.

4. **Test configuration isolation** (`src/app.rs`)
   - Add a failing regression test for profile deletion using an isolated config path.
   - Make the app's config destination injectable; production defaults to `config_path()`, tests use a temporary file.

5. **Empty rescan** (`src/app.rs`)
   - Add a failing test with a previously selected model and an empty explicit model root.
   - Clear the stale form and transient editing/dropdown state when no model is found.

6. **Monitor cleanup and dry-run freshness** (`src/app.rs`)
   - Add failing tests for monitor shutdown on child exit and for ignoring a plan from an older form/request.
   - Stop and join the monitor before replacing it or when the child exits; associate plan messages with a request/form generation and ignore stale results.

7. **Bounded HTTP requests** (`src/http.rs`)
   - Add a failing test with a local server returning an oversized response.
   - Use connect timeouts and a bounded response read; retain read/write timeouts.

8. **Small-terminal rendering** (`src/ui.rs`)
   - Add ratatui `TestBackend` regression tests for tiny areas, long wrapped values, and an open dropdown.
   - Make rectangle arithmetic saturating, wrap long text, reserve a separate dropdown panel instead of overlaying fields, and avoid squeezing all panes into tiny strips.

9. **Verification**
   - Run focused tests after each change, then `cargo test --all-targets`, release tests, `cargo check --all-targets`, and release build.
   - Run rustfmt and Clippy if their components are available; otherwise report the exact unavailable checks.
   - Confirm only intended source/plan files changed and `README.md` remains untouched by this pass.

## Deferred

- Comprehensive per-model capability filtering requires the separately approved engine capability report.
- The Guided Smart Start launch/preflight flow is not implemented by this bug-fix pass.
- No Qwen4 Loop option or Loop work.
