# Guided Smart Start — implementation plan

Spec: `docs/superpowers/specs/2026-12-31-guided-smart-start-design.md` (approved; review decisions incorporated there).
Branch: `fix/reviewed-tui-bugs`. The bug-fix pass changes stay uncommitted in the same tree; this pass adds on top and also stays uncommitted (matches session precedent: owner reviews, then commits). The pre-existing `README.md` modification is preserved. No Loop work. `cargo fmt`/`cargo clippy` are unavailable on this toolchain (known); verification is `cargo test`, `cargo check --all-targets`, `cargo build`, `cargo build --release`, `git diff --check`.

## Current-state facts (verified 2027-01-01)

- Engine installed: `C:\Users\Caua\Source\Repos\3 Opensource\seppia\bin\seppia.exe`, **v0.8.7**.
- `seppia doctor <model.gguf> --json` returns a `model` object: `{ ok, exists, path, format, family, dflash2, mmproj, ple_env }`. For Qwen4-35B-A3B: `family: "qwen4"`, `dflash2: <dir>`, `mmproj: ""`.
- **The engine does NOT report** MTP support, supported KV formats, or full backend capability lists for GGUF models. The spec's stable capability report is a separate engine prerequisite with its own approval — it does not exist yet.
- Therefore the TUI ships the **consumer side** (schema, parser, cache, visibility engine, Smart Start, gated launch, layout) and treats everything the engine does not report as `Unknown`. Per spec: unknown is never presented as unsupported and never hides a valid choice. Positive engine signals available today: doctor `family`/`dflash2`/`mmproj`, and plan-rejection `model_kv_supported` ("unsupported by model (supported: …)").
- Bug-fix pass already landed: wrapping in Configure, reserved dropdown area, tiny-terminal single-pane mode, generation-guarded async messages, launch rollback. Do not redo.

## Design decisions

1. **New module `src/capabilities.rs`** — pure data + parsers + visibility rules. `Support { Unknown, Yes, No }`; `ModelFacts { architecture, dflash2, mmproj, kv_formats, mtp }`. Parsers: `parse_doctor_model_json`, `parse_kv_supported_list`. Rules: `drafter_options`, `kv_options`, `configure_field_visible`, `settings_field_visible`.
2. **Probe**: `seppia doctor <model_path> --json` on a background thread, cached by `(exe, model_path)`; cache cleared on rescan and exe change; skipped when the exe is not a concrete file (avoids spawning probes for a bare `"seppia"` fallback in tests). Stale messages (exe mismatch) dropped; failures not cached (retry next select); only successful facts cached.
3. **Visibility replaces `(n/a)`**: `field_disabled` and the `(n/a)` display are removed. Dependent fields are hidden instead, per spec ("hide the path when no drafter is active…"). Navigation, dropdowns, and rendering use `visible_configure_fields()` / `visible_settings_fields()`; the static `configure_fields()`/`settings_fields()` remain for `--print-profile` and as the base list.
   - Hidden form-state rules (ship today): `DrafterPath` when `drafter == "none"`; `VisionPath` when `vision == "off"`; `KvResident` when `kv_quant` starts with `seal`; `DraftTokens`/`MinConfidence` when `drafter == "none"` (no active speculative backend).
   - Capability rules (mechanism ships today, data arrives with the engine report): `Drafter` options drop `mtp` when `facts.mtp == No`; `KvQuant` options intersect `facts.kv_formats` when known (real today: plan-rejection merge); `Vision`/`VisionPath`/`MoeHostBudget`/`CheckpointSlots` hidden only on a positive `No` (none today → visible, unknown-safe); settings `MoeHostBudget`/`KvHostBudget` same rule.
