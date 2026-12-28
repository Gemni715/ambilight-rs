# ambilight-rs

A native **Rust** port of the **Ambilight / Sincronizar** feature of the
**DX Light** app (Robobloq *quiklight*), targeting **Arch Linux / CachyOS** on
**Wayland** — no Electron, no X11/XWayland.

The original is a Windows Electron app that captures the screen (via a native
addon) and pushes per-region colors to Robobloq light bars over USB HID /
serial / a BLE dongle. This port reproduces that pipeline natively:

* **Screen capture** — XDG Desktop Portal `ScreenCast` + PipeWire (all monitors,
  cursor hidden), downsampled and throttled exactly like the original worker.
* **Device protocols** — faithful re-implementation of the original packet
  builders, transports and device classes (USB HID light, CDC serial light,
  BLE, and the BLE dongle with its children poller).
* **Sync engine** — exact port of the original per-frame color pipeline
  (grid sampling, layout, low-light, ring-average, black-edge removal,
  chunked writes, semver-gated `setSyncScreen`).

Since **v0.2.0** the port adds the *APRIMORAMENTO ABSOLUTO* pipeline stages
(see [New pipeline](#new-pipeline--aprimoreamento-absoluto-v020)): perceptual
colour enhancement, adaptive temporal smoothing, narrow-border sampling, a
latest-wins frame queue, a systemd --user service with crash recovery, and a
single-instance lock.

Only the Ambilight/Sync feature was ported — not the whole app.

---

## Requirements

| Purpose | Package (Arch/CachyOS) | Needed for |
|---|---|---|
| Rust toolchain | `rustup` (or `rust` + `cargo`) | building |
| C linker / pkg-config | `base-devel` (`gcc`, `pkgconf`) | building |
| PipeWire runtime | `pipewire` (+ `libpipewire`) | building **and** runtime |
| PipeWire session | `wireplumber` **or** `pipewire-pulse` | runtime |
| Screen-cast portal | `xdg-desktop-portal` + your DE backend (`xdg-desktop-portal-kde` for KDE, `-gtk` for GNOME, `-wlr` for wlroots) | runtime |
| D-Bus | `dbus` | runtime |
| Serial (libudev) | `systemd-libs` (base) | building + serial devices |

> `pipewire` ships both `libpipewire-0.3.so.0` and the unversioned
> `libpipewire-0.3.so` linker symlink, so **no separate `-dev` package is
> required**. `systemd-libs` ships `libudev.pc`/`libudev.so`.

### Install dependencies

On a default Arch/CachyOS desktop most of these are already present. To be
safe:

```bash
sudo pacman -S --needed rustup base-devel pipewire wireplumber \
    xdg-desktop-portal xdg-desktop-portal-kde dbus
```

(Replace `xdg-desktop-portal-kde` with `xdg-desktop-portal-gnome`,
`xdg-desktop-portal-wlroots`, etc. to match your desktop environment.)

Then make sure the PipeWire user services are running (they normally start with
the desktop session):

```bash
systemctl --user status pipewire wireplumber   # or pipewire-pulse
```

And install Rust if you don't have it:

```bash
rustup install stable
```

---

## Build

```bash
cd ambilight-rs
cargo build --release
```

The binary is `target/release/ambilight-rs` (~24 MB with the GUI stack, LTO +
stripped).

Run the test suite (115 unit tests, all protocol/sampling/semver behaviour
verified against the original JavaScript, plus the new colour/temporal/
sampling stages):

```bash
cargo test
```

---

## Arch package (pacman)

A `PKGBUILD` is included that builds everything into a native Arch package
(binary, udev rules, desktop entry, icon and docs):

```bash
cd ambilight-rs
makepkg -sf          # produces ambilight-rs-0.2.11-1-x86_64.pkg.tar.zst
sudo pacman -U ambilight-rs-0.2.11-1-x86_64.pkg.tar.zst
```

`makepkg` reuses an up-to-date `./target`, so rebuilds after a source change
are incremental (seconds); a cold build takes a few minutes (LTO).
`makedepends` is `cargo` — the `rustup` package provides it on CachyOS; on
stock Arch, `makepkg -s` pulls `cargo` from the repos.

What the package installs:

| Path | Contents |
|---|---|
| `/usr/bin/ambilight-rs` | the binary (GUI default, `gui --auto-on` auto-start, `run` headless) |
| `/usr/lib/udev/rules.d/99-robobloq.rules` | device access rules (post-install script reloads + triggers udev) |
| `/usr/share/applications/ambilight-rs.desktop` + icon | "Ambilight (DX Light)" entry in the application menu |
| `/usr/share/doc/ambilight-rs/` | README + `config.example.toml` |
| `/usr/share/licenses/ambilight-rs/LICENSE` | MIT license |

Runtime dependencies are declared (`pipewire`, `wayland`,
`vulkan-icd-loader`, `xdg-desktop-portal`); desktop-specific portal frontends
and GPU Vulkan ICD drivers are optional dependencies. After installing, launch
it from the **application menu** as *“Ambilight (DX Light)”* (press the Meta/
Windows key and type “Ambilight”), or from a terminal with `ambilight-rs`.

> If the menu entry does not show up right after installing, refresh the desktop
> database and the KDE menu cache, or simply log out / back in:
> `update-desktop-database -q /usr/share/applications && kbuildsycoca6`
> (the package's post-install script already attempts both).

> **CachyOS note:** `makepkg` exports `CFLAGS` containing `-flto=auto`. The
> Rust `cc` crate (used by `libspa-sys`/`pipewire-sys` to compile their C
> wrappers) appends it to every C compilation, producing GCC *GIMPLE* objects
> that `rust-lld` cannot link — the final link fails with
> `undefined symbol: spa_format_parse_libspa_rs`. The PKGBUILD therefore
> unsets `CFLAGS`/`CXXFLAGS`/`LDFLAGS` for the cargo invocations; `RUSTFLAGS`
> (`-C opt-level=3 -C target-cpu=native`) is kept.

---

## Device permissions (udev)

The Robobloq USB devices appear as `/dev/hidrawN` (HID) and/or `/dev/ttyACMN`
(serial). On this machine they are `root:input` mode `660` and the regular user
is **not** in the `input` group, so `open()` fails with `EACCES` and the light
registers as `id=040404` (`unknown_device`) — the sync engine then skips it and
the light never responds to Liga/Desliga.

Install the udev rule and grant group access (the reliable fix — `TAG+="uaccess"`
alone is often not applied, e.g. when logind ACLs are disabled system-wide):

```bash
sudo cp udev/99-robobloq.rules /etc/udev/rules.d/99-robobloq.rules
sudo udevadm control --reload-rules
sudo udevadm trigger
sudo usermod -aG input,uucp $USER    # then log out / back in
```

> If you installed the **pacman package** (previous section), the udev rule is
> already in `/usr/lib/udev/rules.d/` and the post-install script reloaded and
> triggered udev for you — you only need the `usermod -aG input,uucp $USER`
> step (and a re-login) if `uaccess` is not enough for your setup.

Existing shell sessions do **not** pick up the new group until you log out /
back in (or run the app via `sudo -iu $USER`, which starts a fresh login shell
with the updated groups). This is the most common gotcha: if you run
`usermod -aG input` and then immediately launch the app from the *same* session,
the session still has the old group set and `open()` keeps failing with `EACCES`
→ `id=040404`. **Log out and back in** (or open a new login session) so the
session picks up the `input` group.

> **Do not run the app with plain `sudo`.** Under `sudo` the device opens fine
> (root), but the screen-capture side breaks: `XDG_RUNTIME_DIR` / the D-Bus
> session bus resolve to root's (`/run/user/0`), which has no PipeWire/portal
> bus, so capture fails with `failed to connect to unix:path=/run/user/0/bus`.
> Run it as your normal user (after the re-login). If you ever need a root shell
> for testing, use `sudo -iu $USER` with `XDG_RUNTIME_DIR=/run/user/1000` and
> `DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus` exported.

> **Note on `uaccess`:** on some systems (verified on this CachyOS install) the
> `TAG+="uaccess"` ACL is applied to `/dev/snd/*` but **not** to `/dev/hidrawN`,
> even though the udev database carries the `uaccess` tag. A manual
> `setfacl -m u:$USER:rw /dev/hidraw0` works, but it is lost on replug/reboot.
> The `input`-group route above is therefore the reliable fix.

You can verify access without root:

```bash
python3 -c "import os; os.open('/dev/hidraw0', os.O_RDWR); print('OK')"
```

Symptoms and hints built into the app:

* The GUI shows `⚠ 040404: dispositivo não lido — permissoes?` under the device
  when the id is the fallback value.
* The log warns `device unreadable (id 040404) — hidraw blocked (permission);
  sync will skip it. Fix: sudo usermod -aG input $USER, then log out / back in
  (or run newgrp input for the current shell)` at registration.

Covered VID:PID pairs:

| Device | VID:PID | Subsystem |
|---|---|---|
| LIGHT (USB HID) | `1a86:fe07` | hidraw |
| CDC (serial light) | `1a86:fe0c` | tty |
| KEYBOARD | `145f:0339` | hidraw |
| MOUSE | `145f:0377` | hidraw |
| BLE | `ffaa:5555` | hidraw |
| DONGLE | `ffaa:5656` | hidraw |

---

## Run

### GUI (default)

With no subcommand (or `gui`), the app opens a native **egui** window
(pure Rust — wgpu/Wayland, no Electron/web stack):

```bash
./target/release/ambilight-rs          # opens the GUI
./target/release/ambilight-rs gui      # same
```

The window has a single **Liga / Desliga** button (Enter or Space also toggle):

* **Liga** — starts the screen-capture session (the portal may show its
  screen-selection dialog the first time), turns the sync engine on, and sends
  `setSyncScreenStatus(true)` to BLE/dongle devices.
* **Desliga** — turns the sync engine off (frames are dropped) and sends
  `setSyncScreenStatus(false)` / `turnOffLight()` to the devices.

The capture session stays alive across toggles (the portal is not re-prompted);
only the sync gate flips. The status panels show the capture state, the
monitors, the connected devices and a frame counter.

### Portal handshake is resilient (v0.2.6)

The `capture::start()` handshake retries up to **3 times** when the portal
request fails (`Portal request didn't succeed with no information`): the
restore-token file is cleared between tries, so each attempt shows the
dialog fresh.  A stale token (the PipeWire node of the previous session
was destroyed) therefore self-heals instead of failing the start.

The token file is **kept on shutdown** (v0.2.10): the portal's permission
store (`~/.local/share/flatpak/db/screencast`, managed by
`xdg-permission-store`) persists the token across restarts and reboots, and
the KDE backend validates saved outputs by screen *position* (stable across
reboots) — so every subsequent start restores the session silently, with no
consent dialog.  Clearing on shutdown (the old behaviour) forced the dialog
back on every start.

### Black pixels turn the light off (v0.2.5)

When a sampled pixel is **pure black (0,0,0)**, the corresponding lamp
turns off **immediately** — it is not blended with the previous frame
(temporal smoothing) and not lifted by the dark-tone floor.  The
`dark_lift`, gamma and saturation steps already preserve pure black
(`max > 0` / `val > 0` guards); the smoothing now does too:
`AdaptiveSmoother::smooth` and `ring_average` short-circuit on
`(0, 0, 0)` and emit `(0, 0, 0)` instead of the blended/mean colour.
Near-black tones are still lifted (dimly lit); only exact black is off.

### Close-to-tray (v0.2.4) + start hidden (v0.2.5)

Since **v0.2.5 the app starts hidden in the tray**: on launch the window is
*not* opened — the process goes straight to the hidden/tray state with the
switch **Desligado (OFF)**. The capture only starts on the first Liga, so
the lights stay off until you activate them. (The packaged systemd service
uses `gui --auto-on` — v0.2.10 — which presses Liga at launch so the sharing
starts automatically at login; see *systemd --user service* below.) Pressing
the window's **X**
closes it for real, but the app keeps running in the background: the
capture/sync pipeline stays alive (Liga keeps syncing) and a small
**system-tray icon** appears in the taskbar's tray area (pure-Rust SNI/ksni
over D-Bus — no GTK, no libappindicator, no XWayland):

* **Right-click** the tray icon → context menu:
  * **Versão X** (v0.2.12) — informational line showing the installed
    version (disabled/gray; clicking it does nothing).
  * **Ligar/Desligar** — toggles the switch (Liga/Desliga) **without opening
    the window**: the capture starts on the first Liga, and Desliga powers
    the lights down while the PipeWire session stays alive.
  * **Abrir a interface** — re-opens the GUI window (the pipeline and switch
    state are preserved).
  * **Verificar atualização** (v0.2.12) — runs the GitHub update check and
    opens the window to show the result (see *Version system* below).
  * **Fechar tudo** — turns the lights off, disconnects the devices and exits.
* **Left-click** (or middle-click) the tray icon — also re-opens the GUI.
* **Ctrl+C / SIGTERM** (e.g. `systemctl --user stop ambilight-rs`) works
  whether the window is open or hidden.

The tray icon requires a StatusNotifier host (KDE Plasma, GNOME with the
AppIndicator extension, etc.). Without one, the app falls back to the old
behaviour: the window opens immediately and closing it exits the app.

> Wayland note: the xdg-shell protocol has no "un-minimize" operation, so the
> X button genuinely closes the surface and reopening re-runs the window
> (eframe reuses its event loop). This is the standard tray pattern on
> Wayland — there is no true "minimize to tray" like on X11.

### Version system (v0.2.12)

The installed version is visible in three places and checked against the
GitHub releases:

* **CLI**: `ambilight-rs --version` (also `--help`).
* **GUI window**: a "Versão X" line under the title plus a
  **Verificar atualizações** button. The result is shown inline:
  green "✓ Versão mais recente (X)", orange "⬆ Nova versão disponível: Y
  (instalada: X)" with the repository link, or gray "Verificação
  indisponível: <reason>" (offline, API error, …). The check runs on its
  own thread (`curl`, up to 10 s) so the UI never blocks.
* **Tray menu**: an informational "Versão X" line (disabled) and a
  "Verificar atualização" item that opens the window and runs the check.
* **Automatic check**: 3 s after every start the app queries
  `api.github.com/repos/Gemni715/ambilight-rs/releases/latest` once (off
  the async runtime); if a newer release exists, the window shows
  "⬆ Nova versão disponível" without any click.

Implementation notes: the check uses `curl` as a subprocess (no new HTTP
dependency; `curl` is in the Arch base and declared in the PKGBUILD
`depends`), parses `tag_name` with `serde_json` and compares versions with
the faithful semver port (`src/semver.rs`). An optional `GITHUB_TOKEN`
environment variable raises the API rate limit (only required if the
repository is ever made private again — it is **public** since v0.2.12).
Update releases are published automatically by the GitHub Actions release
workflow on every `v*` tag.

### Headless

```bash
# Capture the screen and sync all connected devices until Ctrl+C.
./target/release/ambilight-rs run

# List the detected Robobloq devices (no portal dialog).
./target/release/ambilight-rs list-devices

# List monitors via portal metadata only (no PipeWire capture).
./target/release/ambilight-rs list-monitors

# Show the effective configuration.
./target/release/ambilight-rs print-config

# Use a specific config file.
./target/release/ambilight-rs --config /path/to/config.toml
```

To inspect what the screencast portal actually returns on your session (useful
for debugging `displayId`/monitor detection), run the bundled probe:

```bash
cargo run --example probe_portal
```

On first run the **portal will show a screen-selection dialog** (standard XDG
behavior — the dialog appears during the `Start` call). Choose *"Multiple
monitors"* / the screens you want and confirm. The selection is then used for
capture.

Stop with `Ctrl+C` (or send `SIGTERM` — both shut down gracefully: the lights
are turned off and the devices disconnected before exit).

### systemd --user service (permanent background operation)

For hands-off operation — autostart at login **with the tray icon in the
panel and screen sharing starting automatically** — enable the packaged user
service:

```bash
systemctl --user enable --now ambilight-rs.service
```

The service runs `ambilight-rs gui --auto-on` (v0.2.10): the GUI starts
hidden in the tray with the Liga switch already pressed, so the screen
sharing begins at login without user interaction.

* **Tray icon**: the app registers a StatusNotifier (KSNI) icon — right-click
  for "Ligar/Desligar", "Abrir a interface" and "Fechar tudo"; left-click
  opens the window.
* **Autostart**: `WantedBy=graphical-session.target` — starts with your desktop
  session (the portal handshake needs a live session).
* **Crash recovery**: `Restart=on-failure` with a 2 s backoff; verified —
  `kill -9` on the daemon is restarted automatically by systemd.
* **Single instance**: the app takes a `flock` on
  `$XDG_RUNTIME_DIR/ambilight-rs.lock`; a second `run`/GUI instance prints
  *"outra instância do ambilight-rs já está em execução"* and exits, so the
  service and a manual launch never drive the same device twice.
* **Logs**: `journalctl --user -u ambilight-rs -f`.
* **Stop/update**: `systemctl --user stop ambilight-rs` sends SIGTERM (graceful,
  lights off; the restore token is kept). Package upgrades reload the unit and
  restart it automatically when enabled (post-install hook).

> On the **very first** start (no saved token yet) the XDG portal shows its
> screen-selection dialog — confirm it once with the "Permitir que o aplicativo
> faca isso sem perguntar" checkbox. The request uses
> `PersistMode::ExplicitlyRevoked` (persistent), so the portal's permission
> store remembers the choice: every later start (service restart, crash
> recovery, next login) is restored **silently — no dialog** — until the
> permission is revoked (System Settings → Applications → Screen Sharing /
> portal reset).

### Diagnostic logs

The app logs the pipeline's health at `info` level so you can confirm it is
working (no extra flags needed):

* `monitor display_id=… primary=… size=…` — a monitor was detected.
* `pipewire capture stream connected` / `capture buffer received` — screen
  capture is streaming frames.
* `capture frame emitted` — a throttled combined frame was sent to the sync
  engine.
* `sync runner received frame` — the sync engine received frames.
* `device registered` / `device connected` — a light was found and connected.

If `device connected … version=4.4.4 lamps_amount=4 id=040404` appears but the
hidraw device is `root:root 600`, the device is being read through the
transport's **default `50×0x04` fallback buffer** (see *Known limitations*), so
the sync engine treats it as `unknown_device` and skips it until the udev rule
above is installed.

To see more detail: `RUST_LOG=debug ./target/release/ambilight-rs`.

---

## Configuration

Copy `config.example.toml` to `config.toml` (next to the binary, or
`$XDG_CONFIG_HOME/ambilight-rs/config.toml`) and edit. Every field is optional;
unset fields use the original DX Light defaults. `ambilight-rs print-config`
shows the effective values.

Top-level keys mirror the Electron `electron-store` keys with the same
coercion semantics (`syncColor`, `syncSaturation`, `syncSpeed`,
`isLightCompression`, `fpsOptimization`). Per-device overrides (matched by
`uuid`) can pin `displayId`, `syncArea`, `syncMode`, `isSyncScreen`,
`colorCalibration`, and — importantly for USB HID/serial lights — the geometry
(`location`, `installationMethod`, `wireMap`, `edgeNumber`) that the hardware
does not report (see *Deviations*).

Since v0.2.0 there are three additional optional sections — `[enhance]`,
`[temporal]` and `[sampling]` (see *New pipeline* and `config.example.toml`).

---

## New pipeline — *APRIMORAMENTO ABSOLUTO* (v0.2.0)

The original per-frame pipeline is preserved end-to-end; v0.2.0 inserts three
optional, config-selected stages and hardens background operation. All stages
are **on by default** with conservative, clamped values; set `[enhance]
enabled = false` / `[temporal] mode = "off"` / `[sampling] mode = "original"`
to fall back to the faithful original behaviour at any point.

### 1. Perceptual colour enhancement (`[enhance]`, priority 1)

Applied **after** the device's colour calibration, before temporal smoothing:

* **Dark-tone lift** (`dark_lift`, default 45): raises the floor of dark tones
  so shadow detail becomes visible on the LEDs without touching bright areas.
* **Perceptual saturation** (`saturation`, default 2.6): HSV saturation
  multiplier — hue is preserved, colours become vivid without washing out.
  Since v0.2.7 the result is capped at **1.5 (super-saturation)** so colours
  can be pushed past pure hue — a wider reproducible gamut ("gama de cor
  maior").  Pure hues stay exact; low-saturation colours are pushed towards
  their dominant pigment.
* **Luminance gamma** (`gamma`, default 0.82): midtone brightening.
* **Adaptive adaptation** (`adaptive`, default `true`, v0.2.7): the saturation
  boost is modulated automatically by the frame's mean brightness — dark
  scenes get MORE saturation (colours pop out of the dark), bright scenes get
  LESS (avoids washing out).  Modulation clamped to [0.5, 1.5].  This is the
  "algo automático que pega o pigmento da cor" behaviour: the dominant pigment
  of every colour is extracted and reproduced, scene-aware.

Since v0.2.4 the defaults are a **vivid preset** (mission: "cores o mais
fortes/vívidas possíveis"): every step is hue-preserving, so pure hues keep
their identity while washed-out/low-saturation colours gain intensity. Set
`enabled = false` (or `saturation = 1.0, gamma = 1.0, dark_lift = 0,
adaptive = false`) to reproduce the un-enhanced colours.

The electrical limit is respected downstream (per-segment channel sums are
clamped by the existing protocol code), and every value is clamped to a safe
range (saturation 0..3, gamma 0.2..2, dark_lift 0..128).

### 2. Adaptive temporal smoothing (`[temporal]`, priority 3)

Replaces the original 10-frame linear ring average **inside the same
`syncMode == 1` gate** (device default `syncMode = 1`, so it runs):

* Small changes → smooth exponential blend (`base`, default 0.35) — flicker
  and noise are damped.
* Large scene changes → fast blend (`fast`, default 0.9) once the max-channel
  delta exceeds `threshold` (default 64) — transitions stay snappy.
* `mode = "ring"` restores the faithful legacy ring average; `"off"` disables
  temporal smoothing entirely.
* **Exact convergence (v0.2.9):** the smoother keeps its state in FLOAT and
  snaps to the input once the blended value already rounds to it on every
  channel.  A steady input is reproduced EXACTLY, and ±1 differences converge
  in ~2 frames instead of sticking in the rounding deadband of the
  integer-state version (the "some colours do not sync" fix).  Small changes
  still blend smoothly — the fix removes the permanent stick, not the
  smoothing.

### 3. Narrow-border sampling (`[sampling]`, priorities 1/4)

The layout only consumes the **border** cells of the colour grid (the physical
LED positions around the screen). The original converted the whole downsampled
frame into a `Vec<Color>` (~500 KB/frame at 1080p) and then sampled four
regions. The border sampler instead reads the raw RGB triples **directly**:

* Border cells sample a narrow strip hugging the corresponding screen edge
  (`strip`, default 2 → a 20 px band at full resolution with the default
  `samplingRate = 10`) — exactly where the LED sits.
* Interior cells sample their block centre (what the average/black-edge
  removal need).
* No full-frame colour conversion → much lower CPU and memory per frame.

Applies only to the HID/serial light path with `syncArea == 0`; keyboard/mouse
product types and `syncArea != 0` devices keep the faithful four-way sampling
(their whole-grid semantics differ). The capture stage still receives full
frames from the portal (PipeWire delivers what it delivers) — the saving is in
post-processing, not capture.

### 4. Latest-wins frame queue (priority 2)

The original `De()` queues every frame and processes one backlog frame per
received message; when the device write is slower than the frame rate the
display lags further behind. The port now drains the channel to the **newest**
frame on each message (stale backlog dropped). The LED strip always shows
(near-)current content; the `breaking` drop semantics and the Liga/Desliga
gate are unchanged.

### 5. Background operation hardening (priorities 6/8)

* **systemd --user service** with autostart + `Restart=on-failure` (see above).
* **Single-instance `flock`** (`$XDG_RUNTIME_DIR/ambilight-rs.lock`, released
  by the kernel even on crash).
* **SIGTERM/SIGINT graceful shutdown** — turns the lights off and disconnects
  (`Be()` analogue); the GUI closes its window on the next repaint. The saved
  portal restore token is **kept** (v0.2.10) so the next start is silent.
* **Config path fallback** — `$HOME/.config/ambilight-rs/config.toml` is used
  when `XDG_CONFIG_HOME` is unset (systemd --user services).
* **Portal persistence (verified)** — `PersistMode::ExplicitlyRevoked` plus
  `restore_token` save/reuse. The app reads the `restore_token` returned by
  `Start()` and re-passes it on the next `SelectSources()`
  (`$XDG_STATE_HOME/ambilight-rs/restore-token`, mode 0600). **Empirically
  verified on KDE 6.8.4 / portal 1.22.2:** after the first confirmation with
  the "remember" box ticked, every service restart restores the session
  **silently** — no dialog, first frame in ~0.3 s
  (`portal: restore_token saved (persistence granted)`). Since v0.2.10 the
  token survives shutdown, and the portal's permission store persists it on
  disk across reboots — every start is silent. See
  `docs/screen-capture/restore-token.md`. Full analysis in
  `docs/screen-capture/permissions.md`.

---

## Verified on real hardware

This port was run end-to-end on an actual **KDE Wayland** session (KWin 6,
PipeWire 1.6, `xdg-desktop-portal-kde`) with a **ROBOBLOQ USB HID light**
(`1a86:fe07`) attached:

* The portal screen-selection dialog appeared and the chosen monitor was
  detected (`display_id=DP-1`, `1920×1080`, primary).
* The PipeWire capture stream negotiated a raw-video format and streamed frames
  continuously (hundreds of buffers per minute at the screen's refresh rate).
* The throttled combined frames reached the sync engine (`sync runner received
  frame`), matching the capture rate.
* The light device was discovered and connected through the original
  `autoConnect` retry logic.
* With the hidraw node still `root:root 600` (no udev rule yet), the device came
  up as `id=040404` (`unknown_device`) via the transport's default fallback
  buffer and the sync engine faithfully skipped it — exactly the original's
  behavior for an unresponsive device. Installing the udev rule and reconnecting
  makes the real device respond and the light sync.

### v0.2.0 verification (KDE Wayland, same hardware)

* **New pipeline live**: headless `run` with the default config (enhance ON,
  adaptive temporal smoothing, border sampling) — capture streamed 1400+
  buffers, the sync engine processed 1400 frames (`dropped=0`, the latest-wins
  queue never needed to discard a backlog because the device write keeps up),
  and the light (`000603`, v1.9.4, 54 lamps) stayed connected with **zero
  errors**.
* **systemd --user service**: `enable --now` → active; autostart wired to
  `graphical-session.target`; `kill -9` on the daemon → restarted automatically
  (crash recovery verified); `systemctl --user stop` → graceful SIGTERM exit
  ("shutting down", lights off).
* **Single instance**: launching a second instance while the service runs
  prints *"outra instância do ambilight-rs já está em execução — encerrando."*
  and exits (flock verified).
* **SIGTERM shutdown**: graceful exit verified both headless and via systemd.

---

## How it maps to the original

| Rust module | Original JS module(s) | Role |
|---|---|---|
| `src/capture` | native addon `getMonitors()` + worker | portal + PipeWire capture, EDID/sysfs monitors |
| `src/sync` | `90337` (`T/O/R/P/k/A`) + `De()`/`Fe()` | per-frame sync engine, dongle poller |
| `src/device/connect` | `96439` ConnectSingleton, `64025` ConnManager, `70112` dongle children | discovery + autoConnect |
| `src/device/{hid,serial,ble,dongle}` | `51545`, `51070`, `73914`, `57069` | device classes |
| `src/device/discovery` | node-hid / node-serialport enumeration | sysfs enumeration |
| `src/transport/{hid,hidrb,serial}` | `5786`, `55883`, `5503` | transports (exact read/write quirks) |
| `src/protocol/{usb,rb,kb}` | `60895`, `62564`, KB protocol | packet builders + shared PacketId |
| `src/color/*` | `54790`, `79539`, `32071`, `42127`, … | grid/sampling/layout/lowlight/ring + NEW `enhance`/`temporal`/`border` stages |
| `src/catalog` | `88632` + `catalog.json` | device catalog (109 entries) |
| `src/semver` | `84154` + `29783` | version compare |
| `src/verify` | HID activation-code HMAC | keyboard/mouse verify |
| `src/config` | `81687` electron-store | TOML config + defaults |

### Protocol verification (REA study cycle)

All 25 original JS modules were extracted from `app.asar` and analyzed with
REA (complete 25/25 coverage), then cross-checked against the physical device.
A full re-audit on 2026-12-28 (v0.2.8) — REA over the whole `app.asar`
(4714 files), byte-level module comparison, direct hidraw protocol probe of
the physical device and live service verification — is recorded in
[`docs/audit-2026-12-28.md`](docs/audit-2026-12-28.md); it found and fixed
the BLE/DONGLE udev VID:PID (`ffaa:5555` / `ffaa:5656`).

Per-module findings of the original study cycle (re-verified in the audit):

* `5786` transport: `node-hid` (`HIDAsync.open`), writes prefixed with `0x00`
  (report ID), chunked to 64 bytes, `sleep(200)`, response matched on byte 3,
  default `50×0x04` — ported byte-for-byte. The bundled `node-hid` README
  confirms the `0x00` first-byte convention ("if your device does NOT use
  numbered reports, set the first byte to 0x00"), so the Linux hidraw path is
  wire-identical.
* Device report descriptor (`1a86:fe07` interface 0): vendor page `0xFF00`,
  **64-byte input and output reports, no report ID item** — consistent with the
  `0x00`-prefix convention above.
* `51545`: `id=040404` is the default-buffer fallback (bytes 5–7 of `50×0x04`);
  `turnOffLight` and `setSyncScreenStatus` (light = noop) ported exactly.
* `90337`: `if("040404"===f) return;` skips the whole sync pass — ported.
* `96439` autoConnect: up to 3 retries while `id=040404` (disconnect / 300 ms /
  reconnect / 100 ms / re-read), store-fallback `setDeviceInfo` only for HID
  devices with version `<1.7.3` whose id is **not** in the catalog — ported.
* `88632` catalog: `040404 = unknown_device` present (109 entries).

---

## Documented deviations

These are deliberate, behavior-preserving choices where the original relied on
Windows-only behavior or an unreadable native addon:

1. **`isPrimary`** — the portal does not expose an explicit "primary" flag; the
   stream whose position is `(0,0)` is treated as primary (unique), otherwise
   the first stream. (`kscreen-doctor -j` `priority` is not used.)
2. **`displayId`** — resolved from the portal source `mapping_id` first (e.g.
   `"DP-1"`), then `id`, then `pipewire_serial`, then index.
3. **`aspectRatio`** — computed from pixel width/height (the original addon's
   physical-size source is a binary we cannot read; same numeric result for real
   monitors).
4. **Capture downsampling** — the native addon's exact downsampling is a binary;
   the port uses stride downsampling by `samplingRate` (math-verified equivalent).
5. **`isSyncScreen`** — the original gates devices on a UI toggle; the headless
   port defaults it to `true` (TOML-overridable) so Ambilight works out of the box.
6. **Geometry for USB lights** — HID/serial lights do not report
   `location/installationMethod/wireMap/edgeNumber`; configure them via TOML
   (BLE devices report geometry automatically).
7. **`skipMouseFrames`** — the original's mouse-worker is gated on Windows, so
   it is inert on Linux; exposed as a TOML flag (default `false`).
8. **Hotplug** — node-usb-detection is replaced by a 500 ms poll of the device
   list with a 1500 ms debounce before `autoConnect`, and dongle-detach removes
   all BLE devices (same observable behavior).
9. **Per-frame error handling** — the original lets an unhandled rejection crash
   the frame; the port logs and continues (more robust across hotplug).
10. **GUI device-registration timing** — the original app always has monitors
    when a device registers (Windows enumerates them at startup), so every
    device gets a real `displayId` immediately.  The GUI registers devices at
    launch — *before* the capture session exists — so each device resolves to an
    empty `displayId`.  Once the capture starts (first Liga) the port re-resolves
    all `displayId`s against the now-known monitors
    (`DeviceRegistrar::refresh_display_ids`), restoring the original's effective
    state; without this the sync engine's per-frame monitor filter is empty and
    every frame fails with "no primary monitor".
11. **Latest-wins frame queue** (v0.2.0) — the original `De()` pushes every
    frame into a `VecDeque` and processes one backlog frame per received
    message; under a slow device write the stale backlog makes the display lag
    further behind.  The port drains the channel to the newest frame each time
    (stale frames dropped).  The `breaking` drop semantics and the Liga/
    Desliga gate are unchanged.

---

## Known limitations

* The **portal selection dialog** must be confirmed by the user on the first
  run (standard XDG behavior) — tick the **"remember"** checkbox so the backend
  emits `restore_data`. Since the `restore_token` save/reuse (v0.2.1), later
  starts (service, crash recovery, GUI) are restored **silently** — verified on
  KDE 6.8.4 / portal 1.22.2 (~0.3 s, no dialog). Revoke it in the system's
  screen-sharing settings if you ever need to change the selection; if the
  selected monitors change, the dialog reappears (normal XDG behavior).
* **hidraw/serial permissions** require the udev rule and `input`/`uucp` group
  membership above (or root). Until then the USB light opens through the
  transport's default fallback buffer and registers as `id=040404`
  (`unknown_device`), which the sync engine skips — the same behavior the
  original shows for a device that does not answer. The GUI flags this case
  explicitly. After `usermod -aG input,uucp $USER` you must **log out / back in**
  for the session to pick up the group; the same session keeps failing with
  `EACCES`. Plain `sudo` is not a workaround (see *Device permissions*).
* Only devices with a supported VID:PID are detected; BLE lights are reached
  through the dongle's children list.
* **Tray icon** (v0.2.4): requires a StatusNotifier host (SNI over D-Bus). On
  KDE Plasma it is native; on GNOME you need the AppIndicator extension.
  Without a host the app falls back to "close = exit". Wayland has no
  un-minimize operation, so the X button closes the window for real and
  re-opening re-runs it (documented above in *Close-to-tray*).

---

## License

MIT (matching the original DX Light `LICENSE`).