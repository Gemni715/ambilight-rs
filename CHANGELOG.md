# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.2.2] — 2026-12-27

*Colour fix: the perceptual-enhancement HSV round-trip had sectors 4 and 5
swapped, rotating red<->blue for every hue in [240°,360°) — blue scenes lit
the lamps purple/magenta instead of blue.*

### Fixed

- **Blue rendered as purple/magenta** (`src/color/enhance.rs`): the
  `hsv_to_rgb` sector table had sector 4 ([240°,300°), blue->magenta) and
  sector 5 ([300°,360°), magenta->red) swapped, which rotated R<->B for every
  hue in [240°,360°).  Pure blue (0,0,255) came out magenta (255,0,255) — the
  "azul veio roxo" report.  The sector table is corrected (sector 4 =
  `(t,p,v)`, sector 5 = `(v,p,q)`); hue now round-trips exactly across the
  whole colour wheel.  2 new regression tests (HSV round-trip over 10 hues;
  blue stays blue through the full enhancer).

### Verified

- 120/120 tests pass (2 new).  Full colour pipeline audited end-to-end
  (capture RGB triples -> border sampling -> calibration -> enhancement ->
  temporal smoothing -> low-light -> layout proto -> USB): channel order
  `(R,G,B)` preserved at every stage; `hsl_saturate` is the identity at the
  default `syncSaturation=0`; compression scales all channels uniformly (hue
  preserved); the faithful path matches the JS reference.

## [0.2.1] — 2026-12-27

*Portal persistence completed: the app now reuses the `restore_token` so the
screen-selection dialog is shown only once.*

### Added

- **Portal `restore_token` save/reuse** (`src/capture/mod.rs`): the app reads
  the `restore_token` returned by `Start()` and re-passes it on the next
  `SelectSources()`, enabling the portal to restore the session silently.
  The token is stored in `$XDG_STATE_HOME/ambilight-rs/restore-token`
  (fallback `$HOME/.local/state/...`), mode 0600, refreshed on every `Start`
  (single-use token). 3 new tests (roundtrip, trim/empty, overwrite).

### Fixed

- **CI: Arch package build OOM-killed** — the release workflow's makepkg build
  was SIGKILL-ed (out of memory) during the final fat-LTO link because
  makepkg's `debug` option appended `-C debuginfo=2` to `RUSTFLAGS`.  The
  PKGBUILD now pins `options=('!debug')` and the workflow clears
  `DEBUG_RUSTFLAGS`, matching the portable build's memory profile.  (This is
  why the v0.2.0 release run failed; v0.2.1 publishes cleanly.)

### Verified

- **Silent restore on KDE 6.8.4 / portal 1.22.2 (empirical):** after the
  first confirmation with the "remember" box ticked, every service restart
  restores the session without a dialog — `portal: restore_token saved
  (persistence granted)` and first frame in ~0.3 s. 118/118 tests pass.

## [0.2.0] — 2026-12-27

*Mission "APRIMORAMENTO ABSOLUTO": deep improvement of every component of the
port (colour quality, responsiveness, transitions, efficiency, stability,
background operation), verified end-to-end on real hardware.*

### Added

- **Perceptual colour enhancement** (`[enhance]`, new `src/color/enhance.rs`):
  hue-preserving dark-tone lift (default 28), perceptual saturation boost
  (default 1.4) and luminance gamma (default 0.92), applied after the device
  colour calibration. All values clamped to safe ranges; disable with
  `enabled = false`.
- **Adaptive temporal smoothing** (`[temporal]`, new `src/color/temporal.rs`):
  exponential smoothing that is smooth on small changes (`base` = 0.35) and
  fast on large scene changes (`fast` = 0.9 above `threshold` = 64). Replaces
  the legacy ring average inside the same `syncMode == 1` gate; `mode = "ring"`
  restores the faithful legacy behaviour, `"off"` disables it.
- **Narrow-border sampling** (`[sampling]`, new `src/color/border.rs`): border
  grid cells sample narrow strips hugging the screen edges (the physical LED
  positions, `strip` = 2 downsampled px ≈ 20 px at full res) directly from the
  raw RGB frame — no full-frame `Vec<Color>` conversion (~500 KB/frame saved at
  1080p). `mode = "original"` restores the faithful four-way sampling. Applies
  to the HID/serial light path with `syncArea == 0` only.
- **systemd --user service** (`packaging/ambilight-rs.service`): autostart on
  `graphical-session.target`, `Restart=on-failure` (2 s backoff), graceful
  SIGTERM shutdown. Install hint in the post-install script. Package upgrades
  reload + restart the unit when enabled.
- **Single-instance lock**: non-blocking `flock` on
  `$XDG_RUNTIME_DIR/ambilight-rs.lock` (kernel-released, crash-safe); a second
  `run`/GUI instance exits with a clear message.
- **SIGTERM/SIGINT handling**: headless shuts down gracefully (lights off,
  devices disconnected — `Be()` analogue); the GUI closes on the next repaint.
- **Config path fallback**: `$HOME/.config/ambilight-rs/config.toml` is used
  when `XDG_CONFIG_HOME` is unset (systemd --user services).
- **Portal persistence**: `PersistMode::ExplicitlyRevoked` — the screen-
  selection dialog is confirmed once; later starts are approved automatically.
- 22 new unit tests (enhance/temporal/border/config stages) — 115 total.

### Changed

- **Latest-wins frame queue** (documented deviation): the frame channel is
  drained to the newest frame on each message instead of queuing every frame
  (`De()`'s `VecDeque`); the LED strip always shows (near-)current content.
  `breaking` drop semantics and the Liga/Desliga gate unchanged.
- `Store::default()` now delegates to `Store::from_config(&AppConfig::default())`
  — single source of truth for defaults.
- Package version 0.2.0 (Cargo.toml + PKGBUILD in sync); post-install hook
  refreshes and restarts the user service on upgrade.

### Verified (real hardware, KDE Wayland)

- Headless run with the new pipeline: 1400+ frames processed, `dropped=0`,
  light `000603` v1.9.4 (54 lamps) connected, zero errors.
- systemd service: autostart, crash recovery (`kill -9` → restart), graceful
  stop, single-instance contention message — all verified live.
- `cargo test`: 115/115; release build clean (no warnings).

## [0.1.0] — 2026-12-27

*Initial native Rust port of the DX Light (Robobloq quiklight) Ambilight/
Sincronizar feature for Arch Linux / CachyOS (Wayland).*

### Added

- Faithful port of all 25 original JS modules: portal/PipeWire screen capture
  (stride downsampling + throttling), USB HID / CDC serial / BLE / dongle
  transports and device classes, exact packet builders (`SC` setSyncScreen,
  64-byte reports, `0x00` prefix), the full per-frame colour pipeline
  (grid sampling, layout, low-light, ring average, black-edge removal),
  109-entry device catalog, semver-gated behaviour, activation-code HMAC.
- Native egui GUI (Liga/Desliga, pure Rust — wgpu/Wayland), headless `run`,
  `list-devices`, `list-monitors`, `print-config` subcommands.
- Arch package (PKGBUILD + install hooks): binary, udev rules, desktop entry,
  icon, docs; TOML config with electron-store-compatible defaults.

[0.2.0]: https://github.com/Gemni715/ambilight-rs/releases/tag/v0.2.0
[0.1.0]: https://github.com/Gemni715/ambilight-rs