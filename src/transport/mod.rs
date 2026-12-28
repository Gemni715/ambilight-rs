//! Transport layer — faithful ports of the three base classes:
//!
//!  * module 5786   hid base      (LIGHT / keyboard / mouse over hidraw;
//!    frames start with "RB" or "SC")
//!  * module 5503   serial base   (CDC serial; frames start with "RB" ONLY)
//!  * module 55883  hid RB base   (BLE / dongle over hidraw; "RB" frames with
//!    partial-read merge into the last element)
//!
//! Common contract (confirmed against Linux kernel `hidraw.c` and the JS
//! node-hid wrappers):
//!  * hidraw WRITE: the first buffer byte must be the report number (there is
//!    no report ID in these descriptors, so node-hid prepends 0x00) and the
//!    payload is chunked to <= 64 bytes -> 65-byte writes.
//!  * hidraw READ: one raw report per read(); frames start with "RB"/"SC".
//!  * `dataList`: every received frame is pushed (or merged, for 55883); the
//!    write paths match responses against the request by a packet-id byte and
//!    return the default value when no match is found.
//!
//! Default values:
//!  * 5786 / 5503 / 55883 `write`  -> `Buffer.alloc(50, 4)`  (50 x 0x04)
//!  * 55883 `writeWithoutResponse` -> `new Array(50).fill(0)` (50 x 0x00)

pub mod hid;
pub mod hidrb;
pub mod serial;

use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// `this.delay = 200` in all three base classes.
pub const DELAY_MS: u64 = 200;

/// Maximum retained `dataList` entries (stability cap — see `push_data`).
pub const MAX_DATA_LIST: usize = 512;

/// `Buffer.alloc(50, 4)` — the default response value.
pub fn default_value() -> Vec<u8> {
    vec![4u8; 50]
}

/// `new Array(50).fill(0)` — the 55883 writeWithoutResponse default.
pub fn zero50() -> Vec<u8> {
    vec![0u8; 50]
}

/// The `reportSyncScreen` event payload:
/// `{status: Boolean(readUInt8(6)), path, uuid}`.
#[derive(Debug, Clone)]
pub struct ReportSyncScreen {
    pub status: bool,
    pub path: String,
    pub uuid: String,
}

/// Events emitted by the transports (the UI in the original listens to these;
/// the headless port logs them).
#[derive(Debug, Clone)]
pub enum TransportEvent {
    ReportSyncScreen(ReportSyncScreen),
    /// 55883 emits `donglePause(true)` before writing an "RB" request whose
    /// byte 4 is not 0.
    DonglePause(bool),
    /// Emitted when the device disappears (node-hid "error" / serial "close").
    Disconnected(String),
    /// 64025 emits `dongleScan(true)` when a dongle connects (the UI starts the
    /// children poller); `false` stops it.  Emitted by the connect manager, not
    /// by a transport, but carried on the same channel.
    DongleScan(bool),
}

pub type EventTx = mpsc::UnboundedSender<TransportEvent>;

/// State shared between the reader thread and the write paths.
pub struct SharedState {
    pub data_list: Mutex<Vec<Vec<u8>>>,
    pub uuid: Mutex<String>,
    pub path: Mutex<String>,
    pub events: EventTx,
}

impl SharedState {
    pub fn new(events: EventTx) -> Arc<Self> {
        Arc::new(Self {
            data_list: Mutex::new(Vec::new()),
            uuid: Mutex::new(String::new()),
            path: Mutex::new(String::new()),
            events,
        })
    }

    /// Stability cap (documented deviation): the original `dataList` grows
    /// unbounded — a multi-day session accumulates every received frame.
    /// `find` only ever matches the packet-id byte of a recent response, so
    /// dropping the oldest entries is behaviourally invisible.
    pub fn push_data(&self, frame: &[u8]) {
        let mut list = self.data_list.lock().unwrap();
        if list.len() >= MAX_DATA_LIST {
            let excess = list.len() - MAX_DATA_LIST + 1;
            list.drain(..excess);
        }
        list.push(frame.to_vec());
    }

    pub fn clear_data(&self) {
        self.data_list.lock().unwrap().clear();
    }

    pub fn set_path(&self, path: &str) {
        *self.path.lock().unwrap() = path.to_string();
    }

    pub fn get_path(&self) -> String {
        self.path.lock().unwrap().clone()
    }

    pub fn set_uuid(&self, uuid: &str) {
        *self.uuid.lock().unwrap() = uuid.to_string();
    }

    pub fn emit(&self, ev: TransportEvent) {
        let _ = self.events.send(ev);
    }
}

