//! Screen capture for Wayland — XDG desktop portal (screencast) + PipeWire.
//!
//! This replaces the Windows-only `@warren-robobloq/quiklight` native addon's
//! `startCaptureMultiScreens()` (GDI `BitBlt`/`StretchBlt`).  The original
//! worker captured every selected monitor, downsampled each frame by
//! `samplingRate` (keep every Nth pixel), throttled emission to
//! `finalSyncSpeed` ms and posted ONE message per window containing a map
//! `displayId -> flat RGB triples`.
//!
//! This port reproduces that contract exactly:
//!
//!  * **Portal** — `Screencast` session, `select_sources` with
//!    `SourceType::MONITOR`, `multiple = true`, hidden cursor; `start()`
//!    returns one [`Stream`] per selected monitor.
//!  * **Metadata** — each stream is turned into a [`Monitor`] with the same
//!    field set the native addon returned
//!    (`{displayId, isPrimary, width, height, widthMM, heightMM, aspectRatio}`).
//!  * **PipeWire** — the portal's `open_pipe_wire_remote()` fd is handed to a
//!    dedicated `std::thread` which runs one PipeWire mainloop/context and one
//!    capture `StreamBox` per monitor, connected to the monitor's node id.
//!  * **Frames** — the `process` callback dequeues a buffer, converts pixels to
//!    RGB triples, downsamples by stride [`SAMPLING_RATE`], stores the latest
//!    frame per display in shared state and emits a combined snapshot at most
//!    once per `finalSyncSpeed` ms through an mpsc channel.
//!
//! # Downsampling (math-verified against `sampling.rs`)
//! The sampling functions compute `c = width / divisor` with the FULL-RES
//! width/height and `divisor = samplingRate`.  A frame downsampled by stride
//! `samplingRate` has `width/N` columns, so `c` equals the downsampled width
//! and the 20%–80% region + `y*c+x` indexing cover exactly 20%–80% of the
//! screen.  (With a full-res frame the region would cover only the top ~8%.)
//! Therefore the capture downsamples by stride before emitting, and the sync
//! engine passes the full-res monitor width/height + divisor to the sampling
//! functions.
//!
//! # displayId strategy (deviation — documented)
//! The original `displayId` came from the Windows native layer
//! (`\\.\DISPLAY1`-style).  On Wayland there is no equivalent, so this port
//! derives a stable string with the fallback chain:
//!   1. `Stream::mapping_id()` — on KDE this is the output name (e.g. `DP-1`),
//!      stable across sessions and matching `kscreen-doctor`/sysfs names, so a
//!      user can pin it in the TOML config.
//!   2. `Stream::id()`.
//!   3. `Stream::pipewire_serial()` formatted as `pipewire-<n>`.
//!   4. `monitor-<index>`.
//!
//! # isPrimary (deviation — documented)
//! There is no KScreen config file on a fresh headless session, so primary is
//! the stream whose position is `(0, 0)` when exactly one stream is there,
//! otherwise the first stream.  KDE populates `position` from the screen
//! geometry, so a single-monitor setup always resolves correctly.
//!
//! # Physical size (mm)
//! Read from the monitor's EDID (sysfs `/sys/class/drm/card*-*/edid`):
//! bytes `0x15`/`0x16` are horizontal/vertical size in centimetres (single
//! byte, `× 10` for millimetres).  Verified against `edid-decode` on the live
//! TCL monitor (54 cm × 31 cm → 540 mm × 310 mm).  When both bytes are zero
//! (some digital EDIDs leave them unused) the size stays `(0, 0)`, which makes
//! `match_monitor_size` fall back to the 24-inch bucket — a graceful
//! degradation.

use std::collections::HashMap;
use std::fs;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::PersistMode;
use pipewire as pw;
use pw::spa;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::color::grid::MonitorAspect;

/// `v.samplingRate` — the capture downsampling stride (module `index.js`
/// constant object).  Keep every Nth pixel in both axes.
pub const SAMPLING_RATE: i32 = 10;

/// `v.syncInterval` — added to the configured `syncSpeed` to form
/// `finalSyncSpeed` (the capture emission throttle, in milliseconds).
pub const SYNC_INTERVAL_MS: i64 = 10;

/// A captured frame: `displayId -> flat RGB triples` (one byte per channel,
/// already downsampled by [`SAMPLING_RATE`]).  Matches the original worker's
/// message shape: the sync engine indexes it with a step of 3
/// (`z[e], z[e+1], z[e+2]` = red, green, blue).
pub type Frame = HashMap<String, Vec<u8>>;