4. **Gated launch**: `l` = if a feasible plan already covers the exact current form (`!dirty`), spawn; otherwise run ONE preflight (`do_dry_run`) and set `pending_launch { generation, form }`. On `Msg::Plan` with matching generation+form: feasible → spawn (`spawn_serve_now`); infeasible → status "preflight: INFEASIBLE … — not launching; ! overrides" + log reason, no spawn. `!` = spawn immediately (existing override + rollback semantics). `invalidate_plan()` clears `pending_launch` (form edits void the gate); stale-plan paths also clear it.
5. **Smart Start pane**: new `Pane::Smart` between Models and Configure(Advanced). Summary lines: model, ctx, drafter(+path), kv-quant, vision, capability line (family / dflash2 / vision sidecar / mtp / kv formats, each honest about unknown), plan/launch state, key hints. `d`/`l`/`!`/`s`/`p`/`r` work there; j/k/Enter are no-ops. Tab order becomes 6 panes.
6. **Narrow layout**: replace the fixed 33/33/34 vertical split (medium-narrow, middle ≥ 12) with a content-aware stack: optional 1-row model summary (hidden when Models is active), active pane `Min(1)`, optional 3-row compact status (hidden when Preview is active). Wide (≥ 80 cols) keeps three columns. Tiny (< 12 middle rows) keeps active-pane-only. Preview gains wrapping so long commands/paths/logs are not truncated.
7. **Conservative defaults**: unchanged — `template_for` + `apply_settings` already derive drafter/kv/vision from discovered companions; spec goal 4 is met by this plus capability-aware options. Verified by tests, not rewritten.

## Tasks (TDD: write the failing test first, run it red, implement, run green)

### Task 1 — `src/capabilities.rs` (new module)

Add `pub mod capabilities;` to `src/lib.rs`. Create the module with:

```rust
pub enum Support { Unknown, Yes, No }   // Clone, Copy, Debug, PartialEq, Eq, Default(Unknown)

pub struct ModelFacts {                 // Clone, Debug, PartialEq, Default
    pub architecture: Option<String>,   // doctor model.family, non-empty
    pub dflash2: Option<PathBuf>,       // doctor model.dflash2, non-empty
    pub mmproj: Option<PathBuf>,        // doctor model.mmproj, non-empty
    pub kv_formats: Option<Vec<String>>, // None = unknown; plan rejection fills it
    pub mtp: Support,                   // engine does not report GGUF MTP → Unknown
}

pub fn parse_doctor_model_json(json: &str) -> Option<ModelFacts>
// Some only when parsed JSON has model.ok == true && model.exists == true;
// family/dflash2/mmproj: non-empty strings → Some, empty/missing → None.
// Malformed JSON / missing model / ok=false / exists=false → None.

pub fn parse_kv_supported_list(text: &str) -> Option<Vec<String>>
// From plan rejection "unsupported by model (supported: bf16, fp8, …)" → split on ',' trim, drop empties.

pub fn drafter_options(facts: Option<&ModelFacts>) -> Vec<String>
// Base: auto,none,dspark,dflash2,mtp,suffix,hybrid. Drop "mtp" iff facts.mtp == No.

pub fn kv_options(facts: Option<&ModelFacts>) -> Vec<String>
// Base: app::KV_QUANTS. When facts.kv_formats is Some → keep only base entries in the list (preserve base order).

pub fn configure_field_visible(facts: Option<&ModelFacts>, form: &Form, field: Field) -> bool
pub fn settings_field_visible(facts: Option<&ModelFacts>, field: SettingsField) -> bool
```

Tests (in-module, fixture = the real doctor JSON captured 2027-01-01, trimmed to relevant keys):
- parses real doctor report → architecture `qwen4`, dflash2 Some, mmproj None, kv_formats None, mtp Unknown.
- mmproj non-empty → Some; empty string → None; missing `model` key → None; `ok: false` → None; malformed JSON → None.
- `parse_kv_supported_list` on the real rejection line → `[bf16, fp8, int8, seal4, seal42, seal3, seal2]`; unrelated text → None.
- `kv_options`: unknown → all 12; known `["bf16","int8"]` → exactly those, base order.
- `drafter_options`: unknown → 7 incl. mtp; `mtp: No` → 6 without mtp.
- `configure_field_visible`: `drafter=none` hides DrafterPath/DraftTokens/MinConfidence; `vision=off` hides VisionPath; `kv=seal2` hides KvResident; everything else visible with `None` facts (unknown hides nothing).
- `settings_field_visible`: all visible with unknown facts (positive-negative hooks documented in comments).

