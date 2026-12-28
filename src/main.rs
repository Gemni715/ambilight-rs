//! ambilight-rs — native Rust port of the DX Light (Robobloq quiklight)
//! Ambilight/Sync feature for Arch Linux / CachyOS (Wayland).
//!
//! Module layout mirrors the original Electron app's module graph:
//!
//!  * `catalog`  — device catalog (88632 + catalog.json)
//!  * `color`    — color model, grid/sampling, layout, lowlight, ring sync
//!  * `config`   — TOML config + electron-store emulation
//!  * `protocol` — USB / RB / keyboard packet builders + shared PacketId
//!  * `transport`— hidraw / hid-RB / serial transports (5786 / 55883 / 5503)
//!  * `device`   — device classes, discovery, connect manager, dongle poller
//!  * `capture`  — Wayland screen capture (XDG portal + PipeWire)
//!  * `sync`     — the sync engine (90337 `T/O/R/P/k/A`)
//!  * `gui`      — egui window with the Liga/Desliga switch (`sendSyncSwitch`)
//!  * `semver`   — version compare (84154 + 29783)
//!  * `verify`   — HID keyboard activation-code HMAC verify
//!
//! Runtime wiring (this file) reproduces the original main-process flow:
//!
//!  1. load the store/config (`syncSpeed` + `syncInterval` -> `finalSyncSpeed`);
//!  2. build the shared event channel, device registry, packet id and the
//!     ConnectSingleton (96439);
//!  3. start Wayland capture (portal + PipeWire);
//!  4. `ready-to-show` analogue: after 2 s run `autoConnect`;
//!  5. run the sync engine (`De()` message handler) over captured frames;
//!  6. run the 3 s dongle-children poller (`Fe()`);
//!  7. USB hotplug watcher: attach -> 1500 ms debounce -> `autoConnect`;
//!     dongle detach -> remove all BLE devices.
//!
//! The default mode (`gui`, or no subcommand) opens the egui window with the
//! Liga/Desliga switch; `gui --auto-on` starts with the switch already ON
//! (screen sharing begins at launch — used by the systemd --user service);
//! `run` keeps the previous headless behaviour.

// This is a *faithful* port of the original app's device/protocol surface, so
// many device methods, protocol builders, constants and struct fields are
// implemented for completeness even though the Ambilight/Sync path only
// exercises a subset of them.  Suppress the resulting dead-code noise rather
// than deleting faithful code (each item is kept because it mirrors the
// original module graph).
#![allow(dead_code)]

mod capture;
mod catalog;
mod color;
mod config;
mod device;
mod gui;
mod protocol;
mod semver;
mod sync;
mod transport;
mod verify;
mod version;

use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tokio::sync::mpsc;
use tokio::time::sleep;
use tracing::{debug, info, warn};

use crate::capture::Monitor;
use crate::config::{AppConfig, Store};
use crate::device::connect::{new_registry, ConnManager, ConnectSingleton, DeviceRegistrar};
use crate::device::{DeviceEntry, DeviceObject};
use crate::protocol::SharedPacketId;
use crate::sync::{SyncEngine, SyncRunner};
use crate::transport::TransportEvent;

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Parser)]
#[command(
    name = "ambilight-rs",
    version,
    about = "Native Wayland port of the DX Light Ambilight (Robobloq quiklight)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Path to the TOML configuration file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Open the GUI window with the Liga/Desliga switch (default).
    Gui {
        /// Start with the switch already ON (Liga): begin screen sharing at
        /// launch without waiting for the first switch press.  Used by the
        /// systemd --user service so the ambilight starts automatically at
        /// login and the tray icon stays available in the panel.
        #[arg(long)]
        auto_on: bool,
    },
    /// Run headless: capture the screen and sync the devices until Ctrl+C.
    Run,
    /// List monitors via portal metadata only (no PipeWire capture).
    ListMonitors,
    /// List the detected Robobloq devices (hid / serial / RB).
    ListDevices,
    /// Print the effective configuration and exit.
    PrintConfig,
}

