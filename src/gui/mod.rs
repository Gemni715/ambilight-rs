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
//!   pending) — EXCEPT under `--auto-on` (the systemd --user service), where
//!   the switch is pressed at launch so the screen sharing starts
//!   automatically at login while the window stays hidden in the tray.
//! * Enter/Space also toggle the switch (keyboard accessibility + testable
//!   with the uinput `synkey` helper).
//!
//! # Tray start (mission: start minimized in the tray)
//!
//! On launch the process goes straight to the hidden/tray state: the
//! window is NOT opened (the switch starts Desligado / OFF and the capture
//! does not start until the first Liga).  A system-tray icon (pure-Rust
//! SNI/ksni over D-Bus — no GTK, no XWayland) is created OUTSIDE eframe
//! in `run_gui` and held there, so it survives the window close/recreation.
//! Right-clicking it shows a context menu with "Versão X" (informational,
//! disabled — v0.2.12 version system), "Ligar/Desligar" (toggles
//! the switch without opening the window), "Abrir a interface" (re-runs
//! eframe; eframe reuses its thread-local event loop, so re-opening is
//! supported), "Verificar atualização" (runs the GitHub update check and
//! opens the window to show the result — v0.2.12) and "Fechar tudo"
//! (shuts the whole app down).  A left-click
//! also re-opens the window.  Pressing the window's X closes it for real
//! (eframe's `run()` returns); the process stays alive and keeps the
//! capture/sync pipeline running.  While the window is visible,
//! [`poll_tray_action`] is drained from [`GuiApp::ui`] instead.
//!
//! Fallback: with no StatusNotifier host, the window opens immediately
//! (the old behaviour: closing the window exits the app).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use tokio::sync::mpsc;
use tracing::{error, info};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};

use crate::capture::{self, Monitor};
use crate::config::Store;
use crate::device::connect::{DeviceRegistrar, DeviceRegistry};
use crate::device::{DeviceEntry, DeviceObject};
use crate::sync::{SyncEngine, SyncRunner};

// ---------------------------------------------------------------------------
// shared state
// ---------------------------------------------------------------------------

/// Command sent by the GUI to the runtime task.
#[derive(Debug)]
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
    /// Latest update-check result (v0.2.12: version system).  `None` until
    /// the first check completes — automatically at startup (+3 s, in the
    /// supervisor) or manually via the GUI button / tray menu.  The GUI
    /// renders it verbatim (see [`crate::version::UpdateCheck`]).
    pub update: Option<crate::version::UpdateCheck>,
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
    /// Update-check request (v0.2.12): set by the GUI button or the tray
    /// menu ("Verificar atualização"); the GUI consumes it on its next
    /// repaint and runs the check on a worker thread.
    pub check_update: Arc<AtomicBool>,
    /// True while an update check is running — the GUI button is disabled
    /// and the request flag is not consumed again until the check lands.
    pub checking: Arc<AtomicBool>,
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
            check_update: Arc::new(AtomicBool::new(false)),
            checking: Arc::new(AtomicBool::new(false)),
            cmd_tx,
        });
        (shared, cmd_rx)
    }

    /// Send a Liga/Desliga command (ignores a closed channel).
    pub fn send_set_on(&self, on: bool) {
        let _ = self.cmd_tx.send(GuiCmd::SetOn(on));
    }

    /// Toggle the Liga/Desliga switch: flip `on` and send the command.
    /// Used by the GUI button, the Enter/Space key and the tray menu
    /// ("Ligar/Desligar") — all three drive the same switch.
    pub fn toggle(&self) {
        let next = !self.on.load(Ordering::Relaxed);
        self.send_set_on(next);
    }
}

// ---------------------------------------------------------------------------
// system tray — close-to-tray on X (mission: minimize-to-tray)
// ---------------------------------------------------------------------------

