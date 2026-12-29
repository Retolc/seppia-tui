# seppia-tui

A single-binary Rust TUI for [Seppia](https://github.com/Retolc/seppia) — a
mid-manager between you and the `seppia` engine binary.

Instead of remembering 30 flags and launching a server by hand:

```
pick model → pick context / drafter / KV quant → preview exact command
→ dry-run (seppia plan --gpu-plan) → launch → watch live log + health
```

It never re-implements the engine. It only discovers model files, builds a
`seppia serve` argv, spawns the engine as a child process, streams its
output, and polls its HTTP endpoints. It never writes into a Seppia install.

## Build & run

```sh
cargo build --release
./target/release/seppia-tui
```

On Windows the binary is `target\release\seppia-tui.exe`. No installer.

## Configuration (nothing is hardcoded)

The app ships with **no default paths**. Point it at your own setup:

1. **Engine binary** — first match wins:
   - Settings (`s` → `seppia-exe`), or `seppia_exe` in `config.json`
   - the `SEPPIA_EXE` environment variable
   - `seppia` / `seppia.exe` on `PATH`
2. **Model folders** — Settings (`s` → `model-roots`, comma-separated) or
   `model_roots` in `config.json`. When none are set, the app defaults to
   the engine's own `models/` folder next to the resolved `seppia`
   binary (e.g. `<seppia>/models/` when the binary is in `<seppia>/bin/`).
   The app scans those roots (depth ≤ 4) for `*.gguf`, pairing
   `dflash-*.gguf` drafters and `mmproj-*.gguf` vision files. Press `r`
   to rescan after changing roots.
3. Budgets, host, and port are editable in Settings (`s`) and saved to
   `config.json` in the working directory.

## Keys

| Key | Action |
|---|---|
| `Tab` / `Shift+Tab` | next / previous pane |
| `j` / `k` or arrows | move selection |
| `Enter` / `Space` | edit selected field (cycle options, or type text) |
| `d` | dry-run: `seppia plan … --gpu-plan` |
| `l` / `!` | launch immediately — **no safeguards, no dry-run gate** |
| `q` / `Ctrl+C` | stop child cleanly, then quit |
| `s` | settings · `p` profiles · `r` rescan · `?` help |

`d` is a manual dry-run only: it shows the FEASIBLE/INFEASIBLE verdict
and `shortfall`, but never blocks a later launch.

## Stack

- Rust + ratatui + crossterm, single binary
- No Python, no `.bat` launchers, no preset files, no wrapper
- Sync main loop; slow work on background threads via `std::sync::mpsc`
- Hand-rolled loopback HTTP GETs (`TcpStream`) for `/health` and `/v1/stats`
- `std::process::Command` for `seppia plan --gpu-plan` and `seppia serve`

## License

MIT — see [LICENSE](LICENSE).
