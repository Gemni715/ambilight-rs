//! hidraw transport — faithful port of module 5786 (hid base for
//! LIGHT / keyboard / mouse).
//!
//! `write`:
//!  * `!device` -> return `Buffer.alloc(50, 4)` (50 x 0x04).
//!  * payload chunked to <= 64 bytes, each chunk prefixed with `[0x00]`
//!    (65-byte hidraw writes).
//!  * `await sleep(200)`.
//!  * `dataList.find(resp.readUInt8(3) === req.readUInt8(3))` — NO removal.
//!    A response shorter than 4 bytes throws inside `readUInt8(3)` -> catch
//!    -> default.  (Unreachable in practice: the data handler only pushes
//!    frames with len >= 5.)
//!  * `n || defaultValue`.
//!
//! `writeWithoutResponse`: same but NO sleep, same find, same default.
//!
//! Data handler: first 2 bytes "RB" or "SC" -> if `readUInt8(4) === 241`
//! emit `reportSyncScreen {status: Boolean(readUInt8(6)), path, uuid}`, then
//! push (frames with len < 5 throw in `readUInt8(4)` -> not pushed).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{
    chunks, default_value, handle_hid_frame, hid_read_action, prefixed, write_fd, ReadAction,
    SharedState, TransportEvent, DELAY_MS,
};

pub struct HidTransport {
    state: Arc<SharedState>,
    /// Raw hidraw fd; -1 once closed.
    fd: Arc<Mutex<i32>>,
    stop: Arc<AtomicBool>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

impl HidTransport {
    /// A CLOSED transport (fd = -1, no reader) — models `this.device === null`
    /// after a failed `connect`: `write` returns the default value, `issue`
    /// is a no-op, `disconnect` returns true.
    pub fn closed(state: Arc<SharedState>) -> Self {
        Self {
            state,
            fd: Arc::new(Mutex::new(-1)),
            stop: Arc::new(AtomicBool::new(true)),
            reader: Mutex::new(None),
        }
    }

    /// `connect(path)`: open the hidraw device and start the reader thread.
    pub fn open(path: &str, state: Arc<SharedState>) -> Result<Self, String> {
        let fd = unsafe {
            libc::open(
                path.as_ptr() as *const libc::c_char,
                libc::O_RDWR | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            let mut msg = format!("open {}: {}", path, err);
            // Actionable hint: hidraw nodes are root:input 0660 on most distros
            // (and uaccess ACLs are frequently missing).  The original app on
            // Windows never hits this because the driver ACLs are per-session;
            // on Linux the user must be in the `input` group or the udev rule
            // must grant access.  Surfaced via the registrar's warn log.
            if err.raw_os_error() == Some(libc::EACCES) || err.raw_os_error() == Some(libc::EPERM) {
                msg.push_str(
                    " — permission denied: add the user to the 'input' group \
                     (sudo usermod -aG input $USER) and log in again, or install \
                     udev/99-robobloq.rules and re-plug the device",
                );
            }
            return Err(msg);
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
                    continue; // timeout
                }
                let n =
                    unsafe { libc::read(fdv, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                let errno = if n < 0 {
                    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
                } else {
                    0
                };
                match hid_read_action(n, errno) {
                    ReadAction::Data(len) => handle_hid_frame(&state, &buf[..len]),
                    ReadAction::Retry => continue, // signal — device still present
                    ReadAction::Gone => break,     // EOF or real error -> device gone
                }
            }
            // node-hid "error" event -> emit disconnected (only when the exit
            // was NOT an explicit disconnect).
            if !stop.load(Ordering::Relaxed) {
                state.emit(TransportEvent::Disconnected(state.get_path()));
            }
        });
        *self.reader.lock().unwrap() = Some(handle);
    }

    fn is_open(&self) -> bool {
        *self.fd.lock().unwrap() >= 0
    }

    /// `write(e)` — 5786 semantics.
    pub async fn write(&self, req: &[u8]) -> Vec<u8> {
        let fdv = *self.fd.lock().unwrap();
        if fdv < 0 {
            // !this.device -> return defaultValue
            return default_value();
        }
        // Chunk + prefix writes; any write error -> catch -> default.
        if req.len() > 64 {
            for chunk in chunks(req, 64) {
                if write_fd(fdv, &prefixed(chunk)).is_err() {
                    return default_value();
                }
            }
        } else if write_fd(fdv, &prefixed(req)).is_err() {
            return default_value();
        }
        tokio::time::sleep(Duration::from_millis(DELAY_MS)).await;
        // `const r = e.readUInt8(3)` — throws when len < 4 -> catch -> default.
        if req.len() < 4 {
            return default_value();
        }
        let r = req[3];
        let list = self.state.data_list.lock().unwrap();
        for item in list.iter() {
            if item.len() < 4 {
                // readUInt8(3) throws inside find -> catch -> default
                return default_value();
            }
            if item[3] == r {
                return item.clone();
            }
        }
        default_value()
    }

    /// `writeWithoutResponse(e)` — 5786 semantics, no sleep, no removal.
    pub async fn write_without_response(&self, req: &[u8]) -> Vec<u8> {
        let fdv = *self.fd.lock().unwrap();
        if fdv < 0 {
            return default_value();
        }
        if req.len() > 64 {
            for chunk in chunks(req, 64) {
                if write_fd(fdv, &prefixed(chunk)).is_err() {
                    return default_value();
                }
            }
        } else if write_fd(fdv, &prefixed(req)).is_err() {
            return default_value();
        }
        if req.len() < 4 {
            return default_value();
        }
        let r = req[3];
        let list = self.state.data_list.lock().unwrap();
        for item in list.iter() {
            if item.len() < 4 {
                return default_value();
            }
            if item[3] == r {
                return item.clone();
            }
        }
        default_value()
    }

    /// Fire-and-forget issue used by the sync path (`setSyncScreen`,
    /// `setSectionLED`, `excuteCustomLightEffect`, `customSingleColor`):
    /// chunk <= 64 with the `[0x00]` prefix and write immediately.  The
    /// original issues these without awaiting the response (and the resolved
    /// value is discarded), so the sleep + `find` are skipped here — the wire
    /// order is identical and strictly sequential.
    pub fn issue(&self, req: &[u8]) {
        let fdv = *self.fd.lock().unwrap();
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

    /// `disconnect()` — close the device; returns true (catch -> false).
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

impl Drop for HidTransport {
    fn drop(&mut self) {
        self.disconnect();
    }
}
