//! HID device — faithful port of module 51545 (hid device for LIGHT /
//! keyboard / mouse): `class extends 5786 + UsbProtocol(60895) +
//! KbProtocol(82553)`.
//!
//! PRODUCT-ID QUIRK (module 5786 `connect(path, productId)`): only the hid
//! base stores `this.productId = t` inside its `connect` try-block.  The
//! serial / ble / dongle bases never set it, so `getProductType()` returns
//! "light" for them (64025 reads `currentDevice.productId`, which is
//! `undefined` -> default branch).  This device is the ONLY one that carries
//! `product_id`; the port models it as `Option<u16>` set by `connect`.
//!
//! `getDeviceFullInfo` branches:
//!
//!  * keyboard / mouse (productId === KEYBOARD_PID || MOUSE_PID):
//!    uuid  = (getDeviceUUID response).slice(5,55).hex
//!    id    = verify(uuidBytes, activationBytes)
//!    ? (getActivationCode response).slice(5,11).hex
//!    : Buffer.alloc(3,4).hex        // "040404"
//!    version = "9.9.9", lampsAmount = 0, displaySize = 0.
//!
//!  * light:
//!    write(getDeviceFullInfo) ->
//!    id          = resp.slice(5,8).hex
//!    version     = [resp[21],resp[22],resp[23]].join(".")
//!    uuid        = resp.slice(12,20).hex
//!    displaySize = resp[8]
//!    lampsAmount = resp[11]
//!    then sleep(80) + write(setOpenUrl(0))   (awaisted, result kept).

use std::sync::{Arc, Mutex};

use std::time::Duration;
use tokio::time::sleep;

use crate::color::Color;
use crate::protocol::kb::KbProtocol;
use crate::protocol::usb::UsbProtocol;
use crate::protocol::SharedPacketId;
use crate::transport::hid::HidTransport;

use super::{byte_at, join_decimal, to_hex, FullInfo, KEYBOARD_PID, MOUSE_PID};

pub struct HidDevice {
    /// 5786 transport.  Replaceable: `connect` re-opens it; a failed open
    /// leaves a closed transport (fd = -1) whose `write` returns the default
    /// value — faithful to `device === null` + catch -> defaultValue.
    pub transport: Arc<HidTransport>,
    state: Arc<crate::transport::SharedState>,
    /// 60895 USB protocol (light / section LED / device info).
    pub protocol: UsbProtocol,
    /// 82553 KB protocol (uuid / activation / keyboard effects).
    pub kb_protocol: KbProtocol,
    /// 5786 `this.path` — OWNED BY THE DEVICE, set inside `connect` after a
    /// successful open (`this.path = e`).
    pub path: Mutex<String>,
    /// 5786 `this.productId` — ONLY this device class sets it.
    pub product_id: Option<u16>,
    /// `this.isDongleChild` — false for hid devices.
    pub is_dongle_child: bool,
    /// Set by the conn manager (`this.currentDevice.type = r`).
    pub dev_type: String,
    pub id: Mutex<String>,
    pub uuid: Mutex<String>,
    pub version: Mutex<String>,
    pub lamps_amount: Mutex<i32>,
}

impl HidDevice {
    pub fn new(state: Arc<crate::transport::SharedState>, packet_id: SharedPacketId) -> Self {
        Self {
            transport: Arc::new(HidTransport::closed(state.clone())),
            state,
            protocol: UsbProtocol::new(packet_id.clone()),
            kb_protocol: KbProtocol::new(packet_id),
            path: Mutex::new(String::new()),
            product_id: None,
            is_dongle_child: false,
            dev_type: String::new(),
            id: Mutex::new(String::new()),
            uuid: Mutex::new(String::new()),
            version: Mutex::new(String::new()),
            lamps_amount: Mutex::new(0),
        }
    }

    /// 5786 `connect(e, t)`:
    /// ```js
    /// try { this.productId = t; this.device = await HIDAsync.open(e);
    ///       this.path = e; ...; return true }
    /// catch { return false }
    /// ```
    /// `this.path` is set AFTER the open succeeds (inside the try).  The
    /// reader thread + data handler live inside the transport.
    pub async fn connect(&mut self, path: &str, product_id: Option<u16>) -> bool {
        self.product_id = product_id; // set BEFORE open (inside the try)
        match HidTransport::open(path, self.state.clone()) {
            Ok(t) => {
                self.transport = Arc::new(t);
                *self.path.lock().unwrap() = path.to_string(); // this.path = e
                true
            }
            Err(_) => false,
        }
    }

