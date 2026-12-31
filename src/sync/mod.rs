//! Sync engine — faithful port of module 90337 (`setSyncScreen` = `T`, plus the
//! helpers `O`, `R`, `P`, `k`, `A`).
//!
//! # Architecture
//!
//! The original `De()` (index.js) creates a worker ONCE with a persistent
//! frame queue `e` and ring map `t`; the worker's message handler captures the
//! FIRST call's queue/ring/monitors and passes the CURRENT `Le` (device
//! entries) plus each new frame `r` into `T(e, Le, r, c, o)`.  `T` is async and
//! NOT awaited.
//!
//! This port runs the sync loop in-process (no worker).  [`SyncEngine`] owns the
//! persistent ring map (keyed by uuid), the adaptive smoother state and a shared
//! device registry; its [`SyncEngine::process_frame`] is the port of `T`,
//! extended with the NEW mission pipeline stages (narrow-border sampling,
//! perceptual enhancement, adaptive temporal smoothing — all config-selected,
//! faithful path preserved).  [`SyncRunner`] reproduces the `De()` message
//! handler with a latest-wins queue (stale backlog frames are dropped; the
//! newest frame is always processed — mission priority 2).
//!
//! # Documented deviations
//!
//! * The original captures the monitor list `c` ONCE (at `De()` time); this port
//!   recomputes the per-frame monitor filter (more robust across hotplug; same
//!   numeric result in the common case).
//! * `T` throws on catalog/self-entry/monitor misses; the original lets the
//!   unhandled rejection crash the frame, this port returns `Err` and the caller
//!   logs and continues (per-frame catch).
//! * The `A` ring stores `Vec<Color>` by value (JS shares object references);
//!   wire-equivalent.
//! * `avgScreenColor` with zero qualifying pixels yields NaN in JS; modelled as
//!   0 (downstream-equivalent for `customSingleColor`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::sleep;
use tracing::{info, warn};

use crate::capture::{Frame, Monitor, SAMPLING_RATE};
use crate::catalog::{self, MonitorSize};
use crate::color::border::border_grid_colors;
use crate::color::enhance::Enhancer;
use crate::color::grid::get_cols_and_rows;
use crate::color::layout::{BackSideMonitor, Layout};
use crate::color::lowlight::{low_light_for_sync, remove_black_edges};
use crate::color::sampling::{
    around_avg_colors, around_center_colors, center_avg_colors, center_center_colors,
};
use crate::color::sync::ring_average;
use crate::color::temporal::AdaptiveSmoother;
use crate::color::{batch_color_calibration, convert_to_black, Color};
use crate::config::{Store, TemporalMode};
use crate::device::connect::DeviceRegistry;
use crate::device::{DeviceEntry, DeviceObject, INDICES_TO_REMOVE};
use crate::semver::compare;

// ---------------------------------------------------------------------------
// helpers shared with the frame extraction
// ---------------------------------------------------------------------------

/// Extract RGB triples from a frame byte buffer (`z[e], z[e+1], z[e+2]`).
///
/// Frames emitted by the capture module are always complete RGB triples, so the
/// `unwrap_or(&0)` fallbacks are never hit in practice (they model the JS
/// `undefined` reads on a malformed trailing partial triple).
fn frame_to_colors(z: &[u8]) -> Vec<Color> {
    let mut out = Vec::with_capacity(z.len() / 3);
    let mut e = 0usize;
    while e < z.len() {
        let red = *z.get(e).unwrap_or(&0) as i32;
        let green = *z.get(e + 1).unwrap_or(&0) as i32;
        let blue = *z.get(e + 2).unwrap_or(&0) as i32;
        out.push(Color::Rgb2 { red, green, blue });
        e += 3;
    }
    out
}

// ---------------------------------------------------------------------------
// SyncEngine — the `T` port
// ---------------------------------------------------------------------------

/// Owns the persistent ring map + the shared device registry + the store flags.
/// `process_frame` is the exact port of module 90337 `T(e,t,r,n,i)`, extended
/// with the NEW mission pipeline stages (narrow-border sampling, perceptual
/// enhancement, adaptive temporal smoothing) selected by [`Store`].
pub struct SyncEngine {
    /// Persistent ring map, uuid-keyed (`t` / `$e`'s sibling in `De()`).
    ring_map: HashMap<String, Vec<Vec<Color>>>,
    /// The shared device-object registry (`$.devices` of 96439).
    devices: DeviceRegistry,
    store: Store,
    /// NEW (priority 1): perceptual enhancement stage.  `None` when disabled
    /// via `[enhance] enabled = false`.
    enhancer: Option<Enhancer>,
    /// NEW (priority 3): adaptive temporal smoother.  Persistent state keyed
    /// by device uuid (same lifecycle as the ring map).
    smoother: AdaptiveSmoother,
}

