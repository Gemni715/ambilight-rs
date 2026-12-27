//! BLE device — faithful port of module 73914 (BLE device):
//! `class extends 55883 + RbProtocol(62564)`.
//!
//! `getDeviceFullInfo` (EXACT):
//!  * write(getDeviceFullInfo) -> t
//!  * id          = t.slice(15,19).hex
//!  * mac         = Array.from(t.slice(6,12));  uuid = mac.hex
//!  * version     = [t[12],t[13],t[14]].join(".")   (DECIMAL; undefined -> "")
//!  * displaySize = t[8];  lampsAmount = t[20]
//!  * location    = bleLocationConvert(t[21])
//!  * edgeNumber  = t[22];  installationMethod = t[23]
//!  * wireMap     = bleWireMapConvert(t[24]);  whiteColorDriver = t[30]
//!  * then sleep(80) + write(setOpenUrl(mac, 0))   (awaisted, result kept)
//!
//! `setSectionLED(e)` picks e[1..3] when len > 3 else e[0..2] (UI path).
//! `setSyncScreen(colors, cols, rows, cols, rows)` — RB protocol, flat RGB
//! triples of 3.  `setSyncScreenStatus` / `setSectionLED` / `setSyncScreen`
//! use `writeWithoutResponse` NOT awaited (fire-and-forget).

use std::sync::{Arc, Mutex};

use tokio::time::sleep;
use std::time::Duration;

use crate::protocol::rb::RbProtocol;
use crate::protocol::SharedPacketId;
use crate::transport::hidrb::HidRbTransport;

use super::{
    ble_location_convert, ble_wire_map_convert, byte_at, join_decimal_opt, to_hex, FullInfo,
    DongleChild,
};
use super::hid::js_slice;

pub struct BleDevice {
    pub transport: Arc<HidRbTransport>,
    state: Arc<crate::transport::SharedState>,
    pub protocol: RbProtocol,
    /// 55883 `this.path` — OWNED BY THE DEVICE, set inside `connect` after a
    /// successful open.  For dongle children it is overwritten with the child
    /// MAC hex in `Fe()` (`b.path = macHex`).
    pub path: Mutex<String>,
    /// MAC — set by `getDeviceFullInfo` (or by `Fe()` for dongle children);
    /// every RB command needs it.
    pub mac: Mutex<Vec<u8>>,
    /// `this.isDongleChild` — true only for dongle children.
    pub is_dongle_child: bool,
    /// 55883 never sets productId -> `getProductType()` -> "light".
    pub dev_type: String,
    pub id: Mutex<String>,
    pub uuid: Mutex<String>,
    pub version: Mutex<String>,
    pub lamps_amount: Mutex<i32>,
}

impl BleDevice {
    pub fn new(state: Arc<crate::transport::SharedState>, packet_id: SharedPacketId) -> Self {
        Self {
            transport: Arc::new(HidRbTransport::closed(state.clone())),
            state,
            protocol: RbProtocol::new(packet_id),
            path: Mutex::new(String::new()),
            mac: Mutex::new(Vec::new()),
            is_dongle_child: false,
            dev_type: String::new(),
            id: Mutex::new(String::new()),
            uuid: Mutex::new(String::new()),
            version: Mutex::new(String::new()),
            lamps_amount: Mutex::new(0),
        }
    }

    /// DONGLE-CHILD constructor (`Fe()` does `b = cloneDeep(dongleDevice)`
    /// then overwrites the child fields).  The port shares the parent dongle's
    /// `Arc<HidRbTransport>` — wire-level faithful (same fd, same dataList,
    /// same chunking/prefixing) and a documented deviation from cloneDeep
    /// internals.  `isDongleChild = true`, `type = "ble"`, and every field
    /// below is overwritten from the 70112 child entry exactly as `Fe()` does.
    pub fn sharing(
        transport: Arc<HidRbTransport>,
        state: Arc<crate::transport::SharedState>,
        packet_id: SharedPacketId,
        child: &DongleChild,
    ) -> Self {
        Self {
            transport,
            state,
            protocol: RbProtocol::new(packet_id),
            path: Mutex::new(child.path.clone()), // b.path = macHex
            mac: Mutex::new(child.mac.clone()),   // b.mac = childMac
            is_dongle_child: true,                // b.isDongleChild = true
            dev_type: "ble".to_string(),          // b.type = "ble"
            id: Mutex::new(child.id.clone()),     // b.id = childId
            uuid: Mutex::new(child.uuid.clone()), // b.uuid = macHex
            version: Mutex::new(child.version.clone()),
            lamps_amount: Mutex::new(child.lamps_amount),
        }
    }