/// One captured monitor, synthesised to match the fields the original
/// `getMonitors()` native addon returned.
#[derive(Debug, Clone)]
pub struct Monitor {
    /// Stable display identifier (see the module docs for the fallback chain).
    pub display_id: String,
    /// True for the primary monitor.
    pub is_primary: bool,
    /// Full-resolution pixel width (used by the sampling functions).
    pub width: i32,
    /// Full-resolution pixel height.
    pub height: i32,
    /// Physical width in millimetres (EDID).
    pub width_mm: i32,
    /// Physical height in millimetres (EDID).
    pub height_mm: i32,
    /// Aspect source dimensions (`monitor.aspectRatio.aspectWidth/Height`).
    pub aspect: MonitorAspect,
    /// PipeWire node id of the screencast stream (legacy targeting).
    pub node_id: u32,
    /// PipeWire serial of the screencast stream (spec v6+ targeting:
    /// `PW_KEY_TARGET_OBJECT`; stable across node-id reuse).  Preferred
    /// over `node_id` when present.
    pub pipewire_serial: Option<u64>,
}

// ---------------------------------------------------------------------------
// EDID + sysfs
// ---------------------------------------------------------------------------

/// Enumerate `/sys/class/drm/card*-*/` connectors.  Returns
/// `(connector_name, edid_bytes, enabled)` for every connector.
fn sysfs_connectors() -> Vec<(String, Vec<u8>, bool)> {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // Connector dirs look like `card1-DP-1`; skip `card1`, `rc*`, etc.
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        let path = entry.path();
        let status = fs::read_to_string(path.join("status")).unwrap_or_default();
        let enabled = status.trim() == "connected";
        let edid = fs::read(path.join("edid")).unwrap_or_default();
        out.push((name, edid, enabled));
    }
    out
}

/// Parse the physical size (mm) from an EDID block.
///
/// Bytes `0x15` (horizontal cm) and `0x16` (vertical cm) are single-byte
/// centimetre values; multiply by 10 for millimetres.  Verified against
/// `edid-decode` on the live monitor (54 cm × 31 cm → 540 mm × 310 mm).
/// Returns `None` when the block is too short or both sizes are zero (some
/// digital EDIDs leave them unused) — the caller then degrades to the 24-inch
/// bucket via `match_monitor_size`.
fn edid_physical_mm(edid: &[u8]) -> Option<(i32, i32)> {
    if edid.len() < 128 {
        return None;
    }
    let w_cm = edid[0x15] as i32;
    let h_cm = edid[0x16] as i32;
    if w_cm == 0 && h_cm == 0 {
        return None;
    }
    Some((w_cm * 10, h_cm * 10))
}

/// Find the physical size (mm) for a monitor whose KDE output name is `name`
/// (e.g. `DP-1`).  The sysfs connector dir is `card1-DP-1`, so we match the
/// connector whose suffix equals the output name.
fn physical_mm_for_output(name: &str, connectors: &[(String, Vec<u8>, bool)]) -> (i32, i32) {
    for (cname, edid, enabled) in connectors {
        if !enabled {
            continue;
        }
        // `card1-DP-1` -> output name after the first `-` is `DP-1`
        // (the last `-` would give only `1`, never matching the output).
        let suffix = cname.split_once('-').map(|(_, rest)| rest).unwrap_or(cname);
        if suffix == name || cname == name {
            if let Some((w, h)) = edid_physical_mm(edid) {
                return (w, h);
            }
        }
    }
    (0, 0)
}

// ---------------------------------------------------------------------------
// Monitor synthesis
// ---------------------------------------------------------------------------

/// Build the display id for a stream using the documented fallback chain.
fn display_id_for(stream: &ashpd::desktop::screencast::Stream, index: usize) -> String {
    if let Some(m) = stream.mapping_id() {
        return m.to_string();
    }
    if let Some(i) = stream.id() {
        return i.to_string();
    }
    if let Some(serial) = stream.pipewire_serial() {
        return format!("pipewire-{}", serial);
    }
    format!("monitor-{}", index)
}

/// Synthesise [`Monitor`] objects from the portal streams.  Only
/// `SourceType::MONITOR` streams are considered (windows/regions are skipped).
/// `is_primary` is resolved afterwards: the stream at position `(0, 0)` when
/// unique, otherwise the first stream.
fn synthesize_monitors(streams: &[ashpd::desktop::screencast::Stream]) -> Vec<Monitor> {
    let connectors = sysfs_connectors();
    let mut monitors: Vec<Monitor> = Vec::new();
    let mut positions: Vec<Option<(i32, i32)>> = Vec::new();

    for (idx, s) in streams.iter().enumerate() {
        // Only monitor sources.  `source_type()` is `Some(MONITOR)` on KDE;
        // treat `None` as a monitor too (defensive).
        if let Some(st) = s.source_type() {
            if st != SourceType::MONITOR {
                continue;
            }
        }

        let display_id = display_id_for(s, idx);
        let node_id = s.pipe_wire_node_id();
        let size = s.size();
        let (width, height) = match size {
            Some((w, h)) => (w, h),
            None => (0, 0),
        };

        let (width_mm, height_mm) = match s.mapping_id() {
            Some(name) => physical_mm_for_output(name, &connectors),
            None => (0, 0),
        };

        let aspect = MonitorAspect {
            aspect_width: if width > 0 { width as f64 } else { 16.0 },
            aspect_height: if height > 0 { height as f64 } else { 9.0 },
        };

        positions.push(s.position());
        monitors.push(Monitor {
            display_id,
            pipewire_serial: s.pipewire_serial(),
            is_primary: false,
            width,
            height,
            width_mm,
            height_mm,
            aspect,
            node_id,
        });
    }

    // Resolve is_primary: unique (0,0) position wins, else the first stream.
    let zero_pos: Vec<usize> = positions
        .iter()
        .enumerate()
        .filter(|(_, p)| **p == Some((0, 0)))
        .map(|(i, _)| i)
        .collect();
    let primary_idx = if zero_pos.len() == 1 { zero_pos[0] } else { 0 };
    if let Some(m) = monitors.get_mut(primary_idx) {
        m.is_primary = true;
    }

    monitors
}

