//! GUI — basic egui/eframe window with a **Liga / Desliga** (on/off) switch.
//!
//! # Architecture
//!
//! The window runs on the process's main thread (`eframe::run_native`
//! blocks until the window closes; winit requires its event loop there).
//! A background tokio task ([`run`]) owns the runtime pipeline (device
//! registry, connect manager, capture session, sync runner, dongle poller,
//! hotplug watcher) and reacts to [`GuiCmd::SetOn`] commands sent by the
//! button.  The two sides share a [`GuiShared`] (atomic switch state +
//! lock-protected status snapshot).
//!
//! # Switch semantics (faithful to the original `sendSyncSwitch` handler)
//!
//! The original renderer toggle calls `sendSyncSwitch(oldState)` which lands
//! in module `g` (`turnOnSingle/Group` / `turnOffSingle/Group`):
//!
//!  * **Liga**  — BLE/dongle (and keyboard) devices get
//!    `setSyncScreenStatus(1)`, then `setScreenWorker(true)` starts the
//!    capture worker (`De()`).  The HID light itself receives nothing (its
//!    colors are driven by the sync engine).
//!  * **Desliga** — `setScreenWorker(false)` stops the worker (`je()`), BLE
//!    devices get `setSyncScreenStatus(0)`.
//!
//! This port additionally turns HID/serial lights off via `turnOffLight()`
//! (51545) on Desliga and on exit — the original quit path `Be()` calls
//! `turnOffLights` (51772) before disconnecting, so the light visibly powers
//! down.  (Documented deviation: the original main switch leaves HID lights
//! showing the last frame.)
//!
//! # Documented deviations
//!
//! * The original destroys/recreates the capture worker on every toggle
//!   (`je()` / `De()`); this GUI keeps the PipeWire session alive and gates
//!   frame processing with the `enabled` flag inside [`crate::sync::SyncRunner`]
//!   (desliga = frames dropped, ligado = frames processed).  This avoids
//!   re-prompting the portal dialog on every toggle.
//! * The original starts the worker at launch when the persisted switch was
//!   on; this GUI always starts **Desligado** and the portal handshake runs
//!   on the first Liga press (the GUI stays responsive while the dialog is
//!   pending).
//! * Enter/Space also toggle the switch (keyboard accessibility + testable
//!   with the uinput `synkey` helper).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use tokio::sync::mpsc;
use tracing::{error, info};

use crate::capture::{self, Monitor};
use crate::config::Store;
use crate::device::connect::{DeviceRegistrar, DeviceRegistry};
use crate::device::{DeviceEntry, DeviceObject};
use crate::sync::{SyncEngine, SyncRunner};

// ---------------------------------------------------------------------------
// shared state
// ---------------------------------------------------------------------------

/// Command sent by the GUI to the runtime task.
pub enum GuiCmd {
    /// Liga (true) / Desliga (false) — the `sendSyncSwitch` analogue.
    SetOn(bool),
}

/// Capture pipeline state shown in the window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum CaptureState {
    /// Not started yet (Desligado, no capture session).
    #[default]
    Idle,
    /// Portal handshake in progress (waiting for the dialog confirmation).
    Starting,
    /// Streaming frames.
    Running,
    /// The last start attempt failed (see [`GuiStatus::last_error`]).
    Failed,
}

/// One monitor row shown in the window.
#[derive(Clone)]
pub struct MonitorInfo {
    pub display_id: String,
    pub primary: bool,
    pub width: i32,
    pub height: i32,
}

/// One device row shown in the window.
#[derive(Clone)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub r#type: String,
}

/// Lock-protected status snapshot (GUI reads, runtime writes).
#[derive(Default, Clone)]
pub struct GuiStatus {
    pub capture_state: CaptureState,
    pub monitors: Vec<MonitorInfo>,
    pub devices: Vec<DeviceInfo>,
    pub last_error: String,
}