Verify: `cargo test capabilities`.

### Task 2 — `src/launch.rs` probe command

```rust
pub fn probe_model_facts(exe: &str, model_path: &str) -> Option<ModelFacts>
// Command::new(exe).args(["doctor", model_path, "--json"]).output()
// → parse stdout via capabilities::parse_doctor_model_json; any error → None.
```

Tests: nonexistent exe → None (command fails); `parse` path already covered in Task 1. Keep argv construction in launch.rs per spec touchpoints.

Verify: `cargo test launch`.

### Task 3 — app.rs capability cache + async probe + message

- `Msg::Capabilities { generation: u64, exe: String, model_path: String, facts: Option<ModelFacts> }`.
- App fields: `cap_cache: std::collections::HashMap<(String, PathBuf), ModelFacts>`, `cap_generation: u64`.
- `fn caps_for(&self, model_path: &str) -> Option<&ModelFacts>` (key `(self.exe, path)`).
- `fn maybe_probe_caps(&mut self)`: only when a model is selected AND `exe_file_path(&self.exe)` is a file AND not already cached AND no probe in flight for this exe+path (`cap_pending: Option<(String, PathBuf)>` guard). Increment `cap_generation`, spawn thread running `probe_model_facts`, send `Msg::Capabilities`. Status → "probing capabilities…" unless `is_error_status(&self.status)`.
- Call `maybe_probe_caps()` at the end of `select_model` and `rescan` (when models non-empty).
- `rescan()` clears `cap_cache` (roots/exe may have changed); exe change path goes through rescan already.
- `drain_msgs`: `Msg::Capabilities` — drop if `exe != self.exe` (stale). If `Some(facts)` → insert cache, and if `model_path` == current form's path, status back to non-probe (keep existing status if error, else "capabilities probed"). If `None` (probe failed) → if current model and status not error, status "capability probe failed — options unfiltered"; never cache failures.
- Test-app construction: `test_app()` sets `cap_cache: HashMap::new()`, `cap_generation: 0`, `cap_pending: None`.

Tests:
- injected `Msg::Capabilities` for current exe+model caches facts (visible via `caps_for`).
- message with different exe is ignored (not cached).
- `rescan()` clears the cache (use the empty-root temp-dir pattern from `empty_rescan_clears_stale_form_and_transient_state`).
- probe failure (`facts: None`) sets honest status and caches nothing.
- `maybe_probe_caps` skips when exe is not a concrete file (test_app exe `"seppia"` → no probe spawned, `cap_pending` stays None).

Verify: `cargo test`.

### Task 4 — visibility-aware navigation (Configure + Settings)

- `pub fn visible_configure_fields(&self) -> Vec<Field>`: `configure_fields().iter().filter(|f| capabilities::configure_field_visible(self.caps_for(&self.form.model_path), &self.form, **f)).cloned().collect()`; never empty (ModelId always visible).
- `pub fn visible_settings_fields(&self) -> Vec<SettingsField>`: same pattern.
- Replace navigation sites: `activate_field`, j/k handlers (Configure/Settings), `settings_cycle`, `render_configure`, `render_settings` (ui.rs imports `field_disabled` → remove; `configure_field_value` loses the `(n/a)` branch).
- Delete `field_disabled` (superseded by hiding). Clamp `field_index`/`settings_index` when the visible list shrinks: after any `invalidate_plan`-triggering form change the lists recompute; use `% visible.len()` everywhere and `saturating` clamps in j/k.
- `dropdown_options`: Drafter → `capabilities::drafter_options(self.caps_for(...))`; KvQuant → `capabilities::kv_options(...)`; everything else unchanged (VramBudget special case stays).
- Msg::Plan handler: when `result.model_kv_supported` is Some → `parse_kv_supported_list` → merge into `cap_cache` entry for `(exe, form.model_path)` (create if absent). This is the real KV filtering signal.
- Update affected existing tests:
  - `disabled_path_field_refuses_edit_and_says_why` → rewrite: with `vision=off`, VisionPath is absent from `visible_configure_fields()`; Enter on another field does not open an edit for it; with `vision=dynamic` it is visible and editable.
  - `draft_tokens_none_option_stores_unset` → use the visible-list index (`app.visible_configure_fields().iter().position(...)`) instead of the static index (KvResident hidden by default `seal2` shifts indices).
  - `enter_opens_dropdown_and_selecting_commits` (`field_index = 1 // Ctx`) and `dropdown_esc_cancels_without_change` (`field_index = 4 // KvQuant`): Ctx stays index 1; KvQuant static index 4 is still visible position 4 (nothing hidden before it) — keep, but add an assertion that the position came from the visible list.
  - `kv_quant_options_match_engine_list` stays (static `field_options` unchanged).

