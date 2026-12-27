//! Dongle device — faithful port of module 57069 (USB dongle):
//! `class extends 55883 + RbProtocol(62564)`.
//!
//! `getDongleInfo()`:
//!  * write(getDongleInfo(0));  sleep(1000);
//!  * write(getDongleInfo(1));  return that response.
//!
//! `getDeviceFullInfo` (EXACT — note the DECIMAL uuid join):
//!  * write(getDeviceFullInfo) -> t
//!  * id          = "888888"
//!  * mac         = [255,255,255,255,255,255]
//!  * uuid        = mac.join("") = "255255255255255255"  (DECIMAL, NOT hex!)
//!  * version     = [t[12],t[13],t[14]].join(".")
//!  * displaySize = t[8];  lampsAmount = 0
//!  * then sleep(80) + write(setOpenUrl(mac, 0))   (awaisted, result kept)
//!
//! `setSyncScreenStatus` uses `write` (NOT writeWithoutResponse) — unlike the
//! ble device.  `setSyncScreen` / `setSectionLED` use writeWithoutResponse,
//! all NOT awaited (fire-and-forget).

use std::sync::{Arc, Mutex};

use tokio::time::sleep;
use std::time::Duration;

use crate::protocol::rb::RbProtocol;
use crate::protocol::SharedPacketId;
use crate::transport::hidrb::HidRbTransport;

use super::{byte_at, join_decimal_opt, FullInfo};

pub struct DongleDevice {
    pub transport: Arc<HidRbTransport>,
    state: Arc<crate::transport::SharedState>,
    pub protocol: RbProtocol,
    /// 55883 `this.path` — OWNED BY THE DEVICE, set inside `connect` after a
    /// successful open.
    pub path: Mutex<String>,
    /// MAC — [255;6] after `getDeviceFullInfo` (the ORIGINAL hardcodes it).
    pub mac: Mutex<Vec<u8>>,
    /// `this.isDongleChild` — false for the dongle itself.
    pub is_dongle_child: bool,
    /// 55883 never sets productId -> `getProductType()` -> "light".
    pub dev_type: String,
    pub id: Mutex<String>,
    pub uuid: Mutex<String>,
    pub version: Mutex<String>,
    pub lamps_amount: Mutex<i32>,
}

impl DongleDevice {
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

    /// Share the dongle's transport with a child (the original `cloneDeep`s the
    /// dongle device; the port shares the `Arc<HidRbTransport>` — wire-level
    /// faithful, documented deviation from cloneDeep internals).
    pub fn transport_ref(&self) -> Arc<HidRbTransport> {
        self.transport.clone()
    }

    pub fn state_ref(&self) -> Arc<crate::transport::SharedState> {
        self.state.clone()
    }

    /// 55883 `connect(e)` — open the hidraw device.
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

    /// 57069 `getDongleInfo()` — write(getDongleInfo(0)), sleep 1000,
    /// write(getDongleInfo(1)), return the second response.
    pub async fn get_dongle_info(&self) -> Result<Vec<u8>, String> {
        let first = self.protocol.get_dongle_info(0)?;
        let _ = self.transport.write(&first).await?;
        sleep(Duration::from_millis(1000)).await;
        let second = self.protocol.get_dongle_info(1)?;
        self.transport.write(&second).await
    }

    /// 57069 `getDeviceFullInfo()` — exact parsing above (uuid is the DECIMAL
    /// join "255255255255255255", NOT hex).
    pub async fn get_device_full_info(&self) -> Result<FullInfo, String> {
        let req = self.protocol.get_device_full_info()?;
        let t = self.transport.write(&req).await?;

        let id = "888888".to_string();
        let mac: Vec<u8> = vec![255u8; 6];
        let uuid = mac
            .iter()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join("");
        let version = join_decimal_opt(&t, &[12, 13, 14]);
        let display_size = byte_at(&t, 8) as i32;

        *self.id.lock().unwrap() = id.clone();
        *self.mac.lock().unwrap() = mac.clone();
        *self.uuid.lock().unwrap() = uuid.clone();
        *self.version.lock().unwrap() = version.clone();
        *self.lamps_amount.lock().unwrap() = 0;

        sleep(Duration::from_millis(80)).await;
        let mac_now = self.mac.lock().unwrap().clone();
        let l = self.protocol.set_open_url(&mac_now, 0)?;
        let _ = self.transport.write(&l).await?;

        Ok(FullInfo {
            id,
            uuid,
            version,
            display_size,
            lamps_amount: 0,
            location: None,
            installation_method: None,
            wire_map: None,
            edge_number: None,
            white_color_driver: None,
            mac: Some(mac),
        })
    }

    /// 57069 `setDeviceInfo(e,t,r,n,i)` -> `(await write(...))[4]`.
    #[allow(dead_code)]
    pub async fn set_device_info(&self, e: i32, t: i32, r: i32, n: i32) -> Result<u8, String> {
        let req = self.protocol.set_device_info(e, t, r, n, 0)?;
        let resp = self.transport.write(&req).await?;
        Ok(byte_at(&resp, 4))
    }

    /// 57069 `setSectionLED(e)` — pick e[1..3] if len > 3 else e[0..2];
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

    /// 57069 `setSyncScreen(e,t,r,n,i)` — writeWithoutResponse NOT awaited.
    /// No mac is passed (unlike setSectionLED).
    pub fn set_sync_screen(&self, e: &[i32], cols: i32, rows: i32) {
        if let Ok(req) = self.protocol.set_sync_screen(e, cols, rows, cols, rows) {
            self.transport.issue(&req);
        }
    }

    /// 57069 `setSyncScreenStatus(e)` — uses `this.write(t)` (NOT
    /// writeWithoutResponse), NOT awaited.  The port spawns the FULL `write`
    /// (200 ms sleep + byte-5 match + pop-last quirk) so the side effects on
    /// `dataList` match the original; the caller does not wait for it.
    /// (55883 `writeWithoutResponse` — used by the BLE device for the same
    /// method — has NO sleep and NO pop, hence `issue` there is faithful.)
    pub fn set_sync_screen_status(&self, e: i32) {
        let mac = self.mac.lock().unwrap().clone();
        if let Ok(req) = self.protocol.set_sync_screen_status(&mac, e) {
            let transport = self.transport.clone();
            tokio::spawn(async move {
                let _ = transport.write(&req).await;
            });
        }
    }

    /// 57069 `getLampAmount()` — write(getLampAmount)[20].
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