/// Everything shared between the GUI thread and the runtime task.
pub struct GuiShared {
    /// Current switch state (Liga = true).  Read by the GUI and by the
    /// sync-runner gate (`crate::sync::SyncRunner`).
    pub on: Arc<AtomicBool>,
    /// Processed-frame counter (sync runner increments; GUI displays).
    pub frames: Arc<AtomicU64>,
    pub status: Arc<Mutex<GuiStatus>>,
    /// NEW (mission priority 6): set by the SIGTERM/Ctrl+C handler to close
    /// the window gracefully (the GUI checks it on every repaint).
    pub quit: Arc<AtomicBool>,
    /// Command channel to the runtime task.
    pub cmd_tx: mpsc::UnboundedSender<GuiCmd>,
}

impl GuiShared {
    /// Returns the shared handle plus the command receiver (the runtime
    /// task owns the receiver).
    pub fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<GuiCmd>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Self {
            on: Arc::new(AtomicBool::new(false)),
            frames: Arc::new(AtomicU64::new(0)),
            status: Arc::new(Mutex::new(GuiStatus::default())),
            quit: Arc::new(AtomicBool::new(false)),
            cmd_tx,
        });
        (shared, cmd_rx)
    }

    /// Send a Liga/Desliga command (ignores a closed channel).
    pub fn send_set_on(&self, on: bool) {
        let _ = self.cmd_tx.send(GuiCmd::SetOn(on));
    }
}

// ---------------------------------------------------------------------------
// the eframe app
// ---------------------------------------------------------------------------

/// The window: one big Liga/Desliga button + status panels.
struct GuiApp {
    shared: Arc<GuiShared>,
}

impl GuiApp {
    fn toggle(&self) {
        let next = !self.shared.on.load(Ordering::Relaxed);
        self.shared.send_set_on(next);
    }
}

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Refresh the status snapshot twice a second without busy work.
        ui.ctx().request_repaint_after(Duration::from_millis(500));

        // NEW (mission priority 6): graceful shutdown request from the
        // SIGTERM/Ctrl+C handler — close the window on the next repaint.
        if self.shared.quit.load(Ordering::Relaxed) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let on = self.shared.on.load(Ordering::Relaxed);
        let status = self.shared.status.lock().unwrap().clone();
        let frames = self.shared.frames.load(Ordering::Relaxed);

        // Enter/Space toggle the switch (also drives the uinput test key).
        if ui
            .ctx()
            .input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space))
        {
            self.toggle();
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                ui.heading("Ambilight — DX Light");
                ui.colored_label(
                    egui::Color32::GRAY,
                    "Robobloq quiklight — port Rust nativo (Wayland)",
                );
                ui.add_space(12.0);

                // ---- state -------------------------------------------------
                let (state_text, state_color) = if on {
                    ("Estado: LIGADO", egui::Color32::from_rgb(70, 190, 110))
                } else {
                    ("Estado: DESLIGADO", egui::Color32::from_rgb(210, 90, 80))
                };
                ui.colored_label(
                    state_color,
                    egui::RichText::new(state_text).size(18.0).strong(),
                );
                ui.add_space(10.0);

                // ---- the Liga/Desliga button --------------------------------
                let (label, color) = if on {
                    ("Desligar", egui::Color32::from_rgb(190, 70, 60))
                } else {
                    ("Ligar", egui::Color32::from_rgb(60, 160, 95))
                };
                let button = egui::Button::new(
                    egui::RichText::new(label)
                        .size(26.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(color)
                .corner_radius(10.0)
                .min_size(egui::Vec2::new(240.0, 64.0));
                if ui.add_sized(egui::Vec2::new(240.0, 64.0), button).clicked() {
                    self.toggle();
                }
                ui.colored_label(egui::Color32::GRAY, "Enter ou Espaço também alternam");
                ui.add_space(8.0);

                // ---- capture status ----------------------------------------
                let capture_text = match status.capture_state {
                    CaptureState::Idle => "Captura: inativa",
                    CaptureState::Starting => "Captura: aguardando confirmação do portal…",
                    CaptureState::Running => "Captura: ativa",
                    CaptureState::Failed => "Captura: erro",
                };
                ui.label(capture_text);
                if !status.last_error.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(220, 140, 80), &status.last_error);
                }
                ui.label(format!("Quadros sincronizados: {frames}"));

                ui.add_space(8.0);
                ui.separator();

                // ---- monitors ----------------------------------------------
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.strong("Monitores");
                        egui::ScrollArea::vertical()
                            .max_height(90.0)
                            .show(ui, |ui| {
                                if status.monitors.is_empty() {
                                    ui.colored_label(egui::Color32::GRAY, "(nenhum)");
                                }
                                for m in &status.monitors {
                                    let star = if m.primary { "*" } else { " " };
                                    ui.label(format!(
                                        "{star} {}  {}x{}",
                                        m.display_id, m.width, m.height
                                    ));
                                }
                            });
                    });

                    ui.separator();

                    ui.vertical(|ui| {
                        ui.strong("Dispositivos");
                        egui::ScrollArea::vertical()
                            .max_height(90.0)
                            .show(ui, |ui| {
                                if status.devices.is_empty() {
                                    ui.colored_label(egui::Color32::GRAY, "(nenhum)");
                                }
                                for d in &status.devices {
                                    let name = if d.name.is_empty() {
                                        d.r#type.clone()
                                    } else {
                                        format!("{} ({})", d.name, d.r#type)
                                    };
                                    ui.label(format!("{} — {}", d.id, name));
                                    if d.id == "040404" {
                                        // Faithful fallback id (module 51545):
                                        // the device answered with the default
                                        // buffer, i.e. hidraw is unreadable —
                                        // almost always the `input` group /
                                        // udev permission issue.
                                        ui.colored_label(
                                            egui::Color32::from_rgb(220, 140, 80),
                                            "⚠ 040404: dispositivo não lido — permissoes?",
                                        );
                                        ui.colored_label(
                                            egui::Color32::from_rgb(220, 140, 80),
                                            "  sudo usermod -aG input $USER (eça o login)",
                                        );
                                    }
                                }
                            });
                    });
                });

                ui.add_space(6.0);
                ui.separator();
                ui.colored_label(
                    egui::Color32::GRAY,
                    "Ligar inicia a captura (o portal pode pedir confirmação).",
                );
            });
        });
    }
}

