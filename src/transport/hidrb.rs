//! hidraw RB transport — faithful port of module 55883 (hid base for
//! BLE / dongle devices).
//!
//! `write`:
//!  * `const t = req.readUInt8(4)` is OUTSIDE the try — a request shorter
//!    than 5 bytes rejects (the port returns Err).
//!  * payload chunked to <= 64 bytes, each chunk prefixed with `[0x00]`.
//!  * If the first 2 bytes are "RB" and `t !== 0`, emit `donglePause(true)`
//!    ONCE before the writes (also when the device is closed — the emit
//!    happens before `this.device.write` in the original).
//!  * `await sleep(200)`.
//!  * `dataList.find(resp.readUInt8(5) === t)` — a response shorter than 6
//!    bytes throws inside `readUInt8(5)` -> catch -> default.
//!  * `found && dataList.pop()` — QUIRK: pops the LAST element, not the
//!    found one.  Then `found || defaultValue(50 x 0x04)`.
//!
//! `writeWithoutResponse`:
//!  * same `t` read outside try, same chunking + donglePause, NO sleep.
//!  * `dataList.find(resp.readUInt8(3) === t)` — NO removal.
//!  * `found || new Array(50).fill(0)` — 50 ZEROS (not 0x04!).
//!
//! Data handler:
//!  * first 2 bytes "RB" -> push (NO length check — short frames are pushed).
//!  * otherwise -> merge into the LAST dataList element
//!    (`dataList[len-1] = concat(last, req)`).  When dataList is empty the
//!    original does `Buffer.concat([undefined, req])` which throws -> the
//!    chunk is dropped (port deviation: log + drop).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{
    chunks, default_value, hid_read_action, prefixed, write_fd, zero50, ReadAction, SharedState,
    TransportEvent, DELAY_MS,
};

pub struct HidRbTransport {
    state: Arc<SharedState>,
    fd: Arc<Mutex<i32>>,
    stop: Arc<AtomicBool>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

impl HidRbTransport {
    /// A CLOSED transport (fd = -1, no reader) — models `this.device === null`
    /// after a failed `connect`: `write`/`write_without_response` return their
    /// defaults, `issue` is a no-op.
    pub fn closed(state: Arc<SharedState>) -> Self {
        Self {
            state,
            fd: Arc::new(Mutex::new(-1)),
            stop: Arc::new(AtomicBool::new(true)),
            reader: Mutex::new(None),
        }
    }