/// Stable ids of the tray context-menu items (compared in [`poll_tray_action`]).
const MENU_ID_TOGGLE: &str = "ligar_desliga";
const MENU_ID_OPEN: &str = "abrir";
const MENU_ID_QUIT: &str = "fechar_tudo";
/// Informational version line (v0.2.12: "see the version" system) —
/// DISABLED (gray), clicking it does nothing.
const MENU_ID_VERSION: &str = "versao";
/// Runs an update check and opens the window to show the result (v0.2.12).
const MENU_ID_CHECK_UPDATE: &str = "verificar_atualizacao";

/// Side length of the procedurally generated tray icon (RGBA).
const TRAY_ICON_SIZE: u32 = 64;

/// What the user requested through the tray icon or its context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrayAction {
    /// No tray event pending.
    #[default]
    None,
    /// Toggle the Liga/Desliga switch (flip `on`, send `SetOn`).
    Toggle,
    /// Open (or re-open) the GUI window.
    Open,
    /// Quit the whole application (lights off + disconnect + exit).
    QuitAll,
    /// Run an update check (v0.2.12) — the consumer opens the window so
    /// the result is visible.
    CheckUpdate,
}

/// Drain the process-global tray channels and report the requested action.
///
/// Called from [`GuiApp::ui`] while the window is visible and from the
/// hidden wait-loop in `run_gui` while it is closed.  Only one consumer is
/// active at a time (the GUI polls while visible, `run_gui` polls while
/// hidden), so there is no contention.  Both channels are backed by static
/// senders, so `try_recv` only ever yields `Empty` — the `while let Ok`
/// loops terminate on the first empty drain.
pub fn poll_tray_action() -> TrayAction {
    let mut action = TrayAction::None;

    // Context-menu items (stable ids).  "Fechar tudo" wins over anything
    // else received in the same batch.
    while let Ok(ev) = MenuEvent::receiver().try_recv() {
        if ev.id == MENU_ID_QUIT {
            return TrayAction::QuitAll;
        }
        if ev.id == MENU_ID_OPEN {
            action = TrayAction::Open;
        }
        if ev.id == MENU_ID_TOGGLE {
            action = TrayAction::Toggle;
        }
        if ev.id == MENU_ID_CHECK_UPDATE {
            action = TrayAction::CheckUpdate;
        }
        // MENU_ID_VERSION is disabled (no events expected); ignore if any.
    }

    // Tray-icon clicks.  The ksni backend maps left-click -> Activate and
    // middle-click -> SecondaryActivate, both delivered as `Click` events.
    // Right-click is handled natively by the StatusNotifier host: it shows
    // the context menu (whose items arrive as `MenuEvent`s above).
    while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
        if let TrayIconEvent::Click { button, .. } = ev {
            if button == MouseButton::Left || button == MouseButton::Middle {
                action = TrayAction::Open;
            }
        }
    }

    action
}

/// Tray context-menu entries: `(id, label, enabled)`.
///
/// The FIRST entry is the informational version line (v0.2.12: "see the
/// version" system) — disabled (gray) so clicking it does nothing; the
/// version is still readable at a glance from the tray.  The rest are the
/// interactive items.  Kept as a pure function so the menu contents are
/// unit-testable without a D-Bus session.
fn tray_menu_items() -> Vec<(&'static str, String, bool)> {
    vec![
        (
            MENU_ID_VERSION,
            format!("Versão {}", crate::version::current()),
            false,
        ),
        (MENU_ID_TOGGLE, "Ligar/Desligar".to_string(), true),
        (MENU_ID_OPEN, "Abrir a interface".to_string(), true),
        (
            MENU_ID_CHECK_UPDATE,
            "Verificar atualização".to_string(),
            true,
        ),
        (MENU_ID_QUIT, "Fechar tudo".to_string(), true),
    ]
}