    fn is_kb_or_mouse(&self) -> bool {
        self.product_id == Some(KEYBOARD_PID) || self.product_id == Some(MOUSE_PID)
    }

    /// 51545 `getDeviceFullInfo()` — exact branch structure above.
    pub async fn get_device_full_info(&self) -> Result<FullInfo, String> {
        if self.is_kb_or_mouse() {
            let e = self.kb_protocol.get_device_uuid()?;
            let t = self.transport.write(&e).await;
            let r = self.kb_protocol.get_activation_code()?;
            let n = self.transport.write(&r).await;

            let i = js_slice(&t, 5, 55);
            let o = js_slice(&n, 5, 55);
            let s = to_hex(&i); // uuid

            // verify(uuidBytes, activationBytes) ? slice(5,11).hex : "040404"
            let u = if crate::verify::verify(&i, &o) {
                js_slice(&n, 5, 11)
            } else {
                vec![4u8; 3]
            };
            let id = to_hex(&u);

            *self.id.lock().unwrap() = id.clone();
            *self.uuid.lock().unwrap() = s.clone();
            *self.version.lock().unwrap() = "9.9.9".to_string();
            *self.lamps_amount.lock().unwrap() = 0;

            return Ok(FullInfo {
                id,
                uuid: s,
                version: "9.9.9".to_string(),
                display_size: 0,
                lamps_amount: 0,
                location: None,
                installation_method: None,
                wire_map: None,
                edge_number: None,
                white_color_driver: None,
                mac: None,
            });
        }

        let e = self.protocol.get_device_full_info()?;
        let t = self.transport.write(&e).await;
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

        sleep(Duration::from_millis(80)).await;
        let f = self.protocol.set_open_url(0)?;
        let _ = self.transport.write(&f).await;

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

    /// 51545 `setDeviceInfo(e,t,r,n)` -> `(await write(setDeviceInfo)).readUInt8(4)`.
    pub async fn set_device_info(&self, e: i32, t: i32, r: i32, n: i32) -> Result<u8, String> {
        let req = self.protocol.set_device_info(e, t, r, n)?;
        let resp = self.transport.write(&req).await;
        Ok(byte_at(&resp, 4))
    }

    /// 51545 `setSectionLED(e)` — kb/mouse -> kb static color (write w/o resp);
    /// light -> USB setSectionLED (write w/o resp).  AWAITED by the original
    /// (the sync engine awaits it), but the resolved value is unused.
    pub async fn set_section_led(&self, e: &[i32]) -> Vec<u8> {
        if self.is_kb_or_mouse() {
            let t = *e.get(1).unwrap_or(&0);
            let r = *e.get(2).unwrap_or(&0);
            let n = *e.get(3).unwrap_or(&0);
            let req = self
                .kb_protocol
                .set_static_color(t, r, n)
                .unwrap_or_default();
            self.transport.write_without_response(&req).await
        } else {
            let req = self.protocol.set_section_led(e).unwrap_or_default();
            self.transport.write_without_response(&req).await
        }
    }

    /// 51545 `setSyncScreen(e)` — ALWAYS the USB protocol (no kb branch).
    pub async fn set_sync_screen(&self, e: &[i32]) -> Vec<u8> {
        let req = self.protocol.set_sync_screen(e).unwrap_or_default();
        self.transport.write_without_response(&req).await
    }

    /// Fire-and-forget sync-path variant (the original's `O` issues
    /// `setSyncScreen`/`setSectionLED` without awaiting when version > 1.0.2).
    pub fn issue_set_sync_screen(&self, e: &[i32]) {
        if let Ok(req) = self.protocol.set_sync_screen(e) {
            self.transport.issue(&req);
        }
    }

    /// Fire-and-forget sync-path `setSectionLED`.
    pub fn issue_set_section_led(&self, e: &[i32]) {
        if let Ok(req) = self.protocol.set_section_led(e) {
            self.transport.issue(&req);
        }
    }

    /// 51545 `setSyncScreenStatus(e)` — kb/mouse && e:
    /// write(kb.setStaticColor(0,0,0)) w/o resp -> sleep(20) ->
    /// write(kb.setSyncScreenStatus(e)) w/o resp.  Light -> noop.
    pub async fn set_sync_screen_status(&self, e: bool) {
        if self.is_kb_or_mouse() && e {
            if let Ok(req) = self.kb_protocol.set_static_color(0, 0, 0) {
                let _ = self.transport.write_without_response(&req).await;
            }
            sleep(Duration::from_millis(20)).await;
            let req = self.kb_protocol.set_sync_screen_status();
            let _ = self.transport.write_without_response(&req).await;
        }
    }

    /// 51545 `turnOffLight()` — kb/mouse: write(kb.setStaticColor(0,0,0))
    /// w/o resp -> readUInt8(5).  light: write(usb.turnOffLight()) ->
    /// readUInt8(5).
    pub async fn turn_off_light(&self) -> u8 {
        if self.is_kb_or_mouse() {
            let req = self
                .kb_protocol
                .set_static_color(0, 0, 0)
                .unwrap_or_default();
            let resp = self.transport.write_without_response(&req).await;
            return byte_at(&resp, 5);
        }
        match self.protocol.turn_off_light() {
            Ok(req) => {
                let resp = self.transport.write(&req).await;
                byte_at(&resp, 5)
            }
            Err(_) => 0,
        }
    }

    /// 51545 `excuteCustomLightEffect(e,t)` — kb protocol; `this.write(r)`
    /// NOT awaited (fire-and-forget).
    pub fn excute_custom_light_effect(&self, e: &[Color], t: i32) {
        if let Ok(req) = self.kb_protocol.excute_custom_light_effect(e, t) {
            self.transport.issue(&req);
        }
    }

    /// 51545 `customSingleColor(e,t,r)` — kb protocol; `this.write(n)` NOT
    /// awaited (fire-and-forget).
    pub fn custom_single_color(&self, r: i32, g: i32, b: i32) {
        if let Ok(req) = self.kb_protocol.custom_single_color(r, g, b) {
            self.transport.issue(&req);
        }
    }

    /// 51545 `getDeviceUUID()` (light) — write(getDeviceUUID).slice(5,13).hex.
    pub async fn get_device_uuid(&self) -> String {
        if let Ok(req) = self.protocol.get_device_uuid() {
            let resp = self.transport.write(&req).await;
            let uuid = to_hex(&js_slice(&resp, 5, 13));
            *self.uuid.lock().unwrap() = uuid.clone();
            return uuid;
        }
        String::new()
    }

    /// 51545 `getDeviceID()` — write(getDeviceID).slice(5,8).hex.
    #[allow(dead_code)]
    pub async fn get_device_id(&self) -> String {
        if let Ok(req) = self.protocol.get_device_id() {
            let resp = self.transport.write(&req).await;
            return to_hex(&js_slice(&resp, 5, 8));
        }
        String::new()
    }

    /// 51545 `getLampAmount()` — write(getLampAmount)[11].
    #[allow(dead_code)]
    pub async fn get_lamp_amount(&self) -> u8 {
        if let Ok(req) = self.protocol.get_lamp_amount() {
            let resp = self.transport.write(&req).await;
            return byte_at(&resp, 11);
        }
        0
    }

    /// 5786 `disconnect()` — close the transport (catch -> false).
    pub fn disconnect(&self) -> bool {
        self.transport.disconnect()
    }
}

/// JS `buf.slice(a, b)` — clamped, no panic.
pub fn js_slice(buf: &[u8], a: usize, b: usize) -> Vec<u8> {
    let start = a.min(buf.len());
    let end = b.min(buf.len()).max(start);
    buf[start..end].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_slice_clamps() {
        let v = vec![1u8, 2, 3];
        assert_eq!(js_slice(&v, 1, 2), vec![2]);
        assert_eq!(js_slice(&v, 5, 55), Vec::<u8>::new());
        assert_eq!(js_slice(&v, 1, 10), vec![2, 3]);
    }
}