    pub fn open(path: &str, state: Arc<SharedState>) -> Result<Self, String> {
        let fd = unsafe {
            libc::open(
                path.as_ptr() as *const libc::c_char,
                libc::O_RDWR | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(format!(
                "open {}: {}",
                path,
                std::io::Error::last_os_error()
            ));
        }
        state.set_path(path);
        let t = Self {
            state: state.clone(),
            fd: Arc::new(Mutex::new(fd)),
            stop: Arc::new(AtomicBool::new(false)),
            reader: Mutex::new(None),
        };
        t.spawn_reader();
        Ok(t)
    }

    fn spawn_reader(&self) {
        let state = self.state.clone();
        let fd = self.fd.clone();
        let stop = self.stop.clone();
        let handle = std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let fdv = *fd.lock().unwrap();
                if fdv < 0 {
                    break;
                }
                let mut pfd = libc::pollfd {
                    fd: fdv,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let r = unsafe { libc::poll(&mut pfd, 1, 100) };
                if r < 0 {
                    let e = std::io::Error::last_os_error();
                    if e.raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    break;
                }
                if r == 0 {
                    continue;
                }
                let n =
                    unsafe { libc::read(fdv, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                let errno = if n < 0 {
                    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
                } else {
                    0
                };
                match hid_read_action(n, errno) {
                    ReadAction::Data(len) => handle_rb_frame(&state, &buf[..len]),
                    ReadAction::Retry => continue, // signal — device still present
                    ReadAction::Gone => break,     // EOF or real error -> device gone
                }
            }
            if !stop.load(Ordering::Relaxed) {
                state.emit(TransportEvent::Disconnected(state.get_path()));
            }
        });
        *self.reader.lock().unwrap() = Some(handle);
    }

    /// `write(e)` — 55883 semantics.  Err only for `req.len() < 5` (the
    /// `readUInt8(4)` outside the try).
    pub async fn write(&self, req: &[u8]) -> Result<Vec<u8>, String> {
        if req.len() < 5 {
            return Err("readUInt8(4): index out of range".to_string());
        }
        let t = req[4];
        let fdv = *self.fd.lock().unwrap();

        // "RB" && t !== 0 -> donglePause(true), emitted even when closed.
        let emit_pause = req.len() >= 2 && &req[..2] == b"RB" && t != 0;

        if fdv < 0 {
            // device is null -> `this.device.write` throws -> catch -> default.
            if emit_pause {
                self.state.emit(TransportEvent::DonglePause(true));
            }
            return Ok(default_value());
        }

        // The original emits donglePause ONCE, before the write loop
        // (`"RB"===n && 0!==t && i.emit("donglePause",!0)` precedes the
        // chunk loop / single write).
        if emit_pause {
            self.state.emit(TransportEvent::DonglePause(true));
        }

        if req.len() > 64 {
            for chunk in chunks(req, 64) {
                if write_fd(fdv, &prefixed(chunk)).is_err() {
                    return Ok(default_value());
                }
            }
        } else if write_fd(fdv, &prefixed(req)).is_err() {
            return Ok(default_value());
        }
        tokio::time::sleep(Duration::from_millis(DELAY_MS)).await;

        let r = t;
        let mut list = self.state.data_list.lock().unwrap();
        // `const s = this.dataList.find(e => e.readUInt8(5) === t)` — a short
        // item makes readUInt8(5) throw inside find -> catch -> default.
        let mut found: Option<Vec<u8>> = None;
        for item in list.iter() {
            if item.len() < 6 {
                return Ok(default_value());
            }
            if item[5] == r {
                found = Some(item.clone());
                break;
            }
        }
        // `return s && this.dataList.pop(), s || this.defaultValue` — pop the
        // LAST element only when a match was found; return the found item.
        if let Some(item) = found {
            list.pop();
            return Ok(item);
        }
        Ok(default_value())
    }

    /// `writeWithoutResponse(e)` — 55883 semantics, no sleep, no removal,
    /// default is 50 ZEROS.
    pub async fn write_without_response(&self, req: &[u8]) -> Result<Vec<u8>, String> {
        if req.len() < 5 {
            return Err("readUInt8(4): index out of range".to_string());
        }
        let t = req[4];
        let fdv = *self.fd.lock().unwrap();

        let emit_pause = req.len() >= 2 && &req[..2] == b"RB" && t != 0;

        if fdv < 0 {
            if emit_pause {
                self.state.emit(TransportEvent::DonglePause(true));
            }
            return Ok(zero50());
        }

        if req.len() > 64 {
            if emit_pause {
                self.state.emit(TransportEvent::DonglePause(true));
            }
            for chunk in chunks(req, 64) {
                if write_fd(fdv, &prefixed(chunk)).is_err() {
                    return Ok(zero50());
                }
            }
        } else {
            if emit_pause {
                self.state.emit(TransportEvent::DonglePause(true));
            }
            if write_fd(fdv, &prefixed(req)).is_err() {
                return Ok(zero50());
            }
        }

        let list = self.state.data_list.lock().unwrap();
        // NOTE: faithful to the JS `find` (no removal from dataList).
        for item in list.iter() {
            if item.len() < 4 {
                // readUInt8(3) throws inside find -> catch -> 50 zeros
                return Ok(zero50());
            }
            if item[3] == t {
                return Ok(item.clone());
            }
        }
        Ok(zero50())
    }

    /// Fire-and-forget issue used by the sync path (`setSyncScreen`,
    /// `setSectionLED` on BLE/dongle): emits `donglePause(true)` once (when
    /// "RB" and byte 4 != 0) then chunked `[0x00]`-prefixed writes.  The
    /// original does not await these and discards the result, so the sleep +
    /// `find` are skipped — wire order identical and strictly sequential.
    pub fn issue(&self, req: &[u8]) {
        let t = if req.len() >= 5 { req[4] } else { 0 };
        let fdv = *self.fd.lock().unwrap();
        let emit_pause = req.len() >= 2 && &req[..2] == b"RB" && t != 0;
        if emit_pause {
            self.state.emit(TransportEvent::DonglePause(true));
        }
        if fdv < 0 {
            return;
        }
        if req.len() > 64 {
            for chunk in chunks(req, 64) {
                if write_fd(fdv, &prefixed(chunk)).is_err() {
                    return;
                }
            }
        } else {
            let _ = write_fd(fdv, &prefixed(req));
        }
    }

    pub fn disconnect(&self) -> bool {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.reader.lock().unwrap().take() {
            let _ = h.join();
        }
        let fdv = *self.fd.lock().unwrap();
        *self.fd.lock().unwrap() = -1;
        if fdv >= 0 {
            unsafe { libc::close(fdv) };
        }
        true
    }

    pub fn path(&self) -> String {
        self.state.get_path()
    }
}

impl Drop for HidRbTransport {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// 55883 data handler.
fn handle_rb_frame(state: &Arc<SharedState>, frame: &[u8]) {
    if frame.len() >= 2 && &frame[..2] == b"RB" {
        state.push_data(frame);
        return;
    }
    // Partial read: merge into the LAST dataList element.
    let mut list = state.data_list.lock().unwrap();
    if list.is_empty() {
        // Buffer.concat([undefined, req]) throws in the original -> the
        // handler throws -> the chunk is dropped.  Port deviation: log + drop.
        tracing::warn!(
            "hidrb: partial data with empty dataList — dropped (original throws RangeError)"
        );
        return;
    }
    if let Some(last) = list.last_mut() {
        last.extend_from_slice(frame);
    }
}