/// Create the tray icon with its context menu.  Returns `None` when no
/// StatusNotifier host is available (the caller then falls back to the old
/// behaviour: closing the window exits the app).  The returned icon must be
/// held for as long as the tray should exist — `TrayIcon::drop` removes it.
pub fn create_tray() -> Option<tray_icon::TrayIcon> {
    let icon = match Icon::from_rgba(tray_icon_rgba(), TRAY_ICON_SIZE, TRAY_ICON_SIZE) {
        Ok(i) => i,
        Err(e) => {
            error!(error = %e, "tray: invalid icon data");
            return None;
        }
    };

    let menu = Menu::new();
    for (id, label, enabled) in tray_menu_items() {
        if let Err(e) = menu.append(&MenuItem::with_id(id, label, enabled, None)) {
            error!(error = %e, "tray: menu append failed");
        }
    }

    match TrayIconBuilder::new()
        .with_icon(icon)
        .with_tooltip("Ambilight — DX Light")
        .with_title("Ambilight — DX Light")
        .with_menu(Box::new(menu))
        .build()
    {
        Ok(tray) => {
            info!("tray icon registered (StatusNotifier)");
            Some(tray)
        }
        Err(e) => {
            error!(error = %e, "tray: could not register icon");
            None
        }
    }
}