// ---------------------------------------------------------------------------
// PipeWire capture thread
// ---------------------------------------------------------------------------

/// Shared latest-frame state, guarded by a mutex (accessed from the PipeWire
/// RT process callbacks).
#[derive(Default)]
struct LatestState {
    latest: HashMap<String, Vec<u8>>,
    last_emit: Option<Instant>,
    /// Diagnostic: number of PipeWire buffers received (any stream).
    buffers: std::sync::atomic::AtomicU64,
    /// Diagnostic: number of combined frames emitted.
    emitted: std::sync::atomic::AtomicU64,
}

/// Per-stream user data for the PipeWire listener.
struct StreamUserData {
    display_id: String,
    monitors: Arc<Mutex<Vec<Monitor>>>,
    format: spa::param::video::VideoInfoRaw,
    state: Arc<Mutex<LatestState>>,
    frame_tx: mpsc::UnboundedSender<Frame>,
    final_sync_speed_ms: i64,
    /// The Liga/Desliga switch (shared with the sync-runner gate).  When OFF
    /// the process callback skips ALL pixel work and emits nothing — the
    /// PipeWire stream keeps flowing (buffers are dequeued and dropped) but
    /// the CPU cost of the downsample drops to zero (v0.2.11, mission
    /// priority 4).  Headless mode passes an always-true flag.
    on: Arc<AtomicBool>,
}

/// Read one pixel `(ix, iy)` from a raw video buffer as `(R, G, B)`.
///
/// `mem` is the full mmap'd buffer (length = maxsize); `base` is the absolute
/// byte offset of the top-left pixel (the chunk `offset`); `stride` is the row
/// stride in bytes; `w`/`h` are the frame dimensions.  Out-of-range reads yield
/// 0 so a corrupted chunk can never panic the RT thread.
#[inline]
#[allow(clippy::too_many_arguments)]
fn read_pixel(
    mem: &[u8],
    fmt: spa::param::video::VideoFormat,
    base: usize,
    stride: usize,
    _w: usize,
    h: usize,
    ix: usize,
    iy: usize,
) -> (u8, u8, u8) {
    use spa::param::video::VideoFormat as V;
    let g = |i: usize| -> u8 { mem.get(i).copied().unwrap_or(0) };

    if fmt == V::RGB || fmt == V::BGR {
        let b = base + iy * stride + ix * 3;
        if fmt == V::RGB {
            return (g(b), g(b + 1), g(b + 2));
        }
        // BGR: 3 bytes, reversed channel order (v0.2.11: was missing and fell
        // through to the packed-RGB fallback, swapping R and B).
        return (g(b + 2), g(b + 1), g(b));
    }
    if fmt == V::BGR {
        let b = base + iy * stride + ix * 3;
        return (g(b + 2), g(b + 1), g(b));
    }
    if fmt == V::RGBA || fmt == V::RGBx {
        let b = base + iy * stride + ix * 4;
        return (g(b), g(b + 1), g(b + 2));
    }
    if fmt == V::BGRA || fmt == V::BGRx {
        let b = base + iy * stride + ix * 4;
        return (g(b + 2), g(b + 1), g(b));
    }
    if fmt == V::xRGB || fmt == V::ARGB {
        let b = base + iy * stride + ix * 4;
        return (g(b + 1), g(b + 2), g(b + 3));
    }
    if fmt == V::xBGR || fmt == V::ABGR {
        let b = base + iy * stride + ix * 4;
        return (g(b + 3), g(b + 2), g(b + 1));
    }
    if fmt == V::YUY2 {
        let row = base + iy * stride;
        let pair = (ix / 2) * 4;
        let y = g(row + pair + (ix % 2) * 2) as i32;
        let u = g(row + pair + 1) as i32 - 128;
        let v = g(row + pair + 3) as i32 - 128;
        return yuv_to_rgb(y, u, v);
    }
    if fmt == V::I420 {
        let y = g(base + iy * stride + ix) as i32;
        // Plane offsets use the STRIDE, not the width: when the buffer is
        // padded (stride > width) the `w * h` assumption landed the U/V base
        // inside the Y plane (v0.2.11 fix).  Y plane = stride*h bytes; the
        // U/V planes follow with half the horizontal stride.
        let u_base = base + stride * h;
        let v_base = u_base + (stride / 2) * (h / 2);
        let u = g(u_base + (iy / 2) * (stride / 2) + ix / 2) as i32 - 128;
        let v = g(v_base + (iy / 2) * (stride / 2) + ix / 2) as i32 - 128;
        return yuv_to_rgb(y, u, v);
    }

    // Fallback: treat as packed RGB (best effort for unlisted formats).
    let b = base + iy * stride + ix * 3;
    (g(b), g(b + 1), g(b + 2))
}