/// node-hid `d(e)`: `[0x00]` prefix + payload — the hidraw write contract
/// (first byte = report number, payload <= 64 bytes -> 65-byte write).
pub fn prefixed(chunk: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(chunk.len() + 1);
    v.push(0x00);
    v.extend_from_slice(chunk);
    v
}

/// node-hid `f(e, t)`: split `e` into chunks of at most `t` bytes.
pub fn chunks(data: &[u8], size: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut n = 0;
    while n < data.len() {
        let end = (n + size).min(data.len());
        out.push(&data[n..end]);
        n = end;
    }
    out
}

/// Raw `libc::write` to an fd; returns Err on failure (the JS wrappers swallow
/// write errors into their catch branches).
pub fn write_fd(fd: i32, buf: &[u8]) -> Result<(), String> {
    // Robustness (documented deviation): loop over short writes and retry on
    // EINTR.  hidraw writes of <= 65 bytes are atomic in practice, so this is
    // invisible in normal operation but strictly safer (the single-write port
    // would drop the tail of a short write and surface EINTR as an error).
    let mut off = 0usize;
    while off < buf.len() {
        let n = unsafe {
            libc::write(
                fd,
                buf.as_ptr().add(off) as *const libc::c_void,
                buf.len() - off,
            )
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(format!("write: {}", e));
        }
        off += n as usize;
    }
    Ok(())
}

/// What the hidraw reader loop should do after a `libc::read` result.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadAction {
    /// `n` bytes were read — process `buf[..n]` and keep reading.
    Data(usize),
    /// The syscall was interrupted by a signal (`EINTR`) — the device is
    /// STILL present; retry the read.  Treating EINTR as "device gone"
    /// emitted a spurious `Disconnected` and dropped the device from the
    /// registry on every signal (v0.2.11 fix).
    Retry,
    /// EOF (`n == 0`) or a real error — the device is gone; stop.
    Gone,
}

/// Classify a `libc::read` result for the hidraw reader loops.
///
/// Rules:
///
///  * `n > 0` — a frame was read -> [`ReadAction::Data`].
///  * `n == 0` — EOF: hidraw reports device removal as a zero-length read ->
///    [`ReadAction::Gone`].
///  * `n < 0` with `EINTR` — interrupted by a signal (e.g. tokio's
///    SIGTERM/SIGINT handler) -> [`ReadAction::Retry`].
///  * any other `n < 0` (ENODEV, EIO, …) — real error -> [`ReadAction::Gone`].
pub fn hid_read_action(n: isize, errno: i32) -> ReadAction {
    if n > 0 {
        ReadAction::Data(n as usize)
    } else if n == 0 {
        ReadAction::Gone
    } else if errno == libc::EINTR {
        ReadAction::Retry
    } else {
        ReadAction::Gone
    }
}

/// 5786/55883 data handler: `"RB"` or `"SC"` header check + `readUInt8(4)`
/// guard.  Frames shorter than 5 bytes throw inside `readUInt8(4)` and are
/// NOT pushed (faithful).  When byte 4 is 241, `reportSyncScreen` is emitted
/// (needs len >= 7, otherwise the handler throws and the frame is not pushed).
pub fn handle_hid_frame(state: &Arc<SharedState>, frame: &[u8]) {
    if frame.len() < 2 {
        return;
    }
    let head = &frame[..2];
    if head != b"RB" && head != b"SC" {
        return;
    }
    if frame.len() < 5 {
        // readUInt8(4) throws -> handler throws -> not pushed
        return;
    }
    if frame[4] == 241 {
        if frame.len() < 7 {
            // readUInt8(6) throws -> handler throws -> not pushed
            return;
        }
        let status = frame[6] != 0; // Boolean(readUInt8(6))
        let path = state.get_path();
        let uuid = state.uuid.lock().unwrap().clone();
        state.emit(TransportEvent::ReportSyncScreen(ReportSyncScreen {
            status,
            path,
            uuid,
        }));
    }
    state.push_data(frame);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_read_action_classifies_results() {
        // Data frames keep the loop going.
        assert_eq!(hid_read_action(5, 0), ReadAction::Data(5));
        assert_eq!(hid_read_action(1024, 0), ReadAction::Data(1024));
        // EOF (hidraw reports removal as a zero-length read) -> gone.
        assert_eq!(hid_read_action(0, 0), ReadAction::Gone);
        // EINTR -> retry (v0.2.11: a signal must NOT look like a disconnect).
        assert_eq!(hid_read_action(-1, libc::EINTR), ReadAction::Retry);
        // Real errors -> gone.
        assert_eq!(hid_read_action(-1, libc::ENODEV), ReadAction::Gone);
        assert_eq!(hid_read_action(-1, libc::EIO), ReadAction::Gone);
        assert_eq!(hid_read_action(-1, 0), ReadAction::Gone);
    }
}