/// Create the tray icon, retrying while no StatusNotifier host is available.
///
/// On a slow boot the panel (and its StatusNotifierWatcher) may register a
/// few seconds AFTER the service starts; a single [`create_tray`] attempt
/// would then fall back to the visible-window behaviour even though the tray
/// appears moments later.  This retries every 250 ms until `max_wait` elapses
/// (v0.2.11, mission priorities 6/8: reliable background autostart).  Returns
/// `None` only when the host never appears within the wait.
pub async fn create_tray_with_retry(max_wait: Duration) -> Option<tray_icon::TrayIcon> {
    let deadline = std::time::Instant::now() + max_wait;
    let mut attempt = 0u32;
    loop {
        match create_tray() {
            Some(tray) => {
                if attempt > 0 {
                    info!("tray icon registered after {} attempt(s)", attempt + 1);
                }
                return Some(tray);
            }
            None => {
                if std::time::Instant::now() >= deadline {
                    return None;
                }
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
}

/// Procedurally generate the tray icon RGBA buffer: a dark rounded tile
/// with a gradient ambilight border (mirrors `packaging/ambilight-rs.svg`).
/// Generated in-code because `Icon::from_path` is Windows-only and the
/// tray-icon crate pulls in no image decoder.
fn tray_icon_rgba() -> Vec<u8> {
    let s = TRAY_ICON_SIZE as i32;
    let inset = s / 6; // border-ring thickness
    let mut rgba = vec![0u8; (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize];

    for y in 0..s {
        for x in 0..s {
            if !rounded_rect_contains(x, y, s, s, s / 5) {
                continue; // transparent corner
            }
            let inner = rounded_rect_contains(
                x - inset,
                y - inset,
                s - 2 * inset,
                s - 2 * inset,
                (s - 2 * inset) / 6,
            );
            let t = (x + y) as f64 / (2.0 * s as f64);
            let (r, g, b) = gradient(t);
            let (r, g, b) = if inner {
                // Dark screen with a faint gradient tint (like the SVG).
                blend((20, 21, 28), (r, g, b), 0.22)
            } else {
                (r, g, b)
            };
            let i = ((y * s + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    rgba
}

/// Rounded-rectangle containment test (used for the tile and the screen).
fn rounded_rect_contains(x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    let dx = (x - w / 2).abs() - (w / 2 - r);
    let dy = (y - h / 2).abs() - (h / 2 - r);
    if dx <= 0 && dy <= 0 {
        return true;
    }
    let ex = dx.max(0) as f64;
    let ey = dy.max(0) as f64;
    ex * ex + ey * ey <= (r * r) as f64
}

/// Three-stop diagonal gradient matching the app icon:
/// `#ff3b6b` -> `#7c4dff` -> `#00e5ff`.
fn gradient(t: f64) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let (r1, g1, b1, r2, g2, b2, u) = if t < 0.5 {
        (255, 59, 107, 124, 77, 255, t * 2.0)
    } else {
        (124, 77, 255, 0, 229, 255, (t - 0.5) * 2.0)
    };
    (lerp(r1, r2, u), lerp(g1, g2, u), lerp(b1, b2, u))
}

fn lerp(a: u8, b: u8, t: f64) -> u8 {
    (a as f64 + (b as f64 - a as f64) * t).round() as u8
}

fn blend(a: (u8, u8, u8), b: (u8, u8, u8), t: f64) -> (u8, u8, u8) {
    (lerp(a.0, b.0, t), lerp(a.1, b.1, t), lerp(a.2, b.2, t))
}

// ---------------------------------------------------------------------------
// the eframe app
// ---------------------------------------------------------------------------

/// The window: one big Liga/Desliga button + status panels.
struct GuiApp {
    shared: Arc<GuiShared>,
    /// Test hook (`AMBILIGHT_TEST_CLOSE_MS`): simulated X-close after this
    /// delay — closes the window WITHOUT setting `quit`, i.e. exactly the
    /// close-to-tray path.  Used by the live smoke test to drive the
    /// hidden->reopen cycle without a mouse click.  `None` = off.
    test_close_after: Option<Duration>,
    /// Wall-clock time this app instance was created (for the test hook).
    start: std::time::Instant,
}

impl GuiApp {
    fn toggle(&self) {
        self.shared.toggle();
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

        // Tray events while the window is visible: "Fechar tudo" quits the
        // whole app (the next repaint sends Close).  "Ligar/Desligar" toggles
        // the switch.  "Abrir"/clicks are no-ops while visible — Wayland
        // cannot re-focus an existing surface, and the window is already on
        // screen.
        match poll_tray_action() {
            TrayAction::QuitAll => self.shared.quit.store(true, Ordering::Relaxed),
            TrayAction::Toggle => self.shared.toggle(),
            TrayAction::CheckUpdate => self.shared.check_update.store(true, Ordering::Relaxed),
            _ => {}
        }

        // Update-check request (v0.2.12): from the GUI button OR the tray
        // menu.  Runs on a worker thread (curl waits up to 10 s — the UI
        // must not block); the result lands in the shared status and is
        // rendered below.  `checking` prevents overlapping requests.
        if self.shared.check_update.swap(false, Ordering::Relaxed)
            && !self.shared.checking.load(Ordering::Relaxed)
        {
            self.shared.checking.store(true, Ordering::Relaxed);
            let status = self.shared.status.clone();
            let checking = self.shared.checking.clone();
            crate::version::spawn_check(move |res| {
                status.lock().unwrap().update = Some(res);
                checking.store(false, Ordering::Relaxed);
            });
        }

        // Test hook: simulated X-close (close-to-tray, no `quit`) after the
        // configured delay.  Sending Close repeatedly is idempotent — eframe
        // closes the window on the first one it processes.
        if let Some(after) = self.test_close_after {
            if self.start.elapsed() >= after {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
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
                // Version line (v0.2.12: version system — also in the tray
                // menu and the CLI `--version`).
                ui.colored_label(
                    egui::Color32::GRAY,
                    format!("Versão {}", crate::version::current()),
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
                                            "  sudo usermod -aG input $USER (depois refaça o login)",
                                        );
                                    }
                                }
                            });
                    });
                });

                // ---- version / update check (v0.2.12) ----------------------
                ui.add_space(6.0);
                ui.separator();
                let checking = self.shared.checking.load(Ordering::Relaxed);
                let button_label = if checking { "Verificando…" } else { "Verificar atualizações" };
                if ui
                    .add_enabled(!checking, egui::Button::new(button_label))
                    .clicked()
                {
                    self.shared.check_update.store(true, Ordering::Relaxed);
                }
                match status.update.as_ref() {
                    Some(crate::version::UpdateCheck::UpToDate { current }) => {
                        ui.colored_label(
                            egui::Color32::from_rgb(70, 190, 110),
                            format!("✓ Versão mais recente ({current})"),
                        );
                    }
                    Some(crate::version::UpdateCheck::Available { current, latest }) => {
                        ui.colored_label(
                            egui::Color32::from_rgb(230, 170, 60),
                            format!("⬆ Nova versão disponível: {latest} (instalada: {current})"),
                        );
                        ui.colored_label(
                            egui::Color32::GRAY,
                            format!("github.com/{}/releases", crate::version::REPO),
                        );
                    }
                    Some(crate::version::UpdateCheck::Unavailable { reason }) => {
                        ui.colored_label(
                            egui::Color32::GRAY,
                            format!("Verificação indisponível: {reason}"),
                        );
                    }
                    None => {}
                }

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
/// (winit requires its event loop there).  Safe to call again after it
/// returns — eframe reuses its thread-local event loop.
pub fn launch(shared: Arc<GuiShared>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Ambilight — DX Light")
            .with_inner_size([430.0, 560.0])
            .with_min_inner_size([380.0, 460.0])
            .with_resizable(true),
        ..Default::default()
    };

    // Test hook (see `GuiApp::test_close_after`).
    let test_close_after = std::env::var("AMBILIGHT_TEST_CLOSE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis);

    eframe::run_native(
        "ambilight-rs",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(GuiApp {
                shared: shared.clone(),
                test_close_after,
                start: std::time::Instant::now(),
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

    // Version auto-check (v0.2.12, mission priority 7): once, 3 s after
    // startup, on a blocking-pool thread (the check runs `curl`, up to
    // 10 s).  The result lands in the shared status — the GUI renders it
    // (a newer release shows "⬆ Nova versão disponível" without the user
    // having to click anything).  Never blocks the supervisor loop; on
    // shutdown the task is dropped with the runtime.
    {
        let shared = shared.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let status = shared.status.clone();
            if let Ok(res) = tokio::task::spawn_blocking(crate::version::check_now).await {
                status.lock().unwrap().update = Some(res);
            }
        });
    }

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
                        // The shared switch gates the PipeWire thread too:
                        // while Desligado the capture skips all pixel work
                        // (v0.2.11 efficiency).
                        match capture::start(final_sync_speed_ms, shared.on.clone()).await {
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

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_shared_starts_off_and_delivers_set_on() {
        // Regression guard for `--auto-on` (the systemd service presses the
        // switch at launch): the shared switch starts OFF and `send_set_on`
        // delivers the command the runtime task turns into a Liga.
        let (shared, mut rx) = GuiShared::new();
        assert!(!shared.on.load(Ordering::Relaxed), "switch must start OFF");
        shared.send_set_on(true);
        match rx.try_recv() {
            Ok(GuiCmd::SetOn(true)) => {}
            other => panic!("expected SetOn(true), got {other:?}"),
        }
    }

    #[test]
    fn gui_shared_toggle_sends_flipped_target() {
        // `toggle()` flips `on` and sends SetOn(next); the runtime task is the
        // one that stores the new state into `shared.on` — simulate it here.
        let (shared, mut rx) = GuiShared::new();
        shared.toggle(); // on=false -> sends SetOn(true)
        match rx.try_recv() {
            Ok(GuiCmd::SetOn(true)) => {}
            other => panic!("expected SetOn(true), got {other:?}"),
        }
        shared.on.store(true, Ordering::Relaxed); // runtime applied Liga
        shared.toggle(); // on=true -> sends SetOn(false)
        match rx.try_recv() {
            Ok(GuiCmd::SetOn(false)) => {}
            other => panic!("expected SetOn(false), got {other:?}"),
        }
    }

    #[test]
    fn gui_shared_update_check_defaults() {
        // v0.2.12: the update-check state starts idle/empty.
        let (shared, _rx) = GuiShared::new();
        assert!(!shared.check_update.load(Ordering::Relaxed));
        assert!(!shared.checking.load(Ordering::Relaxed));
        assert!(shared.status.lock().unwrap().update.is_none());
    }

    #[test]
    fn tray_menu_has_disabled_version_and_check_update() {
        // v0.2.12 version system: the tray menu carries an informational
        // version line (disabled — clicking does nothing) plus an active
        // "Verificar atualização" item, and keeps the original items.
        let items = tray_menu_items();
        let version = items
            .iter()
            .find(|(id, _, _)| *id == MENU_ID_VERSION)
            .expect("menu must have a version item");
        assert!(
            !version.2,
            "the version item must be informational (disabled)"
        );
        assert!(
            version.1.contains(crate::version::current()),
            "version label must contain the current version: {}",
            version.1
        );
        assert!(
            items
                .iter()
                .any(|(id, _, enabled)| *id == MENU_ID_CHECK_UPDATE && *enabled),
            "menu must have an enabled check-update item"
        );
        for id in [MENU_ID_TOGGLE, MENU_ID_OPEN, MENU_ID_QUIT] {
            assert!(
                items.iter().any(|(i, _, _)| *i == id),
                "missing original item {id}"
            );
        }
    }

    #[test]
    fn rounded_rect_contains_center_and_edges_inside_corners_outside() {
        let w = 64;
        let h = 64;
        let r = 13;
        // Center and edge midpoints are inside.
        assert!(rounded_rect_contains(32, 32, w, h, r));
        assert!(rounded_rect_contains(0, 32, w, h, r));
        assert!(rounded_rect_contains(63, 32, w, h, r));
        assert!(rounded_rect_contains(32, 0, w, h, r));
        assert!(rounded_rect_contains(32, 63, w, h, r));
        // Extreme corners are outside (rounded away).
        assert!(!rounded_rect_contains(0, 0, w, h, r));
        assert!(!rounded_rect_contains(63, 0, w, h, r));
        assert!(!rounded_rect_contains(0, 63, w, h, r));
        assert!(!rounded_rect_contains(63, 63, w, h, r));
        // Just outside the box (past the corner arc, which is inclusive).
        assert!(!rounded_rect_contains(-1, 32, w, h, r));
        assert!(!rounded_rect_contains(65, 32, w, h, r));
        assert!(!rounded_rect_contains(32, -1, w, h, r));
        assert!(!rounded_rect_contains(32, 65, w, h, r));
    }

    #[test]
    fn gradient_endpoints_match_app_icon_stops() {
        // t = 0 -> #ff3b6b
        let (r, g, b) = gradient(0.0);
        assert_eq!((r, g, b), (255, 59, 107));
        // t = 0.5 -> #7c4dff
        let (r, g, b) = gradient(0.5);
        assert_eq!((r, g, b), (124, 77, 255));
        // t = 1 -> #00e5ff
        let (r, g, b) = gradient(1.0);
        assert_eq!((r, g, b), (0, 229, 255));
        // Midpoints are interpolations (strictly between the stops).
        let (r, ..) = gradient(0.25);
        assert!(r > 124 && r < 255);
        let (r, ..) = gradient(0.75);
        assert!(r > 0 && r < 124);
        // Out-of-range t is clamped, never panics.
        assert_eq!(gradient(-1.0), (255, 59, 107));
        assert_eq!(gradient(2.0), (0, 229, 255));
    }

    #[test]
    fn tray_icon_rgba_has_correct_shape_and_transparent_corners() {
        let rgba = tray_icon_rgba();
        let n = TRAY_ICON_SIZE as usize;
        assert_eq!(rgba.len(), n * n * 4);

        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * n + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };

        // Extreme corners are transparent (rounded tile).
        for &(cx, cy) in &[(0, 0), (n - 1, 0), (0, n - 1), (n - 1, n - 1)] {
            assert_eq!(px(cx, cy)[3], 0, "corner ({cx},{cy}) must be transparent");
        }

        // Center pixel is opaque and dark (the "screen").
        let c = px(n / 2, n / 2);
        assert_eq!(c[3], 255);
        assert!(
            c[0] < 80 && c[1] < 80 && c[2] < 90,
            "center must be dark: {c:?}"
        );

        // Border-ring pixels are opaque and vivid (gradient, not near-black).
        let edge = px(2, n / 2);
        assert_eq!(edge[3], 255);
        let vivid = edge[0].max(edge[1]) as i32 + edge[2] as i32;
        assert!(vivid > 200, "border pixel must be colorful: {edge:?}");
    }

    #[test]
    fn lerp_and_blend_interpolate() {
        assert_eq!(lerp(0, 100, 0.0), 0);
        assert_eq!(lerp(0, 100, 1.0), 100);
        assert_eq!(lerp(0, 100, 0.5), 50);
        assert_eq!(blend((0, 0, 0), (100, 200, 50), 0.5), (50, 100, 25));
    }
}