/// BT.601 full-range YUV → RGB (the constants PipeWire uses).
#[inline]
fn yuv_to_rgb(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    let r = (y + (1402 * v) / 1000).clamp(0, 255) as u8;
    let gg = (y - (344 * u) / 1000 - (714 * v) / 1000).clamp(0, 255) as u8;
    let b = (y + (1772 * u) / 1000).clamp(0, 255) as u8;
    (r, gg, b)
}

/// The PipeWire capture loop, run on a dedicated thread.  Creates one core
/// from the portal fd, one capture stream per monitor, negotiates an RGB-ish
/// format and emits throttled combined frames.
#[allow(clippy::type_complexity)]
fn run_pipewire(
    stream_specs: Vec<(u32, String)>,
    fd: OwnedFd,
    monitors: Arc<Mutex<Vec<Monitor>>>,
    state: Arc<Mutex<LatestState>>,
    frame_tx: mpsc::UnboundedSender<Frame>,
    final_sync_speed_ms: i64,
    on: Arc<AtomicBool>,
) -> Result<()> {
    pw::init();

    let mainloop = pw::main_loop::MainLoopBox::new(None)?;
    let context = pw::context::ContextBox::new(mainloop.loop_(), None)?;
    let core = context.connect_fd(fd, None)?;
    info!("pipewire core connected via portal fd");

    // Keep every stream AND listener alive for the lifetime of the loop.
    // `StreamBox::drop` destroys the underlying `pw_stream`, and the listener
    // only holds a raw pointer to it, so both must outlive `mainloop.run()`.
    // (Declared before `_listeners` so listeners unregister first on drop.)
    let mut _streams: Vec<pw::stream::StreamBox> = Vec::new();
    let mut _listeners: Vec<pw::stream::StreamListener<StreamUserData>> = Vec::new();

    for (node_id, display_id) in stream_specs {
        let user = StreamUserData {
            display_id: display_id.clone(),
            monitors: monitors.clone(),
            format: Default::default(),
            state: state.clone(),
            frame_tx: frame_tx.clone(),
            final_sync_speed_ms,
            on: on.clone(),
        };

        let stream = pw::stream::StreamBox::new(
            &core,
            &format!("ambilight-capture-{}", display_id),
            pw::properties::properties! {
                *pw::keys::MEDIA_TYPE => "Video",
                *pw::keys::MEDIA_CATEGORY => "Capture",
                *pw::keys::MEDIA_ROLE => "Screen",
            },
        )?;

        let listener = stream
            .add_local_listener_with_user_data(user)
            .param_changed(|_stream, user, id, param| {
                let Some(param) = param else { return };
                if id != spa::param::ParamType::Format.as_raw() {
                    return;
                }
                let (media_type, media_subtype) =
                    match spa::param::format_utils::parse_format(param) {
                        Ok(v) => v,
                        Err(_) => return,
                    };
                if media_type != spa::param::format::MediaType::Video
                    || media_subtype != spa::param::format::MediaSubtype::Raw
                {
                    return;
                }
                if user.format.parse(param).is_err() {
                    return;
                }
                info!(display_id = %user.display_id, "capture stream received format proposal");
                // Record the negotiated size on the shared monitor so the sync
                // engine samples with the true resolution even when the portal
                // did not report `size`.
                let size = user.format.size();
                if size.width > 0 && size.height > 0 {
                    let mut monitors = user.monitors.lock().unwrap();
                    if let Some(m) = monitors
                        .iter_mut()
                        .find(|m| m.display_id == user.display_id)
                    {
                        m.width = size.width as i32;
                        m.height = size.height as i32;
                        m.aspect = MonitorAspect {
                            aspect_width: size.width as f64,
                            aspect_height: size.height as f64,
                        };
                    }
                }
            })
            .process(|stream, user| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                // Desligado: keep the stream flowing (the buffer is dequeued
                // and dropped) but skip ALL pixel work and emit nothing.  Any
                // stale frame is cleared so the next Liga starts fresh — the
                // light never shows a pre-Desliga snapshot (v0.2.11: zero
                // downsample cost while the switch is off).
                if !user.on.load(Ordering::Relaxed) {
                    let mut st = user.state.lock().unwrap();
                    if !st.latest.is_empty() {
                        st.latest.clear();
                    }
                    return;
                }
                {
                    let st = user.state.lock().unwrap();
                    let n = st
                        .buffers
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        + 1;
                    if n <= 3 || n % 200 == 0 {
                        info!(
                            display_id = %user.display_id,
                            buffers = n,
                            "capture buffer received"
                        );
                    }
                }
                let datas = buffer.datas_mut();
                if datas.is_empty() {
                    return;
                }
                let data = &mut datas[0];
                // Copy chunk metadata first: `data.data()` takes a mutable
                // borrow of `data`, so the chunk must be read before it.
                let (stride, size, offset) = {
                    let chunk = data.chunk();
                    (
                        chunk.stride() as usize,
                        chunk.size() as usize,
                        chunk.offset() as usize,
                    )
                };
                let Some(mem) = data.data() else { return };
                if stride == 0 || size == 0 {
                    return;
                }

                let fmt = user.format.format();
                let (w, h) = (
                    user.format.size().width as usize,
                    user.format.size().height as usize,
                );
                if w == 0 || h == 0 {
                    return;
                }

                // Absolute byte offset of the top-left pixel.
                let base = offset;

                let n = SAMPLING_RATE as usize;
                let ow = w.div_ceil(n);
                let oh = h.div_ceil(n);
                let mut out: Vec<u8> = Vec::with_capacity(ow * oh * 3);

                for oy in 0..oh {
                    let iy = oy * n;
                    for ox in 0..ow {
                        let ix = ox * n;
                        let (r, g, b) = read_pixel(mem, fmt, base, stride, w, h, ix, iy);
                        out.push(r);
                        out.push(g);
                        out.push(b);
                    }
                }

                // Store the latest frame and emit a combined snapshot when the
                // throttle window elapsed.
                let mut st = user.state.lock().unwrap();
                st.latest.insert(user.display_id.clone(), out);
                let due = match st.last_emit {
                    None => true,
                    Some(t) => t.elapsed().as_millis() as i64 >= user.final_sync_speed_ms,
                };
                if due {
                    st.last_emit = Some(Instant::now());
                    let n = st
                        .emitted
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        + 1;
                    let snapshot = st.latest.clone();
                    drop(st);
                    if n == 1 || n % 200 == 0 {
                        info!(emitted = n, "capture frame emitted");
                    }
                    if user.frame_tx.send(snapshot).is_err() {
                        debug!("frame receiver dropped; stopping emission");
                    }
                }
            })
            .register()?;
        _listeners.push(listener);

        // Negotiate an RGB-ish raw video format (same proposal as the ashpd
        // reference example).
        let obj = spa::pod::object!(
            spa::utils::SpaTypes::ObjectParamFormat,
            spa::param::ParamType::EnumFormat,
            spa::pod::property!(
                spa::param::format::FormatProperties::MediaType,
                Id,
                spa::param::format::MediaType::Video
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::MediaSubtype,
                Id,
                spa::param::format::MediaSubtype::Raw
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::VideoFormat,
                Choice,
                Enum,
                Id,
                spa::param::video::VideoFormat::RGB,
                spa::param::video::VideoFormat::RGBA,
                spa::param::video::VideoFormat::RGBx,
                spa::param::video::VideoFormat::BGRx,
                spa::param::video::VideoFormat::YUY2,
                spa::param::video::VideoFormat::I420,
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::VideoSize,
                Choice,
                Range,
                Rectangle,
                spa::utils::Rectangle {
                    width: 320,
                    height: 240
                },
                spa::utils::Rectangle {
                    width: 1,
                    height: 1
                },
                spa::utils::Rectangle {
                    width: 8192,
                    height: 8192
                }
            ),
            spa::pod::property!(
                spa::param::format::FormatProperties::VideoFramerate,
                Choice,
                Range,
                Fraction,
                spa::utils::Fraction { num: 60, denom: 1 },
                spa::utils::Fraction { num: 0, denom: 1 },
                spa::utils::Fraction {
                    num: 1000,
                    denom: 1
                }
            ),
        );
        let values: Vec<u8> = spa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &spa::pod::Value::Object(obj),
        )
        .map(|s| s.0.into_inner())
        .unwrap_or_default();

        let pod_ref = spa::pod::Pod::from_bytes(&values)
            .ok_or_else(|| anyhow::anyhow!("Pod::from_bytes failed"))?;
        let mut params = [pod_ref];
        stream.connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )?;
        // Keep the stream alive until the mainloop exits (see above).
        _streams.push(stream);
        info!(%node_id, %display_id, "pipewire capture stream connected");
    }

    info!("entering pipewire mainloop");
    mainloop.run();
    info!("pipewire mainloop exited");
    Ok(())
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// A live capture session: the synthesised monitors plus the throttled frame
/// channel.  The PipeWire thread is detached; dropping the receiver stops
/// emission.
pub struct CaptureSession {
    /// Shared monitor list (the PipeWire thread updates width/height/aspect
    /// from the negotiated format).
    pub monitors: Arc<Mutex<Vec<Monitor>>>,
    /// Throttled combined frames (`displayId -> RGB triples`).
    pub frame_rx: mpsc::UnboundedReceiver<Frame>,
}