/// Open the window (blocks until it closes).  Call from the main thread
/// (winit requires its event loop there).
pub fn launch(shared: Arc<GuiShared>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Ambilight — DX Light")
            .with_inner_size([430.0, 560.0])
            .with_min_inner_size([380.0, 460.0])
            .with_resizable(true),
        ..Default::default()
    };

    eframe::run_native(
        "ambilight-rs",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(GuiApp {
                shared: shared.clone(),
            }))
        }),
    )
}

// ---------------------------------------------------------------------------
// runtime supervisor (background tokio task)
// ---------------------------------------------------------------------------

fn set_capture_state(shared: &GuiShared, state: CaptureState) {
    shared.status.lock().unwrap().capture_state = state;
}

fn set_error(shared: &GuiShared, msg: String) {
    shared.status.lock().unwrap().last_error = msg;
}

fn clear_error(shared: &GuiShared) {
    shared.status.lock().unwrap().last_error.clear();
}

/// Owns the capture session + sync runner and applies the Liga/Desliga
/// switch.  Also refreshes the status snapshot (monitors/devices) every
/// 500 ms.  Runs until the command channel closes (GUI exit).
#[allow(clippy::too_many_arguments)]
pub async fn run(
    shared: Arc<GuiShared>,
    devices: DeviceRegistry,
    registrar: Arc<DeviceRegistrar>,
    entries: Arc<Mutex<Vec<DeviceEntry>>>,
    monitors: Arc<Mutex<Vec<Monitor>>>,
    store: Store,
    mut cmd_rx: mpsc::UnboundedReceiver<GuiCmd>,
) {
    let final_sync_speed_ms: i64 = store.sync_speed as i64 + capture::SYNC_INTERVAL_MS;
    // Whether the capture session has been started (first Liga).  The session
    // itself is consumed by the persistent SyncRunner task (it owns the frame
    // channel); this flag only prevents a portal re-prompt on later Liga presses.
    let mut capture_started = false;
    let mut on = false;
    let mut ticker = tokio::time::interval(Duration::from_millis(500));

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some(GuiCmd::SetOn(target)) = cmd else {
                    // Channel closed (GUI exited) — or a future command variant.
                    break;
                };
                if target == on {
                    continue;
                }

                if target {
                    // ---- Liga ------------------------------------------------
                    if !capture_started {
                        set_capture_state(&shared, CaptureState::Starting);
                        info!("GUI: Liga — iniciando captura (portal)");
                        match capture::start(final_sync_speed_ms).await {
                            Ok(s) => {
                                *monitors.lock().unwrap() = s.monitors.lock().unwrap().clone();
                                // Devices were registered before this capture
                                // session existed, so their display_id resolved
                                // to "" (no monitors at registration time).  Now
                                // that the monitor list is known, re-resolve them
                                // (saved override, else primary) — restoring the
                                // original app's state.  Without this the sync
                                // engine's per-frame monitor filter is empty and
                                // every frame fails with "no primary monitor".
                                registrar.refresh_display_ids();
                                // Move the frame channel out of the session and
                                // hand it to a persistent SyncRunner gated by
                                // `shared.on` (Liga = process frames, Desliga =
                                // drop them).  The PipeWire thread keeps its own
                                // clones (monitors, frame_tx, portal keepalive),
                                // so the capture outlives this destructure.
                                let frame_rx = s.frame_rx;
                                let engine = SyncEngine::new(devices.clone(), store);
                                let breaking = Arc::new(AtomicBool::new(false));
                                let mut runner = SyncRunner::new(
                                    engine,
                                    entries.clone(),
                                    monitors.clone(),
                                    breaking,
                                    shared.on.clone(),
                                    shared.frames.clone(),
                                );
                                tokio::spawn(async move {
                                    runner.run(frame_rx).await;
                                });
                                capture_started = true;
                            }
                            Err(e) => {
                                error!(error = %format!("{e:#}"), "GUI: captura falhou");
                                set_capture_state(&shared, CaptureState::Failed);
                                set_error(&shared, format!("Falha na captura: {e:#}"));
                                continue; // stays Desligado; next Liga retries
                            }
                        }
                    }

                    // turnOn device side (faithful `g.turnOnGroup`): BLE/dongle
                    // and keyboard devices get setSyncScreenStatus(1); the HID
                    // light is a noop (its colors come from the sync engine).
                    let objs: Vec<Arc<DeviceObject>> = devices.lock().unwrap().clone();
                    for d in &objs {
                        d.set_sync_screen_status(true).await;
                    }

                    on = true;
                    shared.on.store(true, Ordering::Relaxed);
                    set_capture_state(&shared, CaptureState::Running);
                    clear_error(&shared);
                    info!("GUI: LIGADO");
                } else {
                    // ---- Desliga ---------------------------------------------
                    on = false;
                    shared.on.store(false, Ordering::Relaxed);

                    // turnOff device side: BLE/dongle setSyncScreenStatus(0)
                    // (faithful `g.turnOffGroup`); HID/serial lights get
                    // turnOffLight() (the quit-path `Be()` -> turnOffLights
                    // analogue) so the light visibly powers down.
                    let objs: Vec<Arc<DeviceObject>> = devices.lock().unwrap().clone();
                    for d in &objs {
                        match &**d {
                            DeviceObject::Hid(h) => {
                                let _ = h.turn_off_light().await;
                            }
                            DeviceObject::Serial(_) => {}
                            DeviceObject::Ble(_) | DeviceObject::Dongle(_) => {
                                d.set_sync_screen_status(false).await;
                            }
                        }
                    }

                    if capture_started {
                        // Keep the PipeWire session alive (documented
                        // deviation); frames are dropped by the runner gate.
                        set_capture_state(&shared, CaptureState::Running);
                    }
                    info!("GUI: DESLIGADO");
                }
            }

            _ = ticker.tick() => {
                // Refresh the status snapshot (monitors + devices).
                let mons: Vec<MonitorInfo> = monitors
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|m| MonitorInfo {
                        display_id: m.display_id.clone(),
                        primary: m.is_primary,
                        width: m.width,
                        height: m.height,
                    })
                    .collect();
                let devs: Vec<DeviceInfo> = entries
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|e| DeviceInfo {
                        id: e.id.clone(),
                        name: e.name.clone(),
                        r#type: e.r#type.clone(),
                    })
                    .collect();
                {
                    let mut st = shared.status.lock().unwrap();
                    st.monitors = mons;
                    st.devices = devs;
                }
            }
        }
    }
}