impl SyncEngine {
    pub fn new(devices: DeviceRegistry, store: Store) -> Self {
        let enhancer = if store.enhance_enabled {
            Some(Enhancer::from_store(
                store.enhance_saturation,
                store.enhance_gamma,
                store.enhance_dark_lift,
                store.enhance_adaptive,
            ))
        } else {
            None
        };
        let smoother = AdaptiveSmoother::new(
            store.temporal_base,
            store.temporal_fast,
            store.temporal_threshold,
        );
        Self {
            ring_map: HashMap::new(),
            devices,
            store,
            enhancer,
            smoother,
        }
    }

    /// Exact port of `T(e, t, r, n, i)`:
    ///
    /// * `e` = ring map (owned by this engine, persistent)
    /// * `t` = device entries (`Le`, fresh each frame)
    /// * `r` = frame map `displayId -> RGB bytes`
    /// * `n` = monitors (filtered per frame — documented deviation)
    /// * `i` = sampling rate (= [`SAMPLING_RATE`])
    pub async fn process_frame(
        &mut self,
        entries: &[DeviceEntry],
        frame: &Frame,
        monitors: &[Monitor],
    ) -> Result<(), String> {
        // `const o = t.length; if (!t || 0 === o) return;`
        if entries.is_empty() {
            return Ok(());
        }

        let s = self.store.sync_color != 0; // `v.get("syncColor") ? ... : 0`
        let is_light_compression = self.store.is_light_compression != 0;
        let sync_saturation = self.store.sync_saturation;

        // `a = t.find(e => "dongle" === e.type)` — first dongle entry (may be none).
        let has_dongle = entries.iter().any(|e| e.r#type == "dongle");

        // `c` = hid/serialport entries with isSyncScreen; `l` = ble entries with isSyncScreen.
        let hid_serial: Vec<&DeviceEntry> = entries
            .iter()
            .filter(|e| (e.r#type == "serialport" || e.r#type == "hid") && e.is_sync_screen)
            .collect();
        let ble: Vec<&DeviceEntry> = entries
            .iter()
            .filter(|e| e.r#type == "ble" && e.is_sync_screen)
            .collect();

        // Per-frame monitor filter (documented deviation: the original captures
        // `c` once in `De()`).  `c = n.filter(e => a.includes(String(e.displayId)))`.
        let display_ids: Vec<String> = entries.iter().map(|e| e.display_id.clone()).collect();
        let filt: Vec<&Monitor> = monitors
            .iter()
            .filter(|m| display_ids.contains(&m.display_id))
            .collect();

        // NEW (priority 4): per-frame memo of the full-frame RGB conversion.
        // The faithful sampling path converts `z` (downsampled RGB bytes) to a
        // `Vec<Color>` once per device; when several devices share the same
        // monitor the conversion is identical, so we compute it once per
        // display_id and borrow it.  The border path never touches this memo.
        let mut color_memo: HashMap<String, Vec<Color>> = HashMap::new();

        // ---- HID / SERIAL loop ------------------------------------------------
        for a in hid_serial.iter() {
            // `l = d.find(e => e.id === a.id)` then `const {monitorSizes: u} = l`
            // (throws when the catalog has no entry for the id -> whole frame fails).
            let cat =
                catalog::find(&a.id).ok_or_else(|| format!("catalog miss for id {}", a.id))?;
            let monitor_sizes: Option<HashMap<String, MonitorSize>> = cat.monitor_sizes.clone();

            // `p = t.find(e => e.uuid === a.uuid)` then destructure (throws when
            // undefined -> whole frame fails).
            let p = entries
                .iter()
                .find(|e| e.uuid == a.uuid)
                .ok_or_else(|| format!("self entry miss for uuid {}", a.uuid))?;
            let f = p.id.clone(); // id
            let m = p.display_id.clone(); // displayId
            let v = p.location; // location
            let y = p.lamps_amount; // lampsAmount
            let w = p.installation_method; // installationMethod
            let edge = p.edge_number; // edgeNumber
            let display_size = p.display_size; // displaySize
            let wire_map = p.wire_map.clone(); // wireMap
            let sync_area = p.sync_area; // syncArea
            let sync_mode = p.sync_mode; // syncMode
            let uuid = p.uuid.clone(); // uuid
            let product_type = p.product_type.clone(); // productType

            // `if ("040404" === f) return;` — RETURN from the WHOLE T.
            if f == "040404" {
                return Ok(());
            }

            // `U = m ? n.find(displayId === m) : n.find(isPrimary)`; `U.width`
            // throws when U is undefined (no fallback — faithful).
            let u: &Monitor = if !m.is_empty() {
                *filt
                    .iter()
                    .find(|mm| mm.display_id == m)
                    .ok_or_else(|| format!("monitor displayId {} not found", m))?
            } else {
                *filt
                    .iter()
                    .find(|mm| mm.is_primary)
                    .ok_or_else(|| "no primary monitor".to_string())?
            };

            let width = u.width; // M
            let height = u.height; // F

            // `z = r[U.displayId]` — throws when the frame has no entry.
            let z = frame
                .get(&u.display_id)
                .ok_or_else(|| format!("no frame data for display {}", u.display_id))?;

            // `q = $.devices.find(e => e.path === a.path)`; `if (!q) return;`
            let q: Option<Arc<DeviceObject>> = {
                let devices = self.devices.lock().unwrap();
                devices.iter().find(|d| d.path() == a.path).cloned()
            };
            let Some(q) = q else {
                return Ok(());
            };

            let version = q.version(); // `{version: G} = q`

            // `{cols: V, rows: H} = getColsAndRows(f, y, U, j)`
            let cr = get_cols_and_rows(&f, y, &u.aspect, &product_type);
            let cols = cr.cols; // V
            let rows = cr.rows; // H

            // NEW (priorities 1/4): narrow-border sampling reads the raw RGB
            // triples DIRECTLY — no full-frame `Vec<Color>` conversion (the
            // original allocated ~500 KB/frame for a 1080p downsampled frame).
            // The layout only consumes the grid's BORDER cells, so border cells
            // sample a narrow strip hugging the corresponding screen edge (the
            // physical LED position) and interior cells sample the block centre
            // (what `avgScreenColor` / `removeBlackEdges` need).  It replaces
            // all four sampling functions for the light path.
            //
            // `syncArea != 0` devices and keyboard/mouse product types fall
            // back to the faithful original sampling (their whole-grid
            // semantics differ; documented deviation).
            let use_border = self.store.sampling_border
                && sync_area == 0
                && product_type != "keyboard"
                && product_type != "mouse";

            // `W = s ? centerAvg : centerCenter`; `K = s ? aroundAvg : aroundCenter`;
            // `X = syncArea ? W : K`.
            let x: Vec<Color> = if use_border {
                border_grid_colors(
                    z,
                    width,
                    height,
                    SAMPLING_RATE,
                    cols,
                    rows,
                    self.store.border_strip,
                )
            } else {
                // B (RGB triples) — memoised per display_id (see `color_memo`):
                // devices sharing a monitor reuse the same conversion.
                let b: &[Color] = color_memo
                    .entry(u.display_id.clone())
                    .or_insert_with(|| frame_to_colors(z));
                if sync_area != 0 {
                    if s {
                        center_avg_colors(b, width, height, SAMPLING_RATE, cols, rows)
                    } else {
                        center_center_colors(b, width, height, SAMPLING_RATE, cols, rows)
                    }
                } else if s {
                    around_avg_colors(b, width, height, SAMPLING_RATE, cols, rows)
                        .map_err(|_| "aroundAvg threw on undefined pixel")?
                } else {
                    around_center_colors(b, width, height, SAMPLING_RATE, cols, rows)
                }
            };

            // `Y = batchColorCalibration(p.colorCalibration, X)`.
            let y_colors = batch_color_calibration(&p.color_calibration, &x)
                .map_err(|_| "batchColorCalibration threw on undefined pixel")?;

            // NEW (priority 1): perceptual enhancement AFTER calibration, so
            // the device calibration is applied first and enhancement only
            // boosts vividness/brightness (hue preserved).
            let enhanced: Vec<Color> = match &self.enhancer {
                Some(e) => e.apply(&y_colors),
                None => y_colors,
            };

            // `J = []; 1 === syncMode && (J = A(ring, uuid, Y), J = removeBlackEdges(cols, rows, J))`.
            // Same `syncMode == 1` gate as the original; the smoothing
            // IMPLEMENTATION is selected by `[temporal] mode` (NEW priority 3:
            // adaptive exponential smoothing by default, faithful ring via
            // `"ring"`, none via `"off"`).
            let mut j: Vec<Color> = Vec::new();
            if sync_mode == 1 && self.store.temporal_mode != TemporalMode::Off {
                let smoothed = match self.store.temporal_mode {
                    TemporalMode::Ring => ring_average(&mut self.ring_map, &uuid, enhanced.clone()),
                    _ => self.smoother.smooth(&uuid, &enhanced),
                };
                j = remove_black_edges(cols, rows, &smoothed);
            }

            // `Q = J.length ? J : Y`.
            let q_colors: &[Color] = if !j.is_empty() { &j } else { &enhanced };

            if product_type == "keyboard" && a.r#type == "hid" {
                // `Q.filter((e, t) => !INDICES_TO_REMOVE.includes(t))` then `P(q, filtered)`.
                let filtered: Vec<Color> = q_colors
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| !INDICES_TO_REMOVE.contains(&(*idx as i32)))
                    .map(|(_, &c)| c)
                    .collect();
                p_keyboard(&q, &filtered);
            } else if product_type == "mouse" && a.r#type == "hid" {
                k_mouse(&q, q_colors)?;
            } else {
                o_device(
                    &q,
                    q_colors,
                    v,
                    y,
                    &wire_map,
                    u,
                    w,
                    edge,
                    &monitor_sizes,
                    display_size,
                    cols,
                    rows,
                    &version,
                    is_light_compression,
                    sync_saturation,
                )
                .await?;
            }
        }

        // ---- BLE loop --------------------------------------------------------
        for c in ble.iter() {
            // `u = t.find(e => e.uuid === c.uuid)` then destructure (throws when
            // undefined -> whole frame fails).
            let u = entries
                .iter()
                .find(|e| e.uuid == c.uuid)
                .ok_or_else(|| format!("ble self entry miss for uuid {}", c.uuid))?;
            let id = u.id.clone(); // p
            let display_id = u.display_id.clone(); // d
            let lamps_amount = u.lamps_amount; // f
            let sync_mode = u.sync_mode; // h
            let uuid = u.uuid.clone(); // m

            // `g = $.devices.find(e => e.path === c.path)`; `if (!g) return;`
            let g: Option<Arc<DeviceObject>> = {
                let devices = self.devices.lock().unwrap();
                devices.iter().find(|d| d.path() == c.path).cloned()
            };
            let Some(g) = g else {
                return Ok(());
            };

            // `v = d ? n.find(displayId === d) : n.find(isPrimary)` — throws on miss.
            let v: &Monitor = if !display_id.is_empty() {
                *filt
                    .iter()
                    .find(|mm| mm.display_id == display_id)
                    .ok_or_else(|| format!("monitor displayId {} not found", display_id))?
            } else {
                *filt
                    .iter()
                    .find(|mm| mm.is_primary)
                    .ok_or_else(|| "no primary monitor".to_string())?
            };

            let width = v.width; // y
            let height = v.height; // w

            let z = frame
                .get(&v.display_id)
                .ok_or_else(|| format!("no frame data for display {}", v.display_id))?;
            // I — memoised per display_id (see `color_memo`): BLE devices
            // sharing a monitor reuse the same conversion.
            let i_colors: &[Color] = color_memo
                .entry(v.display_id.clone())
                .or_insert_with(|| frame_to_colors(z));

            // `O = "light"` (hardcoded product type for getColsAndRows).
            let cr = get_cols_and_rows(&id, lamps_amount, &v.aspect, "light");
            let cols = cr.cols; // P
            let rows = cr.rows; // k

            // `T = s ? aroundAvg(I, ...) : centerCenter(I, ...)` — NO aroundCenter.
            // (Documented deviation: BLE keeps the faithful sampling — the
            // narrow-border sampler targets the HID/serial light path.)
            let t_colors: Vec<Color> = if s {
                around_avg_colors(i_colors, width, height, SAMPLING_RATE, cols, rows)
                    .map_err(|_| "aroundAvg threw on undefined pixel")?
            } else {
                center_center_colors(i_colors, width, height, SAMPLING_RATE, cols, rows)
            };

            // NEW (priority 1): perceptual enhancement.  The BLE path has no
            // per-device calibration step, so enhancement applies to the
            // sampled colours directly.
            let enhanced_t: Vec<Color> = match &self.enhancer {
                Some(e) => e.apply(&t_colors),
                None => t_colors,
            };

            // `N = []; 1 === h && (N = A(ring, uuid, T), N = removeBlackEdges(cols, rows, N))`.
            // Same `syncMode == 1` gate; the smoothing IMPLEMENTATION is
            // selected by `[temporal] mode` (NEW priority 3).
            let mut n_colors: Vec<Color> = Vec::new();
            if sync_mode == 1 && self.store.temporal_mode != TemporalMode::Off {
                let smoothed = match self.store.temporal_mode {
                    TemporalMode::Ring => {
                        ring_average(&mut self.ring_map, &uuid, enhanced_t.clone())
                    }
                    _ => self.smoother.smooth(&uuid, &enhanced_t),
                };
                n_colors = remove_black_edges(cols, rows, &smoothed);
            }

            // `C = N.length ? N : T`.
            let c_colors: &[Color] = if !n_colors.is_empty() {
                &n_colors
            } else {
                &enhanced_t
            };

            // `if (await R(id, g, C, cols, rows), a) break;` — process ONE BLE
            // device, then break when a dongle entry exists.
            r_ble(&id, &g, c_colors, cols, rows, is_light_compression).await?;
            if has_dongle {
                break;
            }
        }

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// module 90337 `O` — hid/serial "else" branch
// ---------------------------------------------------------------------------

/// `O(e, t, r, i, o, s, a, c, l, u, d, h, m)`:
///
/// * `e` = device object (`q`) — `e.id` used by `getOtherSideProto` + `lowLightForSync`
/// * `t` = colors (`Q`)
/// * `r` = location, `i` = lampsAmount, `o` = wireMap, `s` = monitor (`U`)
/// * `a` = installationMethod, `c` = edgeNumber, `l` = monitorSizes
/// * `u` = displaySize, `d` = cols, `h` = rows, `m` = version (`G`)
///
/// Builds `new p(t, r, i, o, s, a, c, l, u, d, h)`, picks the proto by location
/// (1 -> back side, 6 -> left+right sides, else other side), applies
/// `lowLightForSync(e.id, v)`, then dispatches by `compare(version, "1.0.2", ">")`.
#[allow(clippy::too_many_arguments)]
async fn o_device(
    dev: &DeviceObject,
    colors: &[Color],
    location: i32,
    lamps_amount: i32,
    wire_map: &str,
    monitor: &Monitor,
    installation_method: i32,
    edge_number: i32,
    monitor_sizes: &Option<HashMap<String, MonitorSize>>,
    display_size: i32,
    cols: usize,
    rows: usize,
    version: &str,
    is_light_compression: bool,
    sync_saturation: i32,
) -> Result<(), String> {
    let back = BackSideMonitor {
        width_mm: monitor.width_mm as f64,
        height_mm: monitor.height_mm as f64,
    };
    let g = Layout::new(
        colors.to_vec(),
        location,
        lamps_amount,
        wire_map.to_string(),
        Some(back),
        installation_method,
        edge_number,
        monitor_sizes.clone(),
        display_size,
        cols,
        rows,
    );

    let id = dev.id();
    let mut v: Vec<i32> = if location == 1 {
        g.get_back_side_proto()
            .map_err(|_| "getBackSideProto threw")?
    } else if location == 6 {
        g.get_left_and_right_sides_proto()
            .map_err(|_| "getLeftAndRightSidesProto threw")?
    } else {
        g.get_other_side_proto(&id)
            .map_err(|_| "getOtherSideProto threw")?
    };

    // `v = lowLightForSync(e.id, v)` — 2-arg call; store flags passed explicitly.
    low_light_for_sync(&id, &mut v, is_light_compression, sync_saturation);

    if compare(version, "1.0.2", ">")? {
        // `e.setSyncScreen(v)` — fire-and-forget, NOT awaited.
        dev.set_sync_screen(&v);
    } else if v.len() > 57 {
        // Chunked `setSectionLED` (55 bytes) + sleep 20 between chunks.
        let chunk = 55usize;
        let mut r = 0usize;
        while r < v.len() {
            let end = (r + chunk).min(v.len());
            dev.set_section_led(&v[r..end]).await;
            sleep(Duration::from_millis(20)).await;
            r += chunk;
        }
    } else {
        dev.set_section_led(&v).await;
        sleep(Duration::from_millis(20)).await;
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// module 90337 `R` — BLE/dongle branch
// ---------------------------------------------------------------------------

/// `R(e, t, r, n, i)`:
///
/// * `e` = id (entry id), `t` = device object (`g`), `r` = colors (`C`)
/// * `n` = cols (`P`), `i` = rows (`k`)
///
/// Builds `new p(r, 0, 0, 0, 0, 0, 0, 0, 0, n, i).getAllColorsData(e)`, then
/// `typeof t.setSyncScreen === "function" && t.setSyncScreen(o, n, i, n, i)`.
async fn r_ble(
    id: &str,
    dev: &DeviceObject,
    colors: &[Color],
    cols: usize,
    rows: usize,
    is_light_compression: bool,
) -> Result<(), String> {
    let g = Layout::new(
        colors.to_vec(),
        0,
        0,
        String::new(),
        None,
        0,
        0,
        None,
        0,
        cols,
        rows,
    );
    let o = g
        .get_all_colors_data(id, is_light_compression)
        .map_err(|_| "getAllColorsData threw")?;

    // BLE/dongle device objects expose `setSyncScreen`; the typeof guard is
    // modelled by the Ble/Dongle match inside `set_sync_screen_ble`.
    dev.set_sync_screen_ble(&o, cols as i32, rows as i32);
    Ok(())
}

// ---------------------------------------------------------------------------
// module 90337 `P` — hid keyboard branch
// ---------------------------------------------------------------------------

/// `P(e, t)`: convert each color to black (threshold 20), then call
/// `excuteCustomLightEffect(chunk, t)` for chunks of 14.  The loop runs
/// `for (t = 0; t <= r; t++)` where `r = floor(len / 14)` — the `<=` quirk makes
/// the final chunk empty when `len` is an exact multiple of 14.
fn p_keyboard(dev: &DeviceObject, colors: &[Color]) {
    let r = colors.len() / 14; // Math.floor(t.length / 14)
    let n: Vec<Color> = colors.iter().map(|&c| convert_to_black(c, 20)).collect();
    let mut t = 0usize;
    while t <= r {
        let start = 14 * t;
        let end = 14 * (t + 1);
        let chunk: Vec<Color> = if start < n.len() {
            n[start..end.min(n.len())].to_vec()
        } else {
            Vec::new()
        };
        dev.excute_custom_light_effect(&chunk, t as i32);
        t += 1;
    }
}

// ---------------------------------------------------------------------------
// module 90337 `k` — hid mouse branch
// ---------------------------------------------------------------------------

/// `k(e, t)`: `new p(t, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0).avgScreenColor()` then
/// `e.customSingleColor(r, g, b)`.  An `undefined` pixel throws in JS (modelled
/// as `Err`).
fn k_mouse(dev: &DeviceObject, colors: &[Color]) -> Result<(), String> {
    let g = Layout::new(
        colors.to_vec(),
        0,
        0,
        String::new(),
        None,
        0,
        0,
        None,
        0,
        0,
        0,
    );
    let r = g.avg_screen_color().map_err(|_| "avgScreenColor threw")?;
    dev.custom_single_color(
        r.red().unwrap_or(0),
        r.green().unwrap_or(0),
        r.blue().unwrap_or(0),
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// SyncRunner — the `De()` message-handler semantics
// ---------------------------------------------------------------------------

/// Owns the `breaking` (`$e`) flag and the frame processing loop.  It
/// reproduces the `De()` message handler with ONE documented deviation
/// (mission priority 2 — responsiveness):
///
/// * The original pushes every frame into a `VecDeque` and processes exactly
///   ONE backlog frame per received message.  When the device write is slower
///   than the frame rate, stale frames pile up and the display lags further
///   behind.
/// * This port uses a **latest-wins** queue: on each received frame the channel
///   is drained to the NEWEST frame (stale backlog dropped), then that frame is
///   processed.  The LED strip always shows (near-)current content.  The
///   `breaking` drop semantics and the `enabled` (Liga/Desliga) gate are
///   unchanged.
///
/// The `enabled` flag is the GUI Liga/Desliga switch: when disabled (Desliga,
/// the `je()` worker-stopped analogue) incoming frames are dropped without
/// touching the queue; when enabled (Liga) processing resumes exactly as in
/// `De()`.  `frames` counts received frames for the GUI status.
pub struct SyncRunner {
    engine: SyncEngine,
    entries: Arc<Mutex<Vec<DeviceEntry>>>,
    monitors: Arc<Mutex<Vec<Monitor>>>,
    breaking: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
}

impl SyncRunner {
    pub fn new(
        engine: SyncEngine,
        entries: Arc<Mutex<Vec<DeviceEntry>>>,
        monitors: Arc<Mutex<Vec<Monitor>>>,
        breaking: Arc<AtomicBool>,
        enabled: Arc<AtomicBool>,
        frames: Arc<AtomicU64>,
    ) -> Self {
        Self {
            engine,
            entries,
            monitors,
            breaking,
            enabled,
            frames,
        }
    }

    /// Run the sync loop until the frame channel closes.
    pub async fn run(&mut self, mut frame_rx: mpsc::UnboundedReceiver<Frame>) {
        let mut received: u64 = 0;
        let mut dropped: u64 = 0;

        while let Some(frame) = frame_rx.recv().await {
            // Desligado: drop the frame without queueing (worker-stopped
            // analogue — the original receives no messages at all).
            if !self.enabled.load(Ordering::Relaxed) {
                continue;
            }

            received += 1;
            self.frames.fetch_add(1, Ordering::Relaxed);

            // NEW (priority 2): drain the channel to the newest frame —
            // stale backlog is dropped instead of queued.
            let mut latest = frame;
            while let Ok(f) = frame_rx.try_recv() {
                latest = f;
                dropped += 1;
            }

            if received == 1 || received % 200 == 0 {
                info!(frames = received, dropped, "sync runner received frame");
            }

            // `if ($e || e.push(r), e.length)` — drop when breaking, else process.
            if !self.breaking.load(Ordering::Relaxed) {
                let entries = self.entries.lock().unwrap().clone();
                let monitors = self.monitors.lock().unwrap().clone();
                if let Err(e) = self
                    .engine
                    .process_frame(&entries, &latest, &monitors)
                    .await
                {
                    // Per-frame catch (documented deviation: the original lets the
                    // unhandled rejection crash the frame).
                    warn!(error = %e, "sync frame processing error");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_to_colors_extracts_triples() {
        let z = vec![1u8, 2, 3, 4, 5, 6];
        let c = frame_to_colors(&z);
        assert_eq!(c.len(), 2);
        assert_eq!(
            c[0],
            Color::Rgb2 {
                red: 1,
                green: 2,
                blue: 3
            }
        );
        assert_eq!(
            c[1],
            Color::Rgb2 {
                red: 4,
                green: 5,
                blue: 6
            }
        );
    }

    #[test]
    fn frame_to_colors_empty() {
        assert!(frame_to_colors(&[]).is_empty());
    }

    #[tokio::test]
    async fn process_frame_no_devices_is_ok() {
        let mut engine = SyncEngine::new(Arc::new(Mutex::new(Vec::new())), Store::default());
        let frame: Frame = HashMap::new();
        let monitors: Vec<Monitor> = Vec::new();
        let r = engine.process_frame(&[], &frame, &monitors).await;
        assert!(r.is_ok());
    }

    /// Two HID lights sharing ONE monitor must receive identical sampled
    /// colors: the per-frame `color_memo` (keyed by displayId) converts the
    /// frame bytes once and every device on that display borrows the same
    /// `Vec<Color>`.  Observable through the ring map (temporal_mode = Ring):
    /// each device's ring receives its own enhanced frame; with identical
    /// inputs the two rings must be equal.
    #[tokio::test]
    async fn process_frame_shared_display_memo_is_consistent() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let state = crate::transport::SharedState::new(tx);
        let packet_id = crate::protocol::new_shared_packet_id();

        let h1 = crate::device::HidDevice::new(state.clone(), packet_id.clone());
        *h1.version.lock().unwrap() = "1.9.4".to_string();
        let dev1 = DeviceObject::Hid(h1);
        dev1.set_path("/dev/fake-a");

        let h2 = crate::device::HidDevice::new(state, packet_id);
        *h2.version.lock().unwrap() = "1.9.4".to_string();
        let dev2 = DeviceObject::Hid(h2);
        dev2.set_path("/dev/fake-b");

        let mut e1 = crate::device::default_device();
        e1.id = "000603".to_string();
        e1.uuid = "uuid-a".to_string();
        e1.r#type = "hid".to_string();
        e1.product_type = "light".to_string();
        e1.display_id = "DP-1".to_string();
        e1.path = "/dev/fake-a".to_string();
        e1.lamps_amount = 54; // >= 2*(16+9) -> cols=16, rows=9
        e1.sync_mode = 1; // ring smoothing ON (observable state)
        e1.is_sync_screen = true;
        let mut e2 = e1.clone();
        e2.uuid = "uuid-b".to_string();
        e2.path = "/dev/fake-b".to_string();

        // 160x90 monitor -> downsampled grid 16x9 = 144 cells (432 bytes).
        let monitor = Monitor {
            display_id: "DP-1".to_string(),
            is_primary: true,
            width: 160,
            height: 90,
            width_mm: 344,
            height_mm: 193,
            aspect: crate::color::grid::MonitorAspect {
                aspect_width: 160.0,
                aspect_height: 90.0,
            },
            node_id: 0,
            pipewire_serial: None,
        };
        let mut z: Vec<u8> = Vec::with_capacity(432);
        for i in 0..144usize {
            z.push((i as u8).wrapping_mul(3));
            z.push((i as u8).wrapping_mul(7));
            z.push((i as u8).wrapping_mul(11));
        }
        let frame: Frame = HashMap::from([("DP-1".to_string(), z)]);

        let store = Store {
            sync_color: 0,
            enhance_enabled: false,
            sampling_border: false, // faithful path -> exercises the memo
            temporal_mode: TemporalMode::Ring,
            ..Store::default()
        };

        let mut engine = SyncEngine::new(
            Arc::new(Mutex::new(vec![Arc::new(dev1), Arc::new(dev2)])),
            store,
        );
        let r = engine.process_frame(&[e1, e2], &frame, &[monitor]).await;
        assert!(r.is_ok());

        let ring_a = engine.ring_map.get("uuid-a").expect("ring a");
        let ring_b = engine.ring_map.get("uuid-b").expect("ring b");
        assert_eq!(ring_a.len(), 1);
        assert_eq!(ring_b.len(), 1);
        assert_eq!(ring_a[0], ring_b[0], "same display -> same converted frame");
        assert!(!ring_a[0].is_empty());
    }

    /// The memo is keyed by displayId: devices on DIFFERENT monitors must not
    /// share conversions.  Red frame on DP-1 vs blue frame on DP-2 -> the
    /// sampled (ring) colors must differ.
    #[tokio::test]
    async fn process_frame_distinct_displays_do_not_share_memo() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let state = crate::transport::SharedState::new(tx);
        let packet_id = crate::protocol::new_shared_packet_id();

        let h1 = crate::device::HidDevice::new(state.clone(), packet_id.clone());
        *h1.version.lock().unwrap() = "1.9.4".to_string();
        let dev1 = DeviceObject::Hid(h1);
        dev1.set_path("/dev/fake-a");

        let h2 = crate::device::HidDevice::new(state, packet_id);
        *h2.version.lock().unwrap() = "1.9.4".to_string();
        let dev2 = DeviceObject::Hid(h2);
        dev2.set_path("/dev/fake-b");

        let mut e1 = crate::device::default_device();
        e1.id = "000603".to_string();
        e1.uuid = "uuid-a".to_string();
        e1.r#type = "hid".to_string();
        e1.product_type = "light".to_string();
        e1.display_id = "DP-1".to_string();
        e1.path = "/dev/fake-a".to_string();
        e1.lamps_amount = 54;
        e1.sync_mode = 1;
        e1.is_sync_screen = true;
        let mut e2 = e1.clone();
        e2.uuid = "uuid-b".to_string();
        e2.display_id = "DP-2".to_string();
        e2.path = "/dev/fake-b".to_string();

        let mk = |display_id: &str, primary: bool| Monitor {
            display_id: display_id.to_string(),
            is_primary: primary,
            width: 160,
            height: 90,
            width_mm: 344,
            height_mm: 193,
            aspect: crate::color::grid::MonitorAspect {
                aspect_width: 160.0,
                aspect_height: 90.0,
            },
            node_id: 0,
            pipewire_serial: None,
        };
        let monitors = vec![mk("DP-1", true), mk("DP-2", false)];

        let red: Vec<u8> = (0..144).flat_map(|_| [255u8, 0, 0]).collect();
        let blue: Vec<u8> = (0..144).flat_map(|_| [0u8, 0, 255]).collect();
        let frame: Frame = HashMap::from([("DP-1".to_string(), red), ("DP-2".to_string(), blue)]);

        let store = Store {
            sync_color: 0,
            enhance_enabled: false,
            sampling_border: false,
            temporal_mode: TemporalMode::Ring,
            ..Store::default()
        };

        let mut engine = SyncEngine::new(
            Arc::new(Mutex::new(vec![Arc::new(dev1), Arc::new(dev2)])),
            store,
        );
        let r = engine.process_frame(&[e1, e2], &frame, &monitors).await;
        assert!(r.is_ok());

        let ring_a = engine.ring_map.get("uuid-a").expect("ring a");
        let ring_b = engine.ring_map.get("uuid-b").expect("ring b");
        assert_ne!(
            ring_a[0], ring_b[0],
            "different displays -> different converted frames"
        );
    }
}