/// Path of the portal session restore-token state file.
///
/// `$XDG_STATE_HOME/ambilight-rs/restore-token` when set, otherwise
/// `$HOME/.local/state/ambilight-rs/restore-token` (mirrors the config-path
/// fallback used for systemd --user services).  The token is session state,
/// not user configuration, so it lives apart from `config.toml`.
fn restore_token_path() -> Option<std::path::PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME") {
        return Some(
            std::path::Path::new(&xdg)
                .join("ambilight-rs")
                .join("restore-token"),
        );
    }
    if let Ok(home) = std::env::var("HOME") {
        return Some(
            std::path::Path::new(&home)
                .join(".local")
                .join("state")
                .join("ambilight-rs")
                .join("restore-token"),
        );
    }
    None
}

/// Read the saved portal restore token from `p` (trimmed; empty → None).
fn read_restore_token(p: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Write the portal restore token to `p` (0600 — it grants screen access).
/// Creates the parent directory if needed.
fn write_restore_token(p: &std::path::Path, token: &str) -> std::io::Result<()> {
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    use std::io::Write;
    let mut f = std::fs::File::create(p)?;
    f.write_all(token.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Read the saved portal restore token, if any.
fn load_restore_token() -> Option<String> {
    restore_token_path().and_then(|p| read_restore_token(&p))
}

/// Write the portal restore token.  Best-effort: errors are ignored (a
/// missing token only means the next start shows the dialog).
fn save_restore_token(token: &str) {
    if let Some(p) = restore_token_path() {
        let _ = write_restore_token(&p, token);
    }
}

/// Remove the saved portal restore token.  Used by [`start`]'s retry loop
/// when a stale token fails ("Portal request didn't succeed with no
/// information") so the next attempt shows the dialog fresh.  The token is
/// deliberately KEPT on shutdown (`run`/`run_gui` no longer clear it): the
/// portal's permission store persists the token across restarts and
/// reboots, so every subsequent start passes it for a silent restore
/// (no consent dialog) — the KDE backend validates the saved outputs by
/// screen position, which is stable across reboots.
pub fn clear_restore_token() {
    if let Some(p) = restore_token_path() {
        let _ = std::fs::remove_file(&p);
    }
}

/// Run the portal handshake and start capturing.  Blocks until the portal
/// selection is made (the user may need to confirm a dialog).  Returns once
/// the PipeWire thread is running.
///
/// `on` is the Liga/Desliga switch: when it is OFF the PipeWire thread skips
/// all pixel work and emits nothing (headless mode passes an always-true
/// flag; the GUI passes the shared switch).
pub async fn start(final_sync_speed_ms: i64, on: Arc<AtomicBool>) -> Result<CaptureSession> {
    let proxy = Screencast::new().await.context("screencast portal proxy")?;
    let session = proxy
        .create_session(Default::default())
        .await
        .context("create screencast session")?;

    // Retry the portal handshake when the user cancels the dialog (or the
    // saved restore token went stale): up to 3 attempts, clearing the
    // token file between tries so each attempt shows the dialog fresh.
    // A stale token ("Portal request didn't succeed with no information")
    // therefore self-heals instead of failing the whole start.
    let mut attempt = 0;
    let response = loop {
        let mut select_opts = SelectSourcesOptions::default()
            .set_cursor_mode(CursorMode::HIDDEN)
            .set_sources(SourceType::MONITOR)
            .set_multiple(true)
            .set_persist_mode(PersistMode::ExplicitlyRevoked);

        // Re-use the saved restore token so the portal can restore the
        // previous session silently (no dialog) when the backend honours
        // persistence and the selected monitors still exist.  Invalid/
        // expired tokens are ignored by the portal (spec: the user is
        // prompted normally).
        if let Some(saved) = load_restore_token() {
            debug!("portal: passing saved restore_token (attempting silent restore)");
            select_opts = select_opts.set_restore_token(saved.as_str());
        }

        let attempt_result = match proxy
            .select_sources(&session, select_opts)
            .await
            .context("select_sources")
        {
            Ok(_) => {
                let started = proxy
                    .start(&session, None, Default::default())
                    .await
                    .context("start screencast");
                match started {
                    Ok(t) => t.response().context("start response"),
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        };

        match attempt_result {
            Ok(resp) => break resp,
            Err(e) => {
                attempt += 1;
                clear_restore_token();
                if attempt >= 3 {
                    return Err(e);
                }
                debug!("portal: start attempt {attempt} failed ({e:#}) — retrying");
            }
        }
    };

    // Persist the LATEST restore token.  The token is single-use: every
    // Start() that grants persistence returns a fresh one, which must
    // replace the saved value (see docs/screen-capture/restore-token.md).
    match response.restore_token() {
        Some(token) => {
            save_restore_token(token);
            info!("portal: restore_token saved (persistence granted)");
        }
        None => {
            debug!("portal: no restore_token in response (persistence not granted)");
        }
    }

    let streams: Vec<ashpd::desktop::screencast::Stream> = response.streams().to_vec();

    if streams.is_empty() {
        warn!("portal returned no monitor streams; ambilight will be idle");
    }

    let monitors = Arc::new(Mutex::new(synthesize_monitors(&streams)));
    {
        let m = monitors.lock().unwrap();
        for mon in m.iter() {
            info!(
                display_id = %mon.display_id,
                primary = mon.is_primary,
                size = %format!("{}x{}", mon.width, mon.height),
                size_mm = %format!("{}x{}", mon.width_mm, mon.height_mm),
                node_id = mon.node_id,
                "monitor"
            );
        }
    }

    // Spec v6+: prefer the pipewire-serial (`PW_KEY_TARGET_OBJECT`) over
    // the legacy node id, which is reused after node destruction.
    let stream_specs: Vec<(u32, String)> = monitors
        .lock()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m.pipewire_serial.map(|s| s as u32).unwrap_or(m.node_id),
                m.display_id.clone(),
            )
        })
        .collect();

    let fd: OwnedFd = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .context("open pipeWire remote")?;

    let (frame_tx, frame_rx) = mpsc::unbounded_channel();
    let state = Arc::new(Mutex::new(LatestState::default()));

    // The PipeWire thread takes ownership of `monitors`; the session keeps a
    // clone of the same Arc so both see negotiated updates.
    let monitors_for_session = monitors.clone();

    std::thread::spawn(move || {
        // Keep the portal proxy/session alive for the capture lifetime by
        // moving them into the thread (both are Send).  `_keepalive` lives
        // until the end of this closure, so the portal connection is not torn
        // down while capturing.
        let _keepalive = (proxy, session);
        if let Err(e) = run_pipewire(
            stream_specs,
            fd,
            monitors,
            state,
            frame_tx,
            final_sync_speed_ms,
            on,
        ) {
            error!("pipewire capture thread: {e:?}");
        }
    });

    Ok(CaptureSession {
        monitors: monitors_for_session,
        frame_rx,
    })
}

/// List the monitors without starting PipeWire capture (portal metadata only).
/// Used by `--list-monitors`.
pub async fn list_monitors() -> Result<Vec<Monitor>> {
    let proxy = Screencast::new().await.context("screencast portal proxy")?;
    let session = proxy
        .create_session(Default::default())
        .await
        .context("create screencast session")?;

    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::HIDDEN)
                .set_sources(SourceType::MONITOR)
                .set_multiple(true)
                .set_persist_mode(PersistMode::ExplicitlyRevoked),
        )
        .await
        .context("select_sources")?;

    let response = proxy
        .start(&session, None, Default::default())
        .await
        .context("start screencast")?
        .response()
        .context("start response")?;

    let streams: Vec<ashpd::desktop::screencast::Stream> = response.streams().to_vec();
    Ok(synthesize_monitors(&streams))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_token_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ambilight-rs-test-{}-{}", name, std::process::id()))
    }

    #[test]
    fn restore_token_roundtrip() {
        let p = temp_token_path("roundtrip");
        let _ = std::fs::remove_file(&p);
        assert_eq!(read_restore_token(&p), None); // missing file → None
        write_restore_token(&p, "tok-abc123").expect("write");
        assert_eq!(read_restore_token(&p).as_deref(), Some("tok-abc123"));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn restore_token_trimmed_and_empty() {
        let p = temp_token_path("trim");
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&p, "  tok-xyz  \n").expect("write");
        assert_eq!(read_restore_token(&p).as_deref(), Some("tok-xyz"));
        std::fs::write(&p, "   \n").expect("write");
        assert_eq!(read_restore_token(&p), None); // whitespace-only → None
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn restore_token_overwrite_is_single_value() {
        // The token is single-use: each Start() replaces the saved value.
        let p = temp_token_path("overwrite");
        write_restore_token(&p, "tok-1").expect("write");
        write_restore_token(&p, "tok-2").expect("write");
        assert_eq!(read_restore_token(&p).as_deref(), Some("tok-2"));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn physical_mm_matches_full_output_name() {
        // Regression: `card1-DP-1` must yield `DP-1`, not `1`.
        let mut edid = vec![0u8; 128];
        edid[0x15] = 54;
        edid[0x16] = 31;
        let connectors = vec![("card1-DP-1".to_string(), edid, true)];
        assert_eq!(physical_mm_for_output("DP-1", &connectors), (540, 310));
        assert_eq!(physical_mm_for_output("DP-2", &connectors), (0, 0));
    }

    #[test]
    fn edid_physical_size_parses_cm_to_mm() {
        // Minimal 128-byte EDID with 0x15=54 (54cm), 0x16=31 (31cm).
        let mut edid = vec![0u8; 128];
        edid[0x15] = 54;
        edid[0x16] = 31;
        assert_eq!(edid_physical_mm(&edid), Some((540, 310)));
    }

    #[test]
    fn edid_zero_size_is_none() {
        let edid = vec![0u8; 128];
        assert_eq!(edid_physical_mm(&edid), None);
    }

    #[test]
    fn edid_too_short_is_none() {
        assert_eq!(edid_physical_mm(&[0u8; 64]), None);
    }

    #[test]
    fn read_pixel_rgb_and_bgrx() {
        use spa::param::video::VideoFormat as V;
        // One row, stride 8: RGB pixel (R=1,G=2,B=3) then BGRx (B=9,G=8,R=7).
        let mem = [1u8, 2, 3, 0, 9, 8, 7, 0];
        // RGB at ix=0: base + iy*stride + ix*3 = 0 -> (1,2,3)
        assert_eq!(read_pixel(&mem, V::RGB, 0, 8, 2, 1, 0, 0), (1, 2, 3));
        // BGRx at ix=1: base + iy*stride + ix*4 = 4 -> (mem[6],mem[5],mem[4]) = (7,8,9)
        assert_eq!(read_pixel(&mem, V::BGRx, 0, 8, 2, 1, 1, 0), (7, 8, 9));
    }

    #[test]
    fn yuv_conversion_is_clamped() {
        // read_pixel passes u/v PRE-OFFSET (already minus 128), so neutral is
        // (0,0), not (128,128).
        // Neutral white: y=255, u=0, v=0 -> (255,255,255)
        assert_eq!(yuv_to_rgb(255, 0, 0), (255, 255, 255));
        // Neutral black: y=0, u=0, v=0 -> (0,0,0)
        assert_eq!(yuv_to_rgb(0, 0, 0), (0, 0, 0));
        // Positive out-of-range: r and b clamp to 255 (no overflow/wrap).
        let (r, _, b) = yuv_to_rgb(255, 127, 127);
        assert_eq!((r, b), (255, 255));
        // Negative out-of-range: r and b clamp to 0.
        let (r, _, b) = yuv_to_rgb(0, -128, -128);
        assert_eq!((r, b), (0, 0));
    }

    #[test]
    fn read_pixel_bgr_reverses_channels() {
        // v0.2.11: BGR (3-byte, reversed) must NOT fall through to the
        // packed-RGB fallback (which would swap R and B).
        use spa::param::video::VideoFormat as V;
        let mem = [1u8, 2, 3, 0];
        // BGR at ix=0: bytes are (B=1,G=2,R=3) -> (R,G,B) = (3,2,1)
        assert_eq!(read_pixel(&mem, V::BGR, 0, 4, 1, 1, 0, 0), (3, 2, 1));
    }

    #[test]
    fn read_pixel_i420_honours_stride_padding() {
        // v0.2.11: the U/V plane offsets must use the STRIDE, not the width.
        // w=4, h=2, stride=8 (padded): Y plane = 16 bytes, U plane starts at
        // base+16 (NOT base + w*h = base+8), V at base+16+(8/2)*(2/2)=base+20.
        use spa::param::video::VideoFormat as V;
        let w = 4usize;
        let h = 2usize;
        let stride = 8usize;
        let mut mem = vec![0u8; stride * h + (stride / 2) * (h / 2) * 2];
        // Y plane: row 0 = [128 x4, pad x4], row 1 = [128 x4, pad x4].
        for row in 0..h {
            for x in 0..stride {
                mem[row * stride + x] = if x < w { 128 } else { 77 }; // pad != 128
            }
        }
        // U plane (base+16): all u = 100 -> pre-offset 100-128 = -28.
        let u_base = stride * h;
        for i in 0..(stride / 2) * (h / 2) {
            mem[u_base + i] = 100;
        }
        // V plane (base+20): all v = 128 -> pre-offset 0.
        let v_base = u_base + (stride / 2) * (h / 2);
        for i in 0..(stride / 2) * (h / 2) {
            mem[v_base + i] = 128;
        }

        let (r, g, b) = read_pixel(&mem, V::I420, 0, stride, w, h, 0, 0);
        // y=128, u=-28, v=0 (BT.601, integer division truncates toward zero):
        //   r = 128 + 1402*0/1000            = 128
        //   g = 128 - (344*-28)/1000 - 0     = 128 - (-9) = 137
        //   b = 128 + 1772*-28/1000          = 128 + (-49) = 79
        assert_eq!((r, g, b), (128, 137, 79));

        // With the OLD (w*h) offsets the U base would land at byte 8 (row 1
        // of the Y plane: mem[8] = 128 -> u = 0 instead of -28) and the old
        // result would be (128,128,128) — this assertion is the regression
        // guard.
        let old_u_base = w * h;
        let old_u = mem[old_u_base] as i32 - 128; // row-1 Y byte -> 0, not -28
        assert_ne!(old_u, 100 - 128, "old offset must differ (guards the fix)");
    }
}