/// Resolve the config path: `--config` > `$XDG_CONFIG_HOME/ambilight-rs/config.toml`
/// > `$HOME/.config/ambilight-rs/config.toml` > `./config.toml`.
///
/// A missing file yields the default config.  The `$HOME` fallback covers
/// environments without `XDG_CONFIG_HOME` (e.g. systemd --user services —
/// mission priority 8).
fn resolve_config_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let p = Path::new(&xdg).join("ambilight-rs").join("config.toml");
        if p.exists() {
            return p;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home)
            .join(".config")
            .join("ambilight-rs")
            .join("config.toml");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("config.toml")
}

fn load_config(explicit: Option<&Path>) -> (PathBuf, AppConfig) {
    let path = resolve_config_path(explicit);
    match config::load(&path) {
        Ok(cfg) => {
            if path.exists() {
                info!(path = %path.display(), "loaded config");
            } else {
                info!(path = %path.display(), "no config file, using defaults");
            }
            (path, cfg)
        }
        Err(e) => {
            warn!(error = %e, path = %path.display(), "config parse failed, using defaults");
            (path, AppConfig::default())
        }
    }
}

// ---------------------------------------------------------------------------
// single-instance lock (mission priority 6)
// ---------------------------------------------------------------------------

/// Non-blocking `flock` on `$XDG_RUNTIME_DIR/ambilight-rs.lock`.  When
/// `XDG_RUNTIME_DIR` is unset the fallback is `/tmp/ambilight-rs-<uid>.lock`
/// — PER-USER, so two users on one machine never collide on the world-writable
/// `/tmp` (v0.2.11).  The lock is per-user and released automatically by the
/// kernel when the process exits — even on crash — so no stale-lock recovery
/// is needed.
///
/// Returns `Ok(Some(file))` when this instance acquired the lock (the caller
/// must keep the file alive), or `Ok(None)` when another instance already
/// holds it.
fn try_instance_lock() -> Result<Option<std::fs::File>> {
    let path = match std::env::var("XDG_RUNTIME_DIR") {
        Ok(dir) => Path::new(&dir).join("ambilight-rs.lock"),
        Err(_) => {
            let uid = unsafe { libc::getuid() };
            PathBuf::from(format!("/tmp/ambilight-rs-{uid}.lock"))
        }
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("instance lock {}", path.display()))?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Ok(None);
        }
        return Err(err.into());
    }
    Ok(Some(file))
}

