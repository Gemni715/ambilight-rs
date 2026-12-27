//! Serial transport — faithful port of module 5503 (CDC serial base).
//!
//! Open: `new SerialPort({path, baudRate: 115200, dataBits: 8, autoOpen: false})`
//! then `open(cb)` -> resolve `!err`.  The serialport-rs builder mirrors this
//! (defaults already match: DataBits::Eight); a 100 ms read timeout is set on
//! the reader clone so the background thread can observe the stop flag.
//!
//! Data handler: first 2 bytes must be "RB" (NO "SC" fallback — only "RB").
//! If `readUInt8(4) === 241` emit `reportSyncScreen {status, path, uuid}`
//! (len < 5 throws in `readUInt8(4)` -> not pushed; byte 4 === 241 with
//! len < 7 throws in `readUInt8(6)` -> not pushed), then push.
//!
//! `write`:
//!  * `null === serialport` -> resolve(default).  (The original falls
//!    through to `serialport.write` which throws a TypeError, but the
//!    promise is already resolved — same result.)
//!  * write the WHOLE request (no chunking), then `await sleep(200)`.
//!  * `const r = req.readUInt8(3)` — throws when len < 4 inside the async
//!    callback -> the write promise would never resolve (deviation: resolve
//!    with the default; unreachable in practice, all packets are >= 6 bytes).
//!  * Loop `for (e = 0; e < dataList.length; e++)`: on match
//!    `dataList.splice(e, 1)` + resolve(n) — splice during iteration SKIPS
//!    the next element; NO break (removes ALL matches, first resolve wins);
//!    always resolve(default) at the end (no-op once resolved).
//!
//! `writeWithoutResponse`: identical with `sleep(2)` instead of 200.
//!
//! `disconnect`: close -> `serialport = null`, `dataList = []`, resolve true.
//! The node-serialport "close" event also emits `disconnected`.

use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{default_value, SharedState, TransportEvent, DELAY_MS};

pub struct SerialTransport {
    state: Arc<SharedState>,
    port: Arc<Mutex<Option<Box<dyn serialport::SerialPort>>>>,
    stop: Arc<AtomicBool>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

impl SerialTransport {
    /// A CLOSED transport (port = None, no reader) — models `this.serialport`
    /// being null / closed after a failed open: `write` returns the default,
    /// `issue` is a no-op.
    pub fn closed(state: Arc<SharedState>) -> Self {
        Self {
            state,
            port: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(true)),
            reader: Mutex::new(None),
        }
    }

    pub fn open(path: &str, state: Arc<SharedState>) -> Result<Self, String> {
        let builder = serialport::new(path, 115200)
            .data_bits(serialport::DataBits::Eight)
            .timeout(Duration::from_millis(100));
        let port = builder.open().map_err(|e| format!("open {}: {e}", path))?;
        let reader = port
            .try_clone()
            .map_err(|e| format!("clone {}: {e}", path))?;
        state.set_path(path);
        let t = Self {
            state: state.clone(),
            port: Arc::new(Mutex::new(Some(port))),
            stop: Arc::new(AtomicBool::new(false)),
            reader: Mutex::new(None),
        };
        t.spawn_reader(reader);
        Ok(t)
    }

    fn spawn_reader(&self, mut reader: Box<dyn serialport::SerialPort>) {
        let state = self.state.clone();
        let stop = self.stop.clone();
        let handle = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match reader.read(&mut buf) {
                    Ok(0) => break, // EOF -> device gone
                    Ok(n) => handle_serial_frame(&state, &buf[..n]),
                    Err(e) => {
                        let kind = e.kind();
                        if kind == ErrorKind::TimedOut
                            || kind == ErrorKind::WouldBlock
                            || kind == ErrorKind::Interrupted
                        {
                            continue;
                        }
                        break; // real error -> device gone
                    }
                }
            }
            if !stop.load(Ordering::Relaxed) {
                // node-serialport "close" event: serialport = null,
                // dataList = [], emit disconnected.
                state.clear_data();
                state.emit(TransportEvent::Disconnected(state.get_path()));
            }
        });
        *self.reader.lock().unwrap() = Some(handle);
    }

    fn write_raw(&self, req: &[u8]) -> Result<(), String> {
        let mut guard = self.port.lock().unwrap();
        match guard.as_mut() {
            None => Err("port is null".to_string()),
            Some(port) => port.write_all(req).map_err(|e| e.to_string()),
        }
    }

    /// Shared implementation of `write` / `writeWithoutResponse`.
    async fn write_impl(&self, req: &[u8], delay_ms: u64) -> Vec<u8> {
        // `null === this.serialport` -> resolve(default) (the original's
        // fall-through TypeError is inconsequential: promise already resolved).
        if self.port.lock().unwrap().is_none() {
            return default_value();
        }
        if self.write_raw(req).is_err() {
            // write callback error -> resolve(default)
            return default_value();
        }
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        // `const r = req.readUInt8(3)` — throws when len < 4 inside the async
        // callback -> the promise would hang (deviation: resolve default).
        if req.len() < 4 {
            return default_value();
        }
        let r = req[3];
        let mut list = self.state.data_list.lock().unwrap();
        let mut found: Option<Vec<u8>> = None;
        let mut i = 0usize;
        while i < list.len() {
            let n = list[i].clone();
            if n.len() < 4 {
                // readUInt8(3) throws inside the async callback -> the
                // promise would hang (deviation: skip; unreachable in
                // practice — all pushed frames have len >= 5).
                i += 1;
                continue;
            }
            if n[3] == r {
                // splice(e, 1) during iteration: the element that shifts
                // into position i is SKIPPED (no decrement of i).
                list.remove(i);
                if found.is_none() {
                    found = Some(n);
                }
                // NO break — removes ALL matches; first resolve wins.
            }
            i += 1;
        }
        found.unwrap_or_else(default_value)
    }

    /// `write(e)` — 5503 semantics (200 ms delay).
    pub async fn write(&self, req: &[u8]) -> Vec<u8> {
        self.write_impl(req, DELAY_MS).await
    }

    /// `writeWithoutResponse(e)` — 5503 semantics (2 ms delay).
    pub async fn write_without_response(&self, req: &[u8]) -> Vec<u8> {
        self.write_impl(req, 2).await
    }

    /// Fire-and-forget issue used by the sync path: write the WHOLE request
    /// (no chunking — 5503 semantics) immediately.  The original issues these
    /// without awaiting the response (resolved value discarded), so the sleep
    /// + `find` are skipped — wire order identical and strictly sequential.
    pub fn issue(&self, req: &[u8]) {
        if self.write_raw(req).is_err() {
            // write error -> the original's callback resolves default; nothing
            // to do here (result discarded).
        }
    }

    /// `disconnect()` — close, null the port, clear dataList, resolve true.
    pub fn disconnect(&self) -> bool {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.reader.lock().unwrap().take() {
            let _ = h.join();
        }
        // Drop the port (closes the fd).
        *self.port.lock().unwrap() = None;
        self.state.clear_data();
        true
    }

    pub fn path(&self) -> String {
        self.state.get_path()
    }
}

impl Drop for SerialTransport {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// 5503 data handler — "RB" header ONLY (no "SC").
fn handle_serial_frame(state: &Arc<SharedState>, frame: &[u8]) {
    if frame.len() < 2 || &frame[..2] != b"RB" {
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

use super::ReportSyncScreen;