Verify: `cargo test`.

### Task 5 — `Pane::Smart` + keys

- `src/keys.rs`: add `Pane::Smart` variant (after `Models`); `hints_for(Pane::Smart)` = Tab next pane · d preflight · l preflight+launch · ! launch now · s settings · p profiles · q quit/stop. Update the keys.rs test that iterates panes to include Smart.
- `src/app.rs`: `move_pane` order `[Models, Smart, Configure, Preview, Settings, Profiles]`, `rem_euclid(6)`. j/k/Enter/Space arms: `Pane::Smart => {}` (no-op). Enter on Models still live-selects.
- Test: Tab cycles through all 6 panes and returns to start; `hints_for(Pane::Smart)` non-empty.

Verify: `cargo test`.

### Task 6 — gated launch (`l` preflight→launch, `!` override)

- `pub struct PendingLaunch { pub generation: u64, pub form: Form }`; App field `pending_launch: Option<PendingLaunch>`.
- Extract `fn spawn_serve_now(&mut self)`: the current `do_launch` body verbatim (running-check already done by caller; invalidate_plan first; GPU refresh; argv log; spawn; monitor; status; rollback on failure).
- `pub fn do_launch(&mut self, force: bool)`:
  - running → "already running" (unchanged).
  - `force` (`!`) → `spawn_serve_now()`.
  - else (`l`): if `plan` Some(feasible) && `!dirty` → `spawn_serve_now()`; otherwise if `active_plan_generation.is_none()` → `do_dry_run()`; set `pending_launch = Some(PendingLaunch { generation: self.plan_generation, form: self.form.clone() })`; status "preflight running…" (after `do_dry_run`, overriding its status only when not an error status).
- `invalidate_plan()` → also `self.pending_launch = None`.
- `drain_msgs` Msg::Plan: in the stale `continue` branches, clear `pending_launch` too. After applying a fresh plan: if `pending_launch` Some → take it; if `pending.generation == generation && pending.form == form` (the request form) → feasible: `spawn_serve_now()`; infeasible: status `preflight: INFEASIBLE( shortfall … | model kv hint ) — not launching; ! overrides` (push_log the reason + preview command), pending cleared. Mismatch → push_log "pending launch cancelled — form changed during preflight".
- Update existing tests that used `do_launch(false)` to exercise immediate spawn/rollback → call `do_launch(true)`: `launch_invalidates_in_flight_dry_run`, `failed_launch_restores_form_after_gpu_refresh`, `failed_launch_preserves_clean_dirty_state`.
- New tests:
  - `gated_launch_does_not_launch_after_infeasible_preflight`: exe bogus, dirty, no plan → `do_launch(false)`; wait via `next_plan`-style loop; assert `running.is_none()`, `pending_launch.is_none()`, status contains "not launching".
  - `gated_launch_spawns_when_feasible_plan_covers_form`: inject feasible plan (matching exe/form, `active_plan_generation = Some(gen)`, `dirty = false`) → `do_launch(false)` → spawn attempted (bogus exe → status "launch failed"), `running` none.
  - `bang_launch_overrides_infeasible_gate`: dirty, no plan → `do_launch(true)` → status "launch failed" (spawn attempted without preflight).
  - `form_edit_cancels_pending_launch`: schedule gated launch, then change `form.kv_quant` → `pending_launch.is_none()`.
  - `stale_plan_clears_pending_launch`: pending for gen 7, inject plan gen 8 stale-mismatch → pending cleared, no spawn.
