# seppia-tui

A single-binary Rust TUI for the `seppia` engine binary — a mid-manager
between you and it.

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
   `model_roots` in `config.json`. When none are set, the app scans, in
   order: the engine's own `models/` folder next to the resolved `seppia`
   binary, `~/.lmstudio/models`, `~/models`, and any `~/Documents/<app>/Models`
   folder that exists. The app scans those roots (depth ≤ 4) for `*.gguf`,
   pairing `dflash-*.gguf` drafters and `mmproj-*.gguf` vision files. The
   same model found in several roots (hardlinks or copies) is listed once,
   preferring the copy with drafter/vision companions. Sharded checkpoints
   list as one entry (first shard); the engine follows the shard chain.
   Press `r` to rescan after changing roots.
3. Budgets, host, and port are editable in Settings (`s`) and saved to
   `config.json` in the working directory.

### KV quant formats

The `kv-quant` dropdown lists exactly what the engine accepts:
`bf16 fp8 int8 k8v4 int4 fp4 tq4 tq3 seal4 seal42 seal3 seal2`.
`nvfp4` is **not** a KV format in the engine — it is a weight/vision
quant (`--quant vision=...`, dense weight tables). The engine also gates KV
formats **per model**: e.g. Glimmer accepts `bf16 fp8 int8 seal4 seal42
seal3 seal2` only. When a dry-run rejects your choice, the status line shows
`model supports kv: …` with exactly what that checkpoint accepts.
KV parked on NVMe (`--kv-disk auto`) lands in `$SEPPIA_KV_DISK_DIR` or
`~/.cache/seppia/kv`.

### Measured reality on 16 GB cards (RTX 5080)

Two built-in Glimmer profiles ship, both machine-independent:

- **`Glimmer-128K`** — verified `ready=true` on a free 16 GB card: 128K ctx,
  seal4 KV, vision off, `embed-host on`, `kv-disk auto`, `--vram-reserve off`,
  **no drafter**.
- **`Glimmer-128K-dflash`** — same plus dflash2. Measured on a free 16 GB
  card: `open_engine` refuses at every context tested (8K, 16K, 32K, 64K,
  128K) with every KV/spill/batch lever and every drafter argument variant
  (dflash2 with int4/bf16 drafter quant, explicit or auto drafter-path,
  dspark — which rejects this model outright as "incompatible native
  weights"); the drafter's reservation does not fit next to the weights in
  this engine build. Use it on cards with headroom.

Other runtimes (e.g. Strata) reserve VRAM differently and can load the same
weights with a drafter on 16 GB; that is a runtime property, not a config one.

### VRAM math and other GPU apps

Dense weights must reside in VRAM in this engine build — no flag or env var
streams them to host RAM (only MoE experts, KV, and the embedding table can
leave VRAM). So the VRAM requirement is the model's *static* placement, and
`--kv-disk auto` keeps the KV pool off VRAM entirely, which lets context grow
without growing VRAM. Running next to another app that holds the card (e.g.
Strata with a model loaded) leaves too little free for static weights; unload
it first. A spill-heavy combo that fits a free 16 GB card at any context:
`embed-host on`, `kv-disk auto`, `kv-resident off`, drafter on, vision off.

## Keys

| Key | Action |
|---|---|
| `Tab` / `Shift+Tab` | next / previous pane |
| `j` / `k` or arrows | move selection |
| `Enter` / `Space` | open the option dropdown under a Configure field (↑/↓ move, Enter pick, Esc cancel), or type text for free-text fields |
| `d` | dry-run: `seppia plan … --gpu-plan` |
| `l` / `!` | launch immediately — **no safeguards, no dry-run gate** |
| `q` / `Ctrl+C` | stop child cleanly, then quit |
| `x` / `Delete` | delete selected profile (Profiles pane) |
| `Esc` | cancel an open dropdown or text edit |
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
