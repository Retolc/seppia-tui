# Seppia TUI — Implementation Plan

This document records the design decisions behind the MVP. It is
machine-independent: every path, model name, and hardware value below is
either a placeholder or an illustrative example. Users configure their own
Seppia binary location and model folders.

## 1. What this is

A single-binary Rust TUI — a mid-manager between the user and `seppia`
(the Seppia engine binary). It turns "remember 30 flags and launch a server
by hand" into:

```
pick model → pick context / drafter / KV quant → preview exact command
→ dry-run (seppia plan --gpu-plan) → launch → watch live log + health
```

It **never re-implements the engine**. It only discovers model files, builds
a `seppia serve` argv, spawns the engine as a child process, streams its
output, and polls its HTTP endpoints. It never writes into a Seppia install.

## 2. Locked decisions

1. **Language: Rust + ratatui + crossterm.** Single `seppia-tui` binary.
   No Python, no `.bat` launchers, no preset files, no wrapper.
2. **User-configurable locations.** No default path is baked in. The user
   sets the engine binary (Settings `seppia-exe`, the `SEPPIA_EXE` env var,
   or `PATH`) and the model folders to scan (Settings `model-roots` or
   `config.json`). Defaults start empty.
3. **VRAM budget is configurable.** Default mode is a percentage of the
   detected total VRAM (probe `nvidia-smi`; e.g. 95% of 16,384 MiB →
   15,565 MiB). Absolute and `auto` modes are also available.
4. **Basic sampling only.** Drafter, KV-cache quant format, context,
   vision, embed-host, kv-grow, kv-disk, budgets. No temperature / top-p /
   penalties in the MVP.
5. **Open source from day one:** `README.md`, `LICENSE` (MIT), `.gitignore`.
6. **Layout:** left sidebar list, main pane, fixed footer key-hint bar,
   header status line, responsive stacking on narrow terminals. Recompute
   layout from `frame.area()` every frame; use `KeyEventKind::Press` only.

## 3. Engine behaviour relied upon

- Subcommands include `serve`, `plan`, `doctor`, `bench`, `validate`,
  `ppl`, `warmup`, `suffix-build`.
- `serve --help-all` lists flags such as `--ctx`, `--drafter`,
  `--drafter-path`, `--vision` / `--no-vision`, `--vision-path`,
  `--embed-host`, `--kv-grow`, `--kv-resident`, `--kv-host-budget`,
  `--vram-budget`, `--gpu-plan`, `--kv-disk`, `--device`, `--profile`,
  `--prefill-chunk`, `--moe-host-budget`, `--spill-mode`,
  `--vram-reserve`, `--draft-tokens`, `--min-confidence`, `--max-batch`,
  `--checkpoint-slots`, `--host` (default `127.0.0.1`), `--port`
  (default `8003`), `--model-id`, `--stats-history`, and
  `--quant` components (`dense`, `drafter`, `kv`, `vision`).
- **`plan --gpu-plan` (dry-run):** prints
  `GPU Memory Plan: FEASIBLE|INFEASIBLE (...)`, a `shortfall=… MiB` line,
  and exits **2** on INFEASIBLE (0 on FEASIBLE). It is live-free-VRAM
  based. Quirk: echoed `ctx=` / `embed_host=` lines are unreliable — parse
  only the FEASIBLE/INFEASIBLE verdict + `shortfall`, never the echoes.
- HTTP endpoints (loopback, no auth by default): `GET /health`,
  `GET /ready`, `GET /v1/models`, `GET /v1/stats` (includes `model`,
  `kv.format`, `drafter.kind`, `waiting`, `running`).

## 4. Goals / non-goals

**Goals:** one command to go from idle GPU to a running server; zero flag
memorisation; manual dry-run before a launch; saved profiles; works for
any engine version ≥ the flags it parses, degrading gracefully.

**Non-goals (MVP):** multi-model presets, sampling temperature/top-p,
chat UI, `warmup`/`suffix-build`/`bench`/`validate` shortcuts, themes/i18n.

**Anti-goals:** writing files into the engine folder; hardcoding model
names, paths, or default flag values for specific models (defaults come
from detection + editable settings); a second config system beside
`config.json`.

## 5. Architecture

Sync ratatui + crossterm main loop. All slow work runs on background
threads and reports via `std::sync::mpsc` channels; the UI loop drains
messages each tick and redraws. Never do file IO, network, or subprocess
work in the draw path.

```
main.rs       — terminal setup/restore, event loop
app.rs        — App state: selected model, form fields, running child, log ring
ui.rs         — render(): header / panes / footer (layout from frame.area())
discovery.rs  — scan roots → Vec<ModelEntry> (main GGUF, shards, mmproj, dflash)
config.rs     — config.json load/save (serde_json), Settings model
gpu.rs        — nvidia-smi parse (total/free/used), budget math
launch.rs     — build argv from form, run `plan --gpu-plan`, spawn `serve`,
                stdout/stderr reader threads, kill/wait
http.rs       — std TcpStream GETs for /health, /v1/models, /v1/stats
keys.rs       — keybinding table (single source of truth for footer hints)
```

Dependencies: `ratatui`, `crossterm`, `serde`, `serde_json`. No async
runtime, no HTTP crate (hand-rolled HTTP/1.0 GET over `TcpStream`),
`std::process::Command` with piped stdout/stderr + reader threads.

## 6. Layout