/// Human-readable message for the "already running" case.
fn already_running_message() -> String {
    "outra instância do ambilight-rs já está em execução — encerrando.\n\
     (se o serviço systemd está ativo: systemctl --user status ambilight-rs)"
        .to_string()
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() {
    // tracing: default `info`, overridable via RUST_LOG.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "ambilight_rs=info,info".into()),
        )
        .init();

    let cli = Cli::parse();

    let result = match cli.command {
        None => run_gui(&cli.config, false).await,
        Some(Command::Gui { auto_on }) => run_gui(&cli.config, auto_on).await,
        Some(Command::Run) => run(&cli.config).await,
        Some(Command::ListMonitors) => list_monitors().await,
        Some(Command::ListDevices) => list_devices(),
        Some(Command::PrintConfig) => print_config(&cli.config),
    };

    if let Err(e) = result {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// run
// ---------------------------------------------------------------------------

async fn run(config_arg: &Option<PathBuf>) -> Result<()> {
    // Single-instance lock (mission priority 6): the systemd --user service
    // and a manual `run` can coexist only one at a time.
    let _instance_lock: Option<std::fs::File> = match try_instance_lock()? {
        Some(f) => Some(f),
        None => {
            eprintln!("{}", already_running_message());
            return Ok(());
        }
    };

    let (config_path, cfg) = load_config(config_arg.as_deref());
    let store = Store::from_config(&cfg);

    // `finalSyncSpeed = syncSpeed + syncInterval` (index.js constant object).
    let final_sync_speed_ms: i64 = store.sync_speed as i64 + capture::SYNC_INTERVAL_MS;
    info!(
        config = %config_path.display(),
        sync_color = store.sync_color,
        sync_saturation = store.sync_saturation,
        sync_speed = store.sync_speed,
        final_sync_speed_ms,
        is_light_compression = store.is_light_compression,
        "store resolved"
    );

    // Shared event channel (transports + connect manager emit; we consume).
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<TransportEvent>();

    // Device registry (96439 `Se.devices`), shared packet id, ConnectSingleton.
    let devices = new_registry();
    let packet_id: SharedPacketId = protocol::new_shared_packet_id();
    let singleton = ConnectSingleton::new(
        devices.clone(),
        event_tx.clone(),
        packet_id.clone(),
        cfg.clone(),
    );

    // The entries list (`Le` equivalent) + monitors, shared with the sync
    // engine and the registrar.
    let entries: Arc<Mutex<Vec<DeviceEntry>>> = Arc::new(Mutex::new(Vec::new()));
    let monitors: Arc<Mutex<Vec<Monitor>>> = Arc::new(Mutex::new(Vec::new()));
    let registrar = Arc::new(DeviceRegistrar::new(
        entries.clone(),
        monitors.clone(),
        cfg.clone(),
    ));

    // Dongle-children poller (`Fe()`): `active` mirrors `Ne` (toggled by the
    // `dongleScan` event).
    let poller = Arc::new(crate::device::connect::DonglePoller::new(
        devices.clone(),
        registrar.clone(),
        packet_id.clone(),
        event_tx.clone(),
    ));
    let poller_active = poller.active.clone();
    let poller_stop = poller.stop.clone();

    // Event handler: the original UI listens to these events; the headless
    // port logs them and applies the device-list consequences.
    {
        let entries = entries.clone();
        let singleton = singleton.clone();
        tokio::spawn(async move {
            while let Some(ev) = event_rx.recv().await {
                match ev {
                    TransportEvent::ReportSyncScreen(_) => {
                        debug!("reportSyncScreen from device");
                    }
                    TransportEvent::DonglePause(pause) => {
                        debug!(pause, "donglePause");
                    }
                    TransportEvent::DongleScan(scan) => {
                        debug!(scan, "dongleScan");
                        poller_active.store(scan, Ordering::Relaxed);
                    }
                    TransportEvent::Disconnected(path) => {
                        warn!(path = %path, "device disconnected");
                        // Remove the device object (96439 `removeDevice`) and
                        // its entry (the renderer deletes the device on error).
                        singleton.remove_device(&path);
                        entries.lock().unwrap().retain(|e| e.path != path);
                    }
                }
            }
        });
    }

    // Start Wayland capture (blocks until the portal selection is confirmed).
    // Headless mode is always "on" — the capture gate flag never blocks.
    let capture_on = Arc::new(AtomicBool::new(true));
    let session = capture::start(final_sync_speed_ms, capture_on)
        .await
        .context("screen capture (portal/PipeWire)")?;

    {
        let mut m = monitors.lock().unwrap();
        *m = session.monitors.lock().unwrap().clone();
        for mon in m.iter() {
            info!(
                display_id = %mon.display_id,
                primary = mon.is_primary,
                size = %format!("{}x{}", mon.width, mon.height),
                physical_mm = %format!("{}x{}", mon.width_mm, mon.height_mm),
                "monitor"
            );
        }
    }

    // Sync engine (`De()`): persistent queue + ring map, one backlog frame
    // processed per received message.  Headless mode is always enabled.
    let breaking = Arc::new(AtomicBool::new(false));
    let enabled = Arc::new(AtomicBool::new(true));
    let frames = Arc::new(AtomicU64::new(0));
    let mut runner = SyncRunner::new(
        SyncEngine::new(devices.clone(), store),
        entries.clone(),
        monitors.clone(),
        breaking.clone(),
        enabled.clone(),
        frames.clone(),
    );
    tokio::spawn(async move {
        runner.run(session.frame_rx).await;
    });

    // Dongle-children poller task.
    {
        let poller = poller.clone();
        tokio::spawn(async move {
            poller.run().await;
        });
    }

    // `ready-to-show` analogue: after 2 s, `autoConnect`.
    {
        let singleton = singleton.clone();
        let registrar = registrar.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(2000)).await;
            info!("initial autoConnect (ready-to-show analogue)");
            singleton.auto_connect(&registrar).await;
        });
    }

    // USB hotplug watcher (headless replacement for node-usb-detection):
    // poll the device list; on a change, debounce 1500 ms then `autoConnect`;
    // if the dongle disappeared, remove all BLE devices.
    {
        let singleton = singleton.clone();
        let registrar = registrar.clone();
        let devices = devices.clone();
        let entries = entries.clone();
        tokio::spawn(async move {
            hotplug_watcher(singleton, registrar, devices, entries).await;
        });
    }

    info!("ambilight-rs running — press Ctrl+C (or send SIGTERM) to stop");
    // Graceful shutdown on SIGINT or SIGTERM (mission priority 6): systemd
    // sends SIGTERM on stop/restart, so the daemon must exit cleanly.
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("SIGTERM handler")?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
    }
    // The saved portal restore token is KEPT on shutdown: the portal's
    // permission store persists it across restarts and reboots, so the next
    // start passes it for a silent restore (no consent dialog).  A stale
    // token self-heals in `capture::start`'s retry loop.
    info!("shutting down");
    // `Be()` analogue: turn the lights off and disconnect before exit so the
    // strip visibly powers down (also makes `Restart=on-failure` clean).
    {
        let objs: Vec<Arc<DeviceObject>> = devices.lock().unwrap().clone();
        for d in &objs {
            let _ = d.turn_off_light().await;
            d.disconnect();
        }
    }
    poller_stop.store(true, Ordering::Relaxed);
    Ok(())
}