- Update the `Msg::Plan` comment ("Dry-run only reports; `l` / `!` launch immediately") to the new gated semantics.

Verify: `cargo test`.

### Task 7 — KV-cache merge test + Smart Start data

- Test: plan result with `model_kv_supported: Some("bf16, int8")` for current model+exe → `caps_for(...).kv_formats == Some(["bf16","int8"])` → `dropdown_options(Field::KvQuant)` returns exactly those two. (Merge code lands in Task 4; test here if order requires.)
- Smart summary data helper in app.rs: `pub fn smart_summary_lines(&self) -> Vec<String>` (model name, ctx, drafter, kv, vision, capabilities line with honest unknowns, plan/launch state). Pure formatting → easy unit tests; ui.rs just renders them.
- Tests: summary with no facts shows "unknown" for mtp/kv; with doctor facts shows family + dflash2 discovered; with kv_formats shows the list.

Verify: `cargo test`.

### Task 8 — ui.rs: Smart pane + narrow stack + preview wrap + help

- `render_smart(frame, area, app)`: bordered "Smart Start" pane rendering `smart_summary_lines` + blank + "d preflight · l preflight+launch · ! launch now"; no-model case: "no models — press r to rescan". `render_middle` routes `Pane::Smart`.
- `render()`:
  - middle < 12 → active pane only (unchanged).
  - width ≥ 80 → three columns (unchanged).
  - else (medium-narrow) → content-aware stack: if pane != Models, `Length(1)` summary `Paragraph` ("Models: ▶ {name} ({sel}/{n}) — Tab switch", no border); active pane `Min(1)`; if pane != Preview, `Length(3)` compact status = bordered "Status" block with one inner line (plan line or "plan: not run yet (d = dry-run)"). All rects from `frame.area()`; saturating math; no panics at the boundary sizes (test 40×18: middle = 12).
- `render_preview`: add `.wrap(Wrap { trim: false })`; compute log-keep rows with `line_count` summation like render_configure so wrapped commands/logs are fully visible instead of truncated.
- `render_help`: update the launch line to "l — preflight, then launch if feasible   ! — launch now (override)"; add "Smart Start: summary + d/l/! — Tab to Advanced for full fields".
- Tests:
  - `smart_pane_renders_summary`: 40×20, pane Smart → contains "Smart Start", model name, "unknown" (mtp/kv honest), hints line. Also renders at 20×8 without panic.
  - `narrow_medium_stack_prioritizes_active_pane`: 40×20 pane Configure → contains "Configure" title, the 1-row model summary, compact "Status"; does NOT contain "Preview + Status".
  - `narrow_medium_models_pane_shows_list`: 40×20 pane Models → model names listed, no summary line duplication.
  - `preview_wraps_long_command`: long model id → rendered preview contains the tail fragment (wrapped, not truncated).
  - Existing tiny/dropdown/wrap tests unchanged and passing.

Verify: `cargo test`.

### Task 9 — full verification + wrap-up

- `cargo test` (debug), `cargo check --all-targets`, `cargo build`, `cargo build --release`, `git diff --check`.
- Confirm: README.md untouched (`git diff --stat` shows the pre-existing modification only); no Loop files; profiles/advanced editing/flag detection intact (existing tests green).
- Record in `.superpowers/sdd/2027-01-01-guided-smart-start/progress.md` (create): tasks done, rulings, deferred items.

## Out of scope / blocked (documented, not silently skipped)

- **Engine capability-report producer** (schema + `doctor`/new subcommand emitting MTP, KV formats, backend support, MoE constraints): separate engine change requiring its own approval per spec. The TUI consumer (Task 1–4) is ready for it; until then those dimensions stay `Unknown` → nothing hidden, nothing falsely claimed.
- No commits/push/merge (owner reviews the uncommitted tree, as with the bug-fix pass).
- No dedicated horizontal-scroll edit widget: the existing inline `(editing)` wrap satisfies "editing buffer visible"; spec allows wrapping where horizontal scroll is not required.