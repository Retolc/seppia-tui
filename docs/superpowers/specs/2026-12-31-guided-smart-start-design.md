# Guided Smart Start — responsive, model-aware TUI

Status: superseded in part by owner direction (2027-01-01): the Smart Start pane
and gated-launch flow were rejected as out of scope. The model-aware filtering
they carried is implemented directly in the Configure pane instead, using engine
probes (doctor, KV elicitation via plan rejection, drafter verdicts via
`plan --drafter` validation) and the model's GGUF-declared context length. The
capability-report prerequisite below still stands for dimensions the engine does
not report; unknown remains never-hidden.

## Intent and why

Make starting a model easy without memorising flags or repeatedly trying launches. The TUI should take the user from model selection to a conservative, model-aware configuration, one preflight, and a launch while remaining usable in a small terminal.

The current interface has three separate problems:

- `src/app.rs` exposes a static list of 22 Configure fields and 13 global Settings fields. Only three field-combination rules exist in `field_disabled`; there is no per-model capability model.
- `src/ui.rs` divides a narrow terminal into fixed 33/33/34% pane heights, scrolls text only vertically, and draws an open dropdown over other rows. Long values and editing buffers can therefore be truncated or obscured.
- `src/launch.rs` detects engine-wide flags from `serve --help-all`, but `ModelEntry` contains only paths and sidecar presence. `PlanResult` can extract a supported KV list only from a rejection message; it is not a general capability report.

The Qwen4 Loop option is explicitly out of scope and must not be added or resumed.

## Goals

1. Provide a Guided Smart Start flow: pick a model, review conservative defaults, run one preflight, and launch with a simple key flow.
2. Hide model-dependent settings and option choices when the selected model is known not to support them, including MTP and fields that depend on MTP or another speculative backend.
3. Apply visibility rules consistently to every model-dependent Configure field and its dependent fields/options, rather than special-casing only the drafter row.
4. Include global Settings in the model-aware visibility pass where a setting is model-dependent. Setup-only and hardware-policy settings remain visible because the selected model cannot make them unsupported.
5. Remove truncation and overlap at narrow sizes, including long paths, preview commands, logs, dropdowns, and text editing.
6. Preserve saved profiles, explicit advanced editing, engine flag detection, and the existing Rust/ratatui/crossterm single-binary architecture.

## Non-goals and anti-goals

- No Qwen4 Loop TUI option or Loop work.
- The TUI will not rewrite or install files in the Seppia engine installation. The separately selected capability-report prerequisite is explicit and is not an implicit TUI change.
- No new configuration system beside `config.json`.
- No sampling controls, themes, i18n, multi-model presets, or unrelated engine features.
- No brute-force search through launches to discover what works.
- Do not silently treat missing capability information as proof that an option is unsupported.

## Constraints

- Rust + ratatui 0.29 + crossterm 0.29; synchronous event loop with slow work on background threads and `mpsc` messages. No subprocess or file I/O in the draw path.
- User-configurable engine path and model roots; no hardcoded machine-specific model paths.
- The engine remains the authority for argument validity and memory planning. The TUI must not invent engine flags or claim support it cannot verify.
- A stable machine-readable Seppia capability report is a required prerequisite for comprehensive per-model filtering. Its schema and producer must be approved before implementation; the TUI will consume that report rather than guessing.
- Existing user work, including the pre-existing `README.md` modification, must be preserved.

## Approaches considered

1. **Guided Smart Start (selected):** add a model-aware smart configuration flow and a responsive renderer, while retaining Advanced/Settings/Profiles access. This directly addresses the launch-flow and layout requirements with limited disruption.
2. **Layout repair only:** retain the current pane workflow, fix wrapping/overlap, and filter unsupported options. This helps rendering but does not provide the requested simple launch flow.
3. **Full guided replacement:** replace the pane interface with a completely new step-by-step interface. This could be simpler, but it is more disruptive and was not selected.

The selected approach is Guided Smart Start.

## Proposed user experience

### Main flow