// ---------------------------------------------------------------------------
// run_gui — egui window with the Liga/Desliga switch (default mode)
// ---------------------------------------------------------------------------

async fn run_gui(config_arg: &Option<PathBuf>, auto_on: bool) -> Result<()> {
    // Single-instance lock (mission priority 6): opening the GUI while the
    // systemd service (or another GUI) runs would start a second capture
    // session + sync loop driving the same device — the lock prevents that.
    let _instance_lock: Option<std::fs::File> = match try_instance_lock()? {
        Some(f) => Some(f),
        None => {
            eprintln!("{}", already_running_message());
            return Ok(());
        }
    };

    let (config_path, cfg) = load_config(config_arg.as_deref());
    let store = Store::from_config(&cfg);

    let final_sync_speed_ms: i64 = store.sync_speed as i64 + capture::SYNC_INTERVAL_MS;
    info!(
        config = %config_path.display(),
        sync_color = store.sync_color,
        sync_saturation = store.sync_saturation,
        sync_speed = store.sync_speed,
        final_sync_speed_ms,
        is_light_compression = store.is_light_compression,
        "store resolved (gui)",
    );

    // Same wiring as the headless `run()` (shared event channel, registry,
    // ConnectSingleton, entries, monitors, registrar, dongle poller).
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<TransportEvent>();

    let devices = new_registry();
    let packet_id: SharedPacketId = protocol::new_shared_packet_id();
    let singleton = ConnectSingleton::new(
        devices.clone(),
        event_tx.clone(),
        packet_id.clone(),
        cfg.clone(),
    );

    let entries: Arc<Mutex<Vec<DeviceEntry>>> = Arc::new(Mutex::new(Vec::new()));
    let monitors: Arc<Mutex<Vec<Monitor>>> = Arc::new(Mutex::new(Vec::new()));
    let registrar = Arc::new(DeviceRegistrar::new(
        entries.clone(),
        monitors.clone(),
        cfg.clone(),
    ));

    let poller = Arc::new(crate::device::connect::DonglePoller::new(
        devices.clone(),
        registrar.clone(),
        packet_id.clone(),
        event_tx.clone(),
    ));
    let poller_active = poller.active.clone();
    let poller_stop = poller.stop.clone();

    // Event handler: log transport events + apply device-list consequences.
    {
        let entries = entries.clone();
        let singleton = singleton.clone();
        tokio::spawn(async move {
            while let Some(ev) = event_rx.recv().await {
                match ev {
                    TransportEvent::ReportSyncScreen(_) => {
                        debug!("reportSyncScreen from device");
                    }
                    TransportEvent::DonglePause(pause) => {
                        debug!(pause, "donglePause");
                    }
                    TransportEvent::DongleScan(scan) => {
                        debug!(scan, "dongleScan");
                        poller_active.store(scan, Ordering::Relaxed);
                    }
                    TransportEvent::Disconnected(path) => {
                        warn!(path = %path, "device disconnected");
                        singleton.remove_device(&path);
                        entries.lock().unwrap().retain(|e| e.path != path);
                    }
                }
            }
        });
    }

    // GUI shared state + runtime supervisor task (owns capture + sync).
    let (shared, cmd_rx) = gui::GuiShared::new();
    {
        let shared = shared.clone();
        let devices = devices.clone();
        let registrar = registrar.clone();
        let entries = entries.clone();
        let monitors = monitors.clone();
        tokio::spawn(async move {
            gui::run(shared, devices, registrar, entries, monitors, store, cmd_rx).await;
        });
    }

    // `--auto-on` (systemd --user service): press the Liga switch at launch so
    // the screen sharing starts automatically at login (mission: start sharing
    // at system startup, without user interaction).  The runtime task processes
    // SetOn(true) exactly like a manual Liga press — portal handshake (silent
    // when the saved restore token is honoured), capture start and sync
    // gating.  The window stays hidden in the tray.
    if auto_on {
        info!("auto-on: Ligando na inicialização — compartilhamento automático da tela");
        shared.send_set_on(true);
    }

    // Dongle-children poller task.
    {
        let poller = poller.clone();
        tokio::spawn(async move {
            poller.run().await;
        });
    }

    // `ready-to-show` analogue: after 2 s, `autoConnect`.
    {
        let singleton = singleton.clone();
        let registrar = registrar.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(2000)).await;
            info!("initial autoConnect (ready-to-show analogue)");
            singleton.auto_connect(&registrar).await;
        });
    }

    // USB hotplug watcher (same as headless).
    {
        let singleton = singleton.clone();
        let registrar = registrar.clone();
        let devices = devices.clone();
        let entries = entries.clone();
        tokio::spawn(async move {
            hotplug_watcher(singleton, registrar, devices, entries).await;
        });
    }

    // Open the window (re-openable loop below).  `#[tokio::main]` runs this
    // future on the process's main thread (block_on), and winit requires its
    // event loop there, so the blocking eframe call is made directly —
    // spawned tasks keep running on the runtime's worker threads meanwhile.
    let gui_shared = shared.clone();

    // Graceful shutdown on Ctrl+C / SIGTERM (mission priority 6): tokio
    // captures both signals (preventing the default terminate), sets the quit
    // flag, and the GUI closes itself on the next repaint (<= 500 ms) — or,
    // when hidden in the tray, the wait loop polls the flag every 50 ms — so
    // the shutdown path below (lights off + disconnect) always runs.
    {
        let shared = shared.clone();
        tokio::spawn(async move {
            let mut sigterm =
                match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                    Ok(s) => s,
                    Err(_) => return,
                };
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
            info!("signal received — closing GUI");
            shared.quit.store(true, Ordering::Relaxed);
        });
    }

    // System tray (mission: close-to-tray on X).  Created once, OUTSIDE
    // eframe, and held for the whole run_gui lifetime — `TrayIcon::drop`
    // removes the icon.  Retries for up to 10 s while the panel is still
    // booting; only when no StatusNotifier host ever appears does it fall
    // back to the old behaviour (closing the window exits the app).
    let tray = gui::create_tray_with_retry(Duration::from_secs(10)).await;

    // Start hidden in the tray (mission: start minimized in the tray):
    // the window is NOT opened on launch — the process goes straight to
    // the hidden wait loop below, with the switch Desligado (OFF).  The
    // window opens only when the user clicks "Abrir a interface" (or
    // left-clicks the tray icon), and the switch is toggled from the
    // tray menu ("Ligar/Desligar") without opening the window.
    // X closes the window for real (eframe's run() returns; the process
    // stays alive and the capture/sync pipeline keeps running).  While
    // hidden we wait for tray events: "Abrir"/left-click re-opens the window
    // (eframe reuses its thread-local event loop, so re-running is
    // supported), "Ligar/Desligar" toggles the switch, and
    // "Fechar tudo"/SIGTERM/Ctrl+C shuts everything down.
    let mut first_launch = true;
    loop {
        if shared.quit.load(Ordering::Relaxed) {
            break;
        }
        // No StatusNotifier host (tray.is_none()) falls back to the old
        // behaviour: open the window immediately (closing it exits).
        if !first_launch || tray.is_none() {
            gui::launch(gui_shared.clone()).map_err(|e| anyhow::anyhow!("gui: {e}"))?;
        }
        let was_first = first_launch;
        first_launch = false;

        if shared.quit.load(Ordering::Relaxed) {
            break; // SIGTERM / Ctrl+C / "Fechar tudo" while visible
        }

        if tray.is_none() {
            break; // no tray — X means exit (fallback)
        }

        // --- hidden: wait for tray/menu events -----------------------------
        if was_first {
            info!("GUI started in tray (window hidden) — running in the background");
        } else {
            info!("GUI closed to tray — running in the background");
        }

        // Test hook (`AMBILIGHT_TEST_AUTO_REOPEN_MS`): re-open the window
        // once after the configured delay, so the live smoke test can drive
        // the close-to-tray -> re-open cycle without a tray click.
        let mut auto_reopen_at = std::env::var("AMBILIGHT_TEST_AUTO_REOPEN_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(|ms| Instant::now() + Duration::from_millis(ms));

        loop {
            if shared.quit.load(Ordering::Relaxed) {
                break;
            }
            if let Some(at) = auto_reopen_at {
                if Instant::now() >= at {
                    auto_reopen_at = None; // one-shot
                    info!("test hook: auto-reopening the GUI window");
                    break;
                }
            }
            match gui::poll_tray_action() {
                gui::TrayAction::Open => break, // re-open the window
                gui::TrayAction::CheckUpdate => {
                    // Request the update check and open the window so the
                    // result is visible (the GUI consumes the flag on its
                    // first repaint and runs the check off-thread).
                    shared.check_update.store(true, Ordering::Relaxed);
                    break;
                }
                gui::TrayAction::QuitAll => {
                    shared.quit.store(true, Ordering::Relaxed);
                    break;
                }
                gui::TrayAction::Toggle => shared.toggle(),
                gui::TrayAction::None => {}
            }
            sleep(Duration::from_millis(50)).await;
        }
        if shared.quit.load(Ordering::Relaxed) {
            break;
        }
        info!("re-opening the GUI window");
    }

    // Remove the tray icon before shutting down.
    drop(tray);

    // Shutdown (the `Be()` analogue): stop the poller, turn the lights off
    // and disconnect every device.  The saved portal restore token is KEPT
    // so the next start silently restores the capture session (no consent
    // dialog); a stale token self-heals in `capture::start`'s retry loop.
    info!("shutting down");
    poller_stop.store(true, Ordering::Relaxed);
    let objs: Vec<Arc<DeviceObject>> = devices.lock().unwrap().clone();
    for d in &objs {
        let _ = d.turn_off_light().await;
        d.disconnect();
    }
    Ok(())
}