    /// 55883 `connect(e)` — open the hidraw device (no productId).
    pub async fn connect(&mut self, path: &str) -> bool {
        match HidRbTransport::open(path, self.state.clone()) {
            Ok(t) => {
                self.transport = Arc::new(t);
                *self.path.lock().unwrap() = path.to_string(); // this.path = e
                true
            }
            Err(_) => false,
        }
    }

    /// 73914 `getDeviceFullInfo()` — exact parsing above.
    pub async fn get_device_full_info(&self) -> Result<FullInfo, String> {
        let req = self.protocol.get_device_full_info()?;
        let t = self.transport.write(&req).await.map_err(|e| e)?;

        let id = to_hex(&js_slice(&t, 15, 19));
        let mac = js_slice(&t, 6, 12);
        let uuid = to_hex(&mac);
        let version = join_decimal_opt(&t, &[12, 13, 14]);
        let display_size = byte_at(&t, 8) as i32;
        let lamps_amount = byte_at(&t, 20) as i32;
        let location = ble_location_convert(byte_at(&t, 21) as i32);
        let edge_number = byte_at(&t, 22) as i32;
        let installation_method = byte_at(&t, 23) as i32;
        let wire_map = ble_wire_map_convert(byte_at(&t, 24) as i32).to_string();
        let white_color_driver = byte_at(&t, 30) as i32;

        *self.id.lock().unwrap() = id.clone();
        *self.mac.lock().unwrap() = mac.clone();
        *self.uuid.lock().unwrap() = uuid.clone();
        *self.version.lock().unwrap() = version.clone();
        *self.lamps_amount.lock().unwrap() = lamps_amount;

        sleep(Duration::from_millis(80)).await;
        let mac_now = self.mac.lock().unwrap().clone();
        let w = self.protocol.set_open_url(&mac_now, 0)?;
        let _ = self.transport.write(&w).await.map_err(|e| e)?;

        Ok(FullInfo {
            id,
            uuid,
            version,
            display_size,
            lamps_amount,
            location: Some(location),
            installation_method: Some(installation_method),
            wire_map: Some(wire_map),
            edge_number: Some(edge_number),
            white_color_driver: Some(white_color_driver),
            mac: Some(mac),
        })
    }

    /// 73914 `setDeviceInfo(e,t,r,n,i)` -> `(await write(...))[4]`.
    #[allow(dead_code)]
    pub async fn set_device_info(&self, e: i32, t: i32, r: i32, n: i32) -> Result<u8, String> {
        let req = self.protocol.set_device_info(e, t, r, n, 0)?;
        let resp = self.transport.write(&req).await?;
        Ok(byte_at(&resp, 4))
    }

    /// 73914 `setSectionLED(e)` — pick e[1..3] if len > 3 else e[0..2];
    /// writeWithoutResponse NOT awaited.
    pub fn set_section_led(&self, e: &[i32]) {
        let mac = self.mac.lock().unwrap().clone();
        let t = if e.len() > 3 { *e.get(1).unwrap_or(&0) } else { *e.get(0).unwrap_or(&0) };
        let r = if e.len() > 3 { *e.get(2).unwrap_or(&0) } else { *e.get(1).unwrap_or(&0) };
        let n = if e.len() > 3 { *e.get(3).unwrap_or(&0) } else { *e.get(2).unwrap_or(&0) };
        if let Ok(req) = self.protocol.set_section_led(&mac, t, r, n) {
            self.transport.issue(&req);
        }
    }

    /// 73914 `setSyncScreen(e,t,r,n,i)` — RB protocol (flat RGB triples);
    /// writeWithoutResponse NOT awaited (fire-and-forget).
    pub fn set_sync_screen(&self, e: &[i32], cols: i32, rows: i32) {
        if let Ok(req) = self.protocol.set_sync_screen(e, cols, rows, cols, rows) {
            self.transport.issue(&req);
        }
    }

    /// 73914 `setSyncScreenStatus(e)` — writeWithoutResponse NOT awaited.
    #[allow(dead_code)]
    pub fn set_sync_screen_status(&self, e: i32) {
        let mac = self.mac.lock().unwrap().clone();
        if let Ok(req) = self.protocol.set_sync_screen_status(&mac, e) {
            self.transport.issue(&req);
        }
    }

    /// 73914 `getLampAmount()` — write(getLampAmount)[20].
    #[allow(dead_code)]
    pub async fn get_lamp_amount(&self) -> u8 {
        if let Ok(req) = self.protocol.get_lamp_amount() {
            if let Ok(resp) = self.transport.write(&req).await {
                return byte_at(&resp, 20);
            }
        }
        0
    }

    /// 55883 `disconnect()`.
    pub fn disconnect(&self) -> bool {
        self.transport.disconnect()
    }
}