1. The model list remains the entry point. Moving the selection updates the candidate form immediately.
2. Smart Start shows a small summary rather than the full field list: model, context, speculative backend, KV format, vision, and memory/launch status.
3. Selecting a model triggers a cached capability probe in the background. The summary shows detected capabilities and marks unavailable or unknown information honestly.
4. Conservative defaults are derived from detected capabilities and saved settings: use an available discovered backend, disable vision when no vision sidecar/model support exists, use engine `auto` where appropriate, and do not emit a backend or path that is not available.
5. `d` runs the preflight only. Smart Start `l` runs the same preflight once and launches only when the result is feasible; `!` remains the explicit immediate-launch override.
6. Advanced mode exposes the existing detailed Configure fields, but only fields applicable to the selected model. Global Settings use the same model-aware visibility rules where applicable, and Profiles remain available through their existing shortcuts.

### Suggested narrow/wide layout

Wide terminals can retain the model/configuration/preview columns. Narrow terminals should prioritise the active work area instead of assigning every pane one third of the height:

- a compact model selector or model summary;
- the active Smart Start/Advanced area with enough rows for its content;
- a compact status/preview area;
- fixed header and footer.

A small terminal may show one primary pane at a time with navigation, rather than squeezing all panes into unreadable strips.

### Rendering rules

- Use content-aware minimum heights and wrapping instead of fixed narrow-pane percentages.
- Wrap long labels, values, commands, paths, and logs; provide horizontal scrolling or a dedicated editing line where wrapping is not appropriate.
- Render dropdowns in a reserved popup/panel with a bounded rectangle, never over the field being edited or unrelated rows.
- Keep the editing buffer visible and scroll it horizontally when necessary; do not let a dropdown or another pane overwrite it.
- Recompute all rectangles from `frame.area()` on every draw and handle very small terminal sizes without underflow or panics.

## Capability and visibility model

### Required capability data

Introduce a per-model capability snapshot associated with the selected model and engine binary. It should distinguish at least:

- model architecture/runtime support;
- MTP presence/support;
- discovered or supported speculative backends (DFlash2, DSpark, suffix, hybrid, etc.);
- vision support and discovered vision sidecar;
- supported KV formats and KV-resident compatibility;
- model-specific constraints for dependent options such as draft tokens, confidence, checkpoint slots, and MoE host budget.

Each Configure field should declare its requirements and visibility rule. For example:

- `Drafter` and `DrafterPath`: hide unsupported backends; hide the path when no drafter is active or the backend cannot use it.
- `Vision` and `VisionPath`: hide vision choices when the model has no vision support; hide the path when vision is off or unavailable.
- `KvQuant`: show only formats supported by the selected model; hide `KvResident` when the selected KV format cannot use it.
- `DraftTokens` and `MinConfidence`: show only when a supported speculative backend is active.
- `MoeHostBudget` and other MoE/checkpoint-dependent fields: show only when the model has the relevant architecture/feature.
- Engine-wide unsupported flags remain filtered using the existing detected flag set, but that is separate from per-model support.

Unknown capability must not be displayed as “unsupported” or used to hide a valid choice. In that case, retain the field in Advanced with an explicit unknown/needs-preflight state, or omit only the specific choice when the engine positively rejects it.

### Capability source (selected)

The review selected a stable machine-readable Seppia capability report as the authority. The current `doctor`/`plan` output is not sufficient for comprehensive hiding: the JSON model report omits MTP for GGUF models, and `plan --json` does not provide a complete list of model-supported KV formats or all backend capabilities.

This report is a separate engine prerequisite, not an implicit TUI source change. Before implementation, its schema must define the per-model architecture, MTP, speculative backends, vision, supported KV formats, and dependent-option constraints. The TUI will cache and consume that report; it will not infer support from filenames or silently hide choices when data is unknown.

### Global Settings visibility

The broader filtering scope includes global Settings where they have a model dependency:

- `moe-host-budget`: hide when the selected model has no MoE support.
- `kv-host-budget`: hide when the selected model/engine does not support host KV budgeting.
- `profile` and `prefill-chunk`: remain visible when the engine supports them; they are not hidden merely because MTP or vision is unavailable.
- `budget-mode`, `budget-percent`, `budget-mib`, `reserve-mib`, and `guard-free-mib`: remain visible as hardware/global policy.
- `seppia-exe`, `host`, `port`, and `model-roots`: remain visible as setup-only settings.

This is the design call for the “include global Settings too” answer: filter model-dependent global settings, but do not falsely hide setup or hardware settings.

## Preflight and defaults

- Cache probes by engine executable + model path; invalidate on model/engine/root changes and rescan.
- Run probes and preflights asynchronously; show progress in the status area.
- Build one conservative candidate form from capabilities and saved settings. Do not launch repeatedly to discover a working configuration.
- Use the engine plan result to distinguish an unsupported option from insufficient memory/hardware. A memory infeasibility is not a capability negative.
- Show the exact preview command and a useful reason when preflight fails; do not silently launch an invalid form.
- Preserve explicit `!` immediate-launch override behavior for users who intentionally want to bypass the preflight gate.

## Architecture touchpoints

Likely files, subject to the implementation plan:

- Separate prerequisite: define and approve the stable Seppia capability-report schema and producer before TUI implementation.
- `src/discovery.rs`: retain discovery and associate capability snapshots with model entries.
- `src/app.rs`: smart-start state, capability-aware visible field lists, default selection, and asynchronous probe messages.
- `src/launch.rs`: capability/probe command construction and robust parsers; retain argv generation and process management.
- `src/ui.rs`: responsive layout, wrapping/scrolling, non-overlapping dropdowns, and editing display.
- `src/keys.rs`: Smart Start/Advanced key hints.
- `src/config.rs`: preserve existing settings/profile format and user changes.
- New focused module(s) for capability snapshots and layout helpers if that keeps the design testable.

## Acceptance criteria

1. At narrow widths and heights, no pane or dropdown overlaps another row; long values wrap or scroll rather than disappearing.
2. A model with MTP shows MTP and its dependent options; a model without MTP does not offer MTP or MTP-only dependent options.
3. Vision, KV quantisation, drafter, and other model-dependent fields follow the same capability rules; unknown information is never presented as a definite negative.
4. Model-dependent global Settings follow the same visibility rules, while setup-only and hardware-policy Settings remain available.
5. Smart Start can produce a conservative candidate, run one preflight, and launch through the approved key flow without repeated launch attempts. `l` does not launch after an infeasible preflight; `!` can explicitly override the gate.
6. Existing saved profiles and explicit advanced editing continue to work.
7. Unit and contract tests cover the capability-report schema, capability filtering, dependent-field visibility, parser compatibility, and small-terminal rendering with long values/dropdowns/editing.
8. No Loop files or behavior are introduced, and the pre-existing README modification is untouched.

## Decisions left to the builder

- Exact module boundaries and key names within the selected Guided Smart Start approach.
- Concrete wrapping/scrolling helpers and small-terminal breakpoints.
- Test fixtures and background-message handling.
- Conservative defaults where the engine provides `auto` behavior.
- The separate capability-report schema and its producer design, which require their own approval.

## Review decisions incorporated

1. **Capability authority:** use a stable machine-readable Seppia capability report as the authoritative source. This is a separate prerequisite; existing `doctor`/`plan` output will not be treated as comprehensive proof.
2. **Smart Start launch gate:** `l` runs one preflight and launches only when feasible; `!` explicitly launches immediately as an override.
3. **Filtering scope:** include global Settings in the model-aware pass where they are model-dependent. Setup-only and hardware-policy Settings remain visible; this is the documented interpretation of the broader scope choice.

## Calls made for approval

- Keep setup-only Settings (`seppia-exe`, `host`, `port`, `model-roots`) and hardware-policy Settings visible.
- Filter model-dependent global Settings such as `moe-host-budget` and unsupported host-KV budgeting.
- Treat the engine capability report as a prerequisite with its own design/approval, not as part of an unapproved TUI implementation.