/// True when any discovered path has no registered device object — i.e. a new
/// device OR a same-path reconnect after the `Disconnected` event removed the
/// object (v0.2.11 hotplug detection).
fn any_unregistered(cur: &HashMap<String, u16>, registered: &[String]) -> bool {
    cur.keys().any(|p| !registered.iter().any(|r| r == p))
}

/// Poll `ConnManager::list()` and react to changes:
///  * attach  -> debounce 1500 ms -> `autoConnect`
///  * dongle detach -> remove all BLE-type device objects + entries.
///
/// v0.2.11: the "new device" detection is REGISTRY-BASED — every discovered
/// path WITHOUT a registered device object schedules a debounced `autoConnect`.
/// This also catches a same-path unplug+replug inside the 500 ms poll window
/// (the `Disconnected` event removed the object, so the path is unregistered
/// again -> re-connect) and self-heals connect failures (an unregistered path
/// retriggers `autoConnect` until it registers).  The prev/cur diff is kept
/// only for the dongle-detach detection.
async fn hotplug_watcher(
    singleton: ConnectSingleton,
    registrar: Arc<DeviceRegistrar>,
    devices: Arc<Mutex<Vec<Arc<DeviceObject>>>>,
    entries: Arc<Mutex<Vec<DeviceEntry>>>,
) {
    let mut prev: HashMap<String, u16> = ConnManager::list()
        .into_iter()
        .map(|d| (d.path.clone(), d.product_id))
        .collect();
    let mut pending_since: Option<Instant> = None;

    loop {
        sleep(Duration::from_millis(500)).await;

        let cur: HashMap<String, u16> = ConnManager::list()
            .into_iter()
            .map(|d| (d.path.clone(), d.product_id))
            .collect();

        // Registry-based detection: any discovered path without a registered
        // device object schedules a debounced autoConnect (first detection
        // only — the pending window is NOT refreshed, so the fire happens
        // 1500 ms after the first sighting; a failed connect leaves the path
        // unregistered and re-arms the timer, self-healing).  Runs EVERY poll
        // (before the prev/cur move below).
        if pending_since.is_none() {
            let registered: Vec<String> = {
                let devices = devices.lock().unwrap();
                devices.iter().map(|d| d.path()).collect()
            };
            if any_unregistered(&cur, &registered) {
                pending_since = Some(Instant::now());
            }
        }

        if cur != prev {
            // Dongle detach: previous list had the dongle, current does not.
            let had_dongle = prev.values().any(|pid| *pid == device::DONGLE_PID);
            let has_dongle = cur.values().any(|pid| *pid == device::DONGLE_PID);
            if had_dongle && !has_dongle {
                info!("dongle detached — removing all BLE devices");
                let ble_paths: Vec<String> = {
                    let mut devices = devices.lock().unwrap();
                    let paths: Vec<String> = devices
                        .iter()
                        .filter(|d| d.dev_type() == "ble")
                        .map(|d| d.path())
                        .collect();
                    devices.retain(|d| d.dev_type() != "ble");
                    paths
                };
                for path in &ble_paths {
                    entries.lock().unwrap().retain(|e| e.path != *path);
                }
            }
            prev = cur;
        }

        // Debounce: fire autoConnect once 1500 ms after the detection.
        if let Some(since) = pending_since {
            if since.elapsed() >= Duration::from_millis(1500) {
                pending_since = None;
                info!("USB change detected — autoConnect (debounced)");
                singleton.auto_connect(&registrar).await;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// list-monitors
// ---------------------------------------------------------------------------

async fn list_monitors() -> Result<()> {
    let monitors = capture::list_monitors()
        .await
        .context("portal list monitors")?;
    if monitors.is_empty() {
        println!("no monitors reported by the portal");
        return Ok(());
    }
    for m in &monitors {
        println!(
            "{} display_id={} {}x{} physical={}x{}mm node={}",
            if m.is_primary { "*" } else { " " },
            m.display_id,
            m.width,
            m.height,
            m.width_mm,
            m.height_mm,
            m.node_id,
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// list-devices
// ---------------------------------------------------------------------------

fn list_devices() -> Result<()> {
    let list = ConnManager::list();
    if list.is_empty() {
        println!("no Robobloq devices detected");
        return Ok(());
    }
    for d in &list {
        println!(
            "path={:<20} type={:<10} vid={:04x} pid={:04x} interface={} manufacturer={}",
            d.path, d.device_type, d.vendor_id, d.product_id, d.interface, d.manufacturer
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// print-config
// ---------------------------------------------------------------------------

fn print_config(config_arg: &Option<PathBuf>) -> Result<()> {
    let (path, cfg) = load_config(config_arg.as_deref());
    let store = Store::from_config(&cfg);
    let final_sync_speed_ms = store.sync_speed as i64 + capture::SYNC_INTERVAL_MS;

    println!("config file : {}", path.display());
    println!("exists      : {}", path.exists());
    println!("--- store (effective) ---");
    println!("sync_color          = {}", store.sync_color);
    println!("sync_saturation     = {}", store.sync_saturation);
    println!("sync_speed          = {}", store.sync_speed);
    println!("is_light_compression= {}", store.is_light_compression);
    println!("fps_optimization    = {}", store.fps_optimization);
    println!("skip_mouse_frames   = {}", store.skip_mouse_frames);
    println!("finalSyncSpeed      = {} ms", final_sync_speed_ms);
    println!("--- new pipeline (mission APRIMORAMENTO ABSOLUTO) ---");
    println!(
        "enhance             = {} (saturation={}, gamma={}, dark_lift={})",
        store.enhance_enabled,
        store.enhance_saturation,
        store.enhance_gamma,
        store.enhance_dark_lift
    );
    println!(
        "temporal            = {:?} (base={}, fast={}, threshold={})",
        store.temporal_mode, store.temporal_base, store.temporal_fast, store.temporal_threshold
    );
    println!(
        "sampling            = {} (strip={})",
        if store.sampling_border {
            "border (narrow-edge)"
        } else {
            "original (faithful)"
        },
        store.border_strip
    );
    if !cfg.devices.is_empty() {
        println!("--- device overrides ---");
        for o in &cfg.devices {
            println!(
                "uuid={:?} display_id={:?} sync_area={:?} sync_mode={:?} is_sync_screen={:?}",
                o.uuid, o.display_id, o.sync_area, o.sync_mode, o.is_sync_screen
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn cli_gui_auto_on_parses() {
        let cli = Cli::try_parse_from(["ambilight-rs", "gui", "--auto-on"]).unwrap();
        match cli.command {
            Some(Command::Gui { auto_on }) => assert!(auto_on, "--auto-on must set auto_on"),
            other => panic!("expected Gui {{ auto_on: true }}, got {other:?}"),
        }
    }

    #[test]
    fn cli_gui_without_flag_has_auto_on_false() {
        let cli = Cli::try_parse_from(["ambilight-rs", "gui"]).unwrap();
        match cli.command {
            Some(Command::Gui { auto_on }) => assert!(!auto_on),
            other => panic!("expected Gui {{ auto_on: false }}, got {other:?}"),
        }
    }

    #[test]
    fn cli_no_subcommand_is_default_gui() {
        let cli = Cli::try_parse_from(["ambilight-rs"]).unwrap();
        assert!(
            cli.command.is_none(),
            "no subcommand must default to the GUI"
        );
    }

    #[test]
    fn any_unregistered_detects_new_and_reconnected_paths() {
        let registered = vec!["/dev/hidraw0".to_string(), "aabbccddeeff".to_string()];

        // All discovered paths registered -> nothing to do.
        let cur: HashMap<String, u16> = HashMap::from([
            ("/dev/hidraw0".to_string(), 0xFE07u16),
            ("aabbccddeeff".to_string(), 0x5555u16),
        ]);
        assert!(!any_unregistered(&cur, &registered));

        // A NEW path (not in the registry) -> schedule autoConnect.
        let mut cur2 = cur.clone();
        cur2.insert("/dev/hidraw1".to_string(), 0xFE07u16);
        assert!(any_unregistered(&cur2, &registered));

        // SAME-PATH reconnect: /dev/hidraw0 was unplugged+replugged inside the
        // poll window; the Disconnected event removed the object, so the path
        // is NOT registered -> re-connect is scheduled (v0.2.11 fix).
        let cur3: HashMap<String, u16> = HashMap::from([("/dev/hidraw0".to_string(), 0xFE07u16)]);
        let registered_without_0: Vec<String> = vec!["aabbccddeeff".to_string()];
        assert!(any_unregistered(&cur3, &registered_without_0));

        // Empty registry + any device -> schedule.
        assert!(any_unregistered(&cur, &[]));

        // No devices discovered -> nothing.
        assert!(!any_unregistered(&HashMap::new(), &registered));
    }
}
