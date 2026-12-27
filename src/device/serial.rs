//! Serial device — faithful port of module 51070 (CDC serial device):
//! `class extends 5503 + UsbProtocol(60895)`.
//!
//! Differences from the hid device (51545):
//!  * `connect` is SYNCHRONOUS: it builds the SerialPort and returns the
//!    `isOpen()` promise (port `SerialTransport::open` -> Result).
//!  * `setDeviceInfo(e,t,r,n,i)` takes FIVE args — the 5th is passed to
//!    `protocol.setDeviceInfo` which ignores it (60895 takes 4).
//!  * `getDeviceFullInfo` — same light parsing as 51545 but NO `setOpenUrl`.
//!  * `setSectionLED` / `setSyncScreen` — `this.writeWithoutResponse(t)` NOT
//!    awaited (fire-and-forget).
//!  * `setSyncScreenStatus(e)` / `turnOffLight()` — noop.

use std::sync::{Arc, Mutex};

use crate::protocol::usb::UsbProtocol;
use crate::protocol::SharedPacketId;
use crate::transport::serial::SerialTransport;

use super::{byte_at, join_decimal, to_hex, FullInfo};

pub struct SerialDevice {
    pub transport: Arc<SerialTransport>,
    state: Arc<crate::transport::SharedState>,
    pub protocol: UsbProtocol,
    /// 5503 `this.path` — OWNED BY THE DEVICE.  NOTE: 5503 sets `this.path = e`
    /// right after constructing the SerialPort and BEFORE `isOpen()`, so the
    /// path is set even when the open later fails (unlike 5786/55883 which set
    /// it only after a successful open).
    pub path: Mutex<String>,
    /// `this.isDongleChild` — false for serial devices.
    pub is_dongle_child: bool,
    /// 5503 never sets productId -> `getProductType()` -> "light".
    pub dev_type: String,
    pub id: Mutex<String>,
    pub uuid: Mutex<String>,
    pub version: Mutex<String>,
    pub lamps_amount: Mutex<i32>,
}

impl SerialDevice {
    pub fn new(state: Arc<crate::transport::SharedState>, packet_id: SharedPacketId) -> Self {
        Self {
            transport: Arc::new(SerialTransport::closed(state.clone())),
            state,
            protocol: UsbProtocol::new(packet_id),
            path: Mutex::new(String::new()),
            is_dongle_child: false,
            dev_type: String::new(),
            id: Mutex::new(String::new()),
            uuid: Mutex::new(String::new()),
            version: Mutex::new(String::new()),
            lamps_amount: Mutex::new(0),
        }
    }

    /// 5503 `connect(e)`: construct the SerialPort, set `this.path = e`,
    /// register handlers, then `isOpen()`.  The path is set BEFORE the open is
    /// attempted, so it is set even when the open fails.
    pub async fn connect(&mut self, path: &str) -> bool {
        *self.path.lock().unwrap() = path.to_string(); // this.path = e (before open)
        match SerialTransport::open(path, self.state.clone()) {
            Ok(t) => {
                self.transport = Arc::new(t);
                true
            }
            Err(_) => false,
        }
    }

    /// 51070 `getDeviceFullInfo()` — light parsing, NO setOpenUrl.
    pub async fn get_device_full_info(&self) -> Result<FullInfo, String> {
        let req = self.protocol.get_device_full_info()?;
        let t = self.transport.write(&req).await;
        let r = js_slice(&t, 5, 8);
        let version = join_decimal(&[byte_at(&t, 21), byte_at(&t, 22), byte_at(&t, 23)]);
        let id = to_hex(&r);
        let uuid = to_hex(&js_slice(&t, 12, 20));
        let display_size = byte_at(&t, 8) as i32;
        let lamps_amount = byte_at(&t, 11) as i32;

        *self.id.lock().unwrap() = id.clone();
        *self.uuid.lock().unwrap() = uuid.clone();
        *self.version.lock().unwrap() = version.clone();
        *self.lamps_amount.lock().unwrap() = lamps_amount;

        Ok(FullInfo {
            id,
            uuid,
            version,
            display_size,
            lamps_amount,
            location: None,
            installation_method: None,
            wire_map: None,
            edge_number: None,
            white_color_driver: None,
            mac: None,
        })
    }

    /// 51070 `setDeviceInfo(e,t,r,n,i)` — 5 args, 5th ignored by 60895.
    pub async fn set_device_info(&self, e: i32, t: i32, r: i32, n: i32) -> Result<u8, String> {
        let req = self.protocol.set_device_info(e, t, r, n)?;
        let resp = self.transport.write(&req).await;
        Ok(byte_at(&resp, 4))
    }

    /// 51070 `setSectionLED(e)` — NOT awaited (fire-and-forget).
    pub fn set_section_led(&self, e: &[i32]) {
        if let Ok(req) = self.protocol.set_section_led(e) {
            self.transport.issue(&req);
        }
    }

    /// 51070 `setSyncScreen(e)` — NOT awaited (fire-and-forget).
    pub fn set_sync_screen(&self, e: &[i32]) {
        if let Ok(req) = self.protocol.set_sync_screen(e) {
            self.transport.issue(&req);
        }
    }

    /// Fire-and-forget sync-path variant used by the engine's `O` when
    /// version > 1.0.2 (`e.setSyncScreen(v)` not awaited).
    pub fn issue_set_sync_screen(&self, e: &[i32]) {
        self.set_sync_screen(e);
    }

    /// Fire-and-forget sync-path `setSectionLED`.
    pub fn issue_set_section_led(&self, e: &[i32]) {
        self.set_section_led(e);
    }

    /// 51070 `setSyncScreenStatus(e)` — noop.
    pub async fn set_sync_screen_status(&self, _e: bool) {}

    /// 51070 `turnOffLight()` — noop.
    #[allow(dead_code)]
    pub async fn turn_off_light(&self) {}

    /// 51070 `getDeviceUUID()` — write(getDeviceUUID).slice(5,13).hex.
    #[allow(dead_code)]
    pub async fn get_device_uuid(&self) -> String {
        if let Ok(req) = self.protocol.get_device_uuid() {
            let resp = self.transport.write(&req).await;
            let uuid = to_hex(&js_slice(&resp, 5, 13));
            *self.uuid.lock().unwrap() = uuid.clone();
            return uuid;
        }
        String::new()
    }

    /// 5503 `disconnect()` — close, null the port, clear dataList, true.
    pub fn disconnect(&self) -> bool {
        self.transport.disconnect()
    }
}

use super::hid::js_slice;

#[cfg(test)]
mod tests {
    #[test]
    fn noop_methods_compile() {
        // setSyncScreenStatus / turnOffLight are noops (smoke only).
    }
}