```
┌ Header: seppia-tui  ·  <GPU> <total> MiB · free <free> MiB · ● idle / ▶ running ┐
├──────────────────────┬───────────────────────────┬───────────────────────────┤
│ Models (left)        │ Configure (middle)       │ Preview + Status (right) │
│ • <model> …          │ context: 262144 ▸       │ seppia serve …           │
│   drafter ✓ vision ✓ │ drafter: dflash2 ▸      │ ── plan: FEASIBLE ──     │
│                      │ KV quant: seal2 ▸       │ log (scrolling)          │
├──────────────────────┴───────────────────────────┴───────────────────────────┤
│ Tab focus · j/k move · Enter edit · d dry-run · l launch · q quit/stop      │
└─────────────────────────────────────────────────────────────────────────────┘
```

Wide (≥ 80 cols): panes side by side. Narrow: stacked. Footer hints show
the *current* pane's keys.

## 7. Keybindings

| Key | Action |
|---|---|
| `Tab` / `Shift+Tab` | next / previous pane |
| `j` / `k` or arrows | move selection |
| `Enter` / `Space` | edit selected field (cycle options, or text input) |
| `d` | dry-run: `seppia plan … --gpu-plan` (shows verdict + raw output) |
| `l` / `!` | launch immediately — no safeguards, no dry-run gate |
| `q` / `Ctrl+C` | stop child cleanly, then quit |
| `s` | settings screen (budgets, host/port, exe override, model roots) |
| `p` | profiles: save current form / load a saved profile |
| `r` | rescan model roots |
| `?` | help overlay |

## 8. Discovery algorithm (no hardcodes)

Scan each configured root recursively (depth ≤ 4) for `*.gguf`, ignoring
`*.done` markers. A **model entry** = a main GGUF (name not starting
`mmproj-`, `dflash-`, or containing `-DFlash2`) plus its siblings:

- Shards: `*-00001-of-00002.gguf` → use the first shard as the model path.
- Drafter: sibling `dflash-*.gguf`, or a `DFlash2/` / `<name>-DFlash2` dir.
- Vision: sibling `mmproj-*.gguf`.
- Derive display name from the filename (strip quant suffixes for
  display; `--model-id` defaults to the filename stem, editable).
- **Templates by detection, not by name:** has drafter → default
  `--drafter dflash2` + KV quant `seal2`; has mmproj → default
  `--vision dynamic` + `--vision-path`; neither → `--drafter none`,
  `--no-vision`, KV quant `int8`. Every field stays editable.

## 9. Settings (`config.json` in the working directory)

```json
{
  "seppia_exe": null,                       // null = SEPPIA_EXE env, then PATH
  "host": "127.0.0.1", "port": 8003,
  "gpu_name": "auto", "total_mib": null,    // null = probe nvidia-smi
  "budget_mode": "percent",                 // percent | absolute | auto
  "budget_percent": 95,
  "budget_mib": 0,                         // absolute mode; user-configured
  "reserve_mib": 0,
  "guard_free_mib": 0,                    // stored only; not enforced
  "kv_host_budget": "auto", "moe_host_budget": "auto",
  "profile": "auto", "prefill_chunk": null,
  "model_roots": [],                       // user-configured base folders
  "profiles": [ /* saved named launches: model path + every form field */ ]
}
```

Budget math: percent mode computes `round(total_mib * budget_percent / 100)`
(16,384 → 15,565 MiB; emitted as `--vram-budget 15565MiB`). Absolute mode
uses `budget_mib`. `auto` emits `--vram-budget auto`. There are **no
launch safeguards**: `guard_free_mib` is stored for reference only and
`l`/`!` launch immediately.

## 10. Launch flow

1. Build argv from form (single source: `launch::serve_argv`).
2. Preview pane shows the exact command.
3. `d` runs `seppia plan <engine flags> --gpu-plan`, parses
   FEASIBLE/INFEASIBLE + `shortfall=` + exit code, and shows the verdict.
   It never blocks a later launch.
4. `l` / `!` spawns `seppia serve …` immediately with piped stdout/stderr,
   two reader threads → `mpsc` → log ring (cap ~2,000 lines). Record child
   PID + start time.
5. Monitor thread polls every 2 s: `/health` and `/v1/stats` (TcpStream
   GET, 2 s timeout). Shows `ready`, model id, `kv.format`,
   `drafter.kind`, waiting/running.
6. `q` while running: `child.kill()`, `wait()`, then exit. Terminal is
   restored on any path.

## 11. Version tolerance

- On startup, run `seppia serve --help-all` once, cache the parsed flag
  set. Only show flags the installed version supports. If parsing fails,
  fall back to the embedded known-good flag list.
- `extra_args` free-text field: appended verbatim to argv, so new flags
  work without a TUI update.
- If a future engine drops/renames a flag, the dry-run fails loudly
  (exit ≠ 0, raw output shown) instead of silently launching wrong.

## 12. Build / test / acceptance

- `cargo build --release` → `target/release/seppia-tui`. No installer.
- Unit tests (no GPU needed): argv building from each template shape;
  budget math; plan-output parser; discovery on a temp fixture tree
  (shards, mmproj, dflash, `.done` ignored); config round-trip.
- Live acceptance (user runs, with free VRAM): launch a model from the
  TUI, confirm `seppia serve` reaches `ready` and `/v1/models` shows the
  chosen `--model-id`; confirm `q` stops the child cleanly.
