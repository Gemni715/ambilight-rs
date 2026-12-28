//! Connection management — faithful ports of:
//!
//!  * module 64025  ConnManager      (per-device connect + type/product type)
//!  * module 96439  ConnectSingleton (autoConnect enumeration + dedupe + the
//!    store fallback + the getDeviceData payload)
//!  * module 70112  dongle children   (parse the dongle report into children)
//!  * `Fe()` / `ze()` from index.js (the 3 s dongle-children poller)
//!
//! The headless port replaces the renderer's `addDevice` merge with
//! [`DeviceRegistrar::add_device`]: default template (18798) + detected info +
//! TOML overrides.  There is no persisted "saved device" across runs, so the
//! "not saved" branch of `addDevice` is the one ported, with the TOML override
//! applied on top (it acts as the saved device for `displayId`/geometry knobs).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::sleep;
use tracing::{debug, info, warn};

use super::{
    ble_location_convert, ble_wire_map_convert, check_device_type, is_in_valid_uuid, join_decimal,
    to_hex, BleDevice, DeviceEntry, DeviceObject, DongleChild, DongleDevice, FullInfo, HidDevice,
    SerialDevice, BLE_PID, DONGLE_PID, KEYBOARD_PID, LIGHT_PID, MOUSE_PID,
};
use crate::capture::Monitor;
use crate::color::Calibration;
use crate::config::AppConfig;
use crate::device::discovery::{self, DiscoveredDevice};
use crate::protocol::SharedPacketId;
use crate::semver::compare;
use crate::transport::SharedState;
use crate::transport::TransportEvent;

pub type EventTx = mpsc::UnboundedSender<TransportEvent>;

/// The shared device registry (96439 `Se.devices`), shared with the sync
/// engine.  Each entry is an `Arc` so the sync engine can clone a reference and
/// use it across `await` points without holding the mutex.
pub type DeviceRegistry = Arc<Mutex<Vec<Arc<DeviceObject>>>>;

pub fn new_registry() -> DeviceRegistry {
    Arc::new(Mutex::new(Vec::new()))
}

// ---------------------------------------------------------------------------
// The getDeviceData payload (96439 `I` + the Fe() child payload)
// ---------------------------------------------------------------------------

/// The `getDeviceData` payload — exactly the fields 96439 sends (plus
/// `isDongleChild`, which `Fe()` adds for dongle children).
#[derive(Debug, Clone)]
pub struct DevicePayload {
    pub uuid: String,
    pub path: String,
    pub id: String,
    pub display_size: i32,
    pub version: String,
    /// "hid" / "serialport" / "ble" / "dongle".
    pub r#type: String,
    pub lamps_amount: i32,
    pub location: Option<i32>,
    pub installation_method: Option<i32>,
    pub wire_map: Option<String>,
    pub edge_number: Option<i32>,
    pub white_color_driver: Option<i32>,
    pub product_type: String,
    pub is_dongle_child: bool,
}

// ---------------------------------------------------------------------------
// module 70112 — parse the dongle report into children
// ---------------------------------------------------------------------------

/// 70112 `static list(e)` — parse `getDongleInfo()` output.
///
/// ```js
/// const t = e.readUInt16BE(2),            // total length
///       o = e.slice(10, t - 1),           // payload
///       s = o.length / 28;
/// if (o.length % 28 == 0) for each 28-byte child a:
///   mac = a[0..6]; path = uuid = mac.hex
///   version = a[6..9].join(".")
///   id = a[9..13].hex
///   lampsAmount = a[14]; location = bleLocationConvert(a[15])
///   edgeNumber = a[16]; installationMethod = a[17]
///   wireMap = bleWireMapConvert(a[18]); whiteColorDriver = a[24]
/// ```
pub fn parse_dongle_children(buf: &[u8]) -> Vec<DongleChild> {
    if buf.len() < 4 {
        return Vec::new();
    }
    let total = ((buf[2] as u16) << 8 | buf[3] as u16) as usize;
    let end = total.saturating_sub(1).min(buf.len());
    if end <= 10 {
        return Vec::new();
    }
    let o = &buf[10..end];
    if o.len() % 28 != 0 {
        return Vec::new();
    }
    let count = o.len() / 28;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let a = &o[i * 28..(i + 1) * 28];
        let mac = &a[0..6];
        let mac_hex = to_hex(mac);
        let id = to_hex(&a[9..13]);
        out.push(DongleChild {
            id,
            mac: mac.to_vec(),
            path: mac_hex.clone(),
            uuid: mac_hex,
            version: join_decimal(&a[6..9]),
            display_size: 0,
            lamps_amount: a[14] as i32,
            location: ble_location_convert(a[15] as i32),
            installation_method: a[17] as i32,
            wire_map: ble_wire_map_convert(a[18] as i32).to_string(),
            edge_number: a[16] as i32,
            white_color_driver: a[24] as i32,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// module 64025 — ConnManager
// ---------------------------------------------------------------------------

/// 64025 ConnManager.  A fresh instance is created per device inside
/// `autoConnect`; `current_device` is the device it last connected.  The
/// per-instance `devices` array of the original is never read (the singleton
/// keeps the real registry), so it is omitted here.
pub struct ConnManager {
    pub current_device: Option<DeviceObject>,
    events: EventTx,
    packet_id: SharedPacketId,
}

impl ConnManager {
    pub fn new(events: EventTx, packet_id: SharedPacketId) -> Self {
        Self {
            current_device: None,
            events,
            packet_id,
        }
    }

    /// 64025 `static list()` — serial ++ hid ++ rb(ble) ++ rb(dongle).
    pub fn list() -> Vec<DiscoveredDevice> {
        discovery::list_all()
    }

    /// 64025 `static listDongleChildren(e)` — `getDongleInfo()` then 70112 list.
    pub async fn list_dongle_children(dongle: &DeviceObject) -> Result<Vec<DongleChild>, String> {
        let info = dongle.get_dongle_info().await?;
        Ok(parse_dongle_children(&info))
    }

    /// 64025 `connect(e)`:
    /// ```js
    /// const t = e.productId, r = checkDeviceType(e);
    /// "hid" === r ? (this.currentDevice = new HidDevice, await sleep(500))
    /// : "ble" === r ? (this.currentDevice = new BleDevice, await sleep(500))
    /// : "dongle" === r ? (this.currentDevice = new DongleDevice, await sleep(500),
    ///                     emit("dongleScan", true))
    /// : this.currentDevice = new SerialDevice;   // NO sleep
    /// this.currentDevice.type = r;
    /// const c = await this.currentDevice.connect(e.path, t);
    /// return c && this.devices.push(this.currentDevice), c;
    /// ```
    pub async fn connect(&mut self, device: &DiscoveredDevice) -> bool {
        let t = device.product_id;
        let r = check_device_type(t);

        let state = SharedState::new(self.events.clone());

        match r {
            "hid" => {
                self.current_device = Some(DeviceObject::Hid(HidDevice::new(
                    state,
                    self.packet_id.clone(),
                )));
                sleep(Duration::from_millis(500)).await;
            }
            "ble" => {
                self.current_device = Some(DeviceObject::Ble(BleDevice::new(
                    state,
                    self.packet_id.clone(),
                )));
                sleep(Duration::from_millis(500)).await;
            }
            "dongle" => {
                self.current_device = Some(DeviceObject::Dongle(DongleDevice::new(
                    state,
                    self.packet_id.clone(),
                )));
                sleep(Duration::from_millis(500)).await;
                // `f.emit("dongleScan", !0)` — the UI starts the children poller.
                let _ = self.events.send(TransportEvent::DongleScan(true));
            }
            _ => {
                // serialport — NO sleep.
                self.current_device = Some(DeviceObject::Serial(SerialDevice::new(
                    state,
                    self.packet_id.clone(),
                )));
            }
        }

        // `this.currentDevice.type = r`
        match self.current_device.as_mut() {
            Some(DeviceObject::Hid(d)) => d.dev_type = r.to_string(),
            Some(DeviceObject::Serial(d)) => d.dev_type = r.to_string(),
            Some(DeviceObject::Ble(d)) => d.dev_type = r.to_string(),
            Some(DeviceObject::Dongle(d)) => d.dev_type = r.to_string(),
            None => {}
        }

        // `await this.currentDevice.connect(e.path, t)` — only hid gets productId.
        let c = match self.current_device.as_mut() {
            Some(DeviceObject::Hid(d)) => d.connect(&device.path, Some(t)).await,
            Some(DeviceObject::Serial(d)) => d.connect(&device.path).await,
            Some(DeviceObject::Ble(d)) => d.connect(&device.path).await,
            Some(DeviceObject::Dongle(d)) => d.connect(&device.path).await,
            None => false,
        };
        c
    }

    /// 64025 `getType()` — `currentDevice.type` or null.
    pub fn get_type(&self) -> Option<String> {
        self.current_device.as_ref().map(|d| d.dev_type())
    }

    /// 64025 `getProductType()` — reads `currentDevice.productId`; only hid
    /// devices set it, so serial/ble/dongle fall through to "light".
    pub fn get_product_type(&self) -> String {
        let pid: Option<u16> = match self.current_device.as_ref() {
            Some(DeviceObject::Hid(d)) => d.product_id,
            _ => None,
        };
        let pt = match pid {
            Some(LIGHT_PID) => "light",
            Some(KEYBOARD_PID) => "keyboard",
            Some(MOUSE_PID) => "mouse",
            _ => "light",
        };
        pt.to_string()
    }

    /// 64025 `disconnect()`.
    pub fn disconnect(&self) {
        if let Some(d) = self.current_device.as_ref() {
            d.disconnect();
        }
    }
}

// ---------------------------------------------------------------------------
// DeviceRegistrar — the renderer's addDevice equivalent (headless)
// ---------------------------------------------------------------------------

/// Builds `DeviceEntry` objects from `DevicePayload`s (the headless replacement
/// for the renderer's `addDevice`) and owns the shared entries list the sync
/// engine reads each frame (the `Le` equivalent).
pub struct DeviceRegistrar {
    pub entries: Arc<Mutex<Vec<DeviceEntry>>>,
    pub monitors: Arc<Mutex<Vec<Monitor>>>,
    pub config: AppConfig,
}

impl DeviceRegistrar {
    pub fn new(
        entries: Arc<Mutex<Vec<DeviceEntry>>>,
        monitors: Arc<Mutex<Vec<Monitor>>>,
        config: AppConfig,
    ) -> Self {
        Self {
            entries,
            monitors,
            config,
        }
    }

    /// Renderer `addDevice` (the "not saved" branch) + TOML overrides.
    ///
    /// Template (18798) is the base; detected info overrides
    /// `id, uuid, type, path, lampsAmount, isDongleChild, displaySize,
    /// productType`; `name` comes from the catalog; `location /
    /// installationMethod / wireMap / edgeNumber / whiteColorDriver` are applied
    /// ONLY for `type === "ble"`; `displayId` is resolved from the TOML override
    /// (the "saved displayId") or the primary monitor; finally the TOML device
    /// override (syncArea / syncMode / isSyncScreen / colorCalibration / geometry)
    /// is applied on top.
    pub fn add_device(&self, payload: &DevicePayload) {
        let mut entry = crate::device::default_device();

        entry.id = payload.id.clone();
        entry.uuid = payload.uuid.clone();
        entry.r#type = payload.r#type.clone();
        entry.path = payload.path.clone();
        entry.lamps_amount = payload.lamps_amount;
        entry.is_dongle_child = payload.is_dongle_child;
        entry.display_size = payload.display_size;
        entry.product_type = payload.product_type.clone();

        // `name` from the catalog when present.
        if let Some(cat) = crate::catalog::find(&payload.id) {
            entry.name = cat.name.clone();
        }

        // ble-only geometry fields.
        if payload.r#type == "ble" {
            if let Some(v) = payload.location {
                entry.location = v;
            }
            if let Some(v) = payload.installation_method {
                entry.installation_method = v;
            }
            if let Some(ref v) = payload.wire_map {
                entry.wire_map = v.clone();
            }
            if let Some(v) = payload.edge_number {
                entry.edge_number = v;
            }
            entry.white_color_driver = payload.white_color_driver.unwrap_or(0);
        }

        // displayId resolution (saved override or primary monitor).
        entry.display_id = self.resolve_display_id(&payload.uuid);

        // TOML device override applied last (acts as the saved device).
        self.apply_override(&mut entry);

        let mut entries = self.entries.lock().unwrap();
        entries.retain(|e| e.uuid != entry.uuid);
        info!(
            uuid = %entry.uuid,
            id = %entry.id,
            r#type = %entry.r#type,
            product_type = %entry.product_type,
            display_id = %entry.display_id,
            "device registered"
        );
        entries.push(entry);
    }

    /// `h = saved.displayId (if present) else ""; g = displays.find(displayId ===
    /// h) ? h : primary.displayId`.  The TOML `display_id` is the saved value.
    fn resolve_display_id(&self, uuid: &str) -> String {
        let saved: Option<String> = self
            .config
            .devices
            .iter()
            .find(|o| o.uuid.as_deref() == Some(uuid))
            .and_then(|o| o.display_id.clone());

        let monitors = self.monitors.lock().unwrap();
        let primary = monitors.iter().find(|m| m.is_primary);

        match saved {
            Some(h) if !h.is_empty() => {
                if monitors.iter().any(|m| m.display_id == h) {
                    h
                } else {
                    primary.map(|m| m.display_id.clone()).unwrap_or_default()
                }
            }
            _ => primary.map(|m| m.display_id.clone()).unwrap_or_default(),
        }
    }

    /// Re-resolve the `display_id` of every registered device against the
    /// current monitor list (saved override, else the primary monitor) — the
    /// exact [`Self::resolve_display_id`] logic, re-applied.
    ///
    /// The GUI registers devices at startup, *before* the capture session (and
    /// therefore before any monitor) exists, so `resolve_display_id` resolves
    /// every device to `""`.  The original app always has monitors at device-
    /// registration time, so this never happens there.  Calling this once the
    /// capture has started restores the original's effective state (devices
    /// carry a real `displayId` before the sync engine processes frames);
    /// without it the per-frame monitor filter is empty and every frame fails
    /// with "no primary monitor".  Idempotent and safe to call repeatedly.
    pub fn refresh_display_ids(&self) {
        // Snapshot the uuids first, then resolve each (each resolve briefly
        // locks `monitors`), then apply all results under a single `entries`
        // lock — so `entries` and `monitors` are never held at the same time
        // across threads (no deadlock with `register_device`).
        let uuids: Vec<String> = self
            .entries
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.uuid.clone())
            .collect();

        let mut resolved: Vec<(String, String)> = Vec::with_capacity(uuids.len());
        for uuid in &uuids {
            let display_id = self.resolve_display_id(uuid);
            resolved.push((uuid.clone(), display_id));
        }

        let mut entries = self.entries.lock().unwrap();
        for (uuid, display_id) in resolved {
            if let Some(e) = entries.iter_mut().find(|e| e.uuid == uuid) {
                e.display_id = display_id;
            }
        }
    }

    fn apply_override(&self, entry: &mut DeviceEntry) {
        let Some(o) = self
            .config
            .devices
            .iter()
            .find(|o| o.uuid.as_deref() == Some(&entry.uuid))
        else {
            return;
        };
        if let Some(v) = o.sync_area {
            entry.sync_area = v;
        }
        if let Some(v) = o.sync_mode {
            entry.sync_mode = v;
        }
        if let Some(v) = o.is_sync_screen {
            entry.is_sync_screen = v;
        }
        if let Some(ref c) = o.color_calibration {
            entry.color_calibration = Calibration {
                r: c.r,
                g: c.g,
                b: c.b,
            };
        }
        if let Some(v) = o.location {
            entry.location = v;
        }
        if let Some(v) = o.installation_method {
            entry.installation_method = v;
        }
        if let Some(ref v) = o.wire_map {
            entry.wire_map = v.clone();
        }
        if let Some(v) = o.edge_number {
            entry.edge_number = v;
        }
    }
}

// ---------------------------------------------------------------------------
// module 96439 — ConnectSingleton
// ---------------------------------------------------------------------------

/// 96439 ConnectSingleton.  Holds the persistent device registry and runs
/// `autoConnect`.
#[derive(Clone)]
pub struct ConnectSingleton {
    pub devices: DeviceRegistry,
    /// Paths currently being connected (v0.2.11): concurrent `autoConnect`
    /// calls (the 2 s initial run racing a hotplug-triggered run) claim a
    /// path before connecting it, so the same device is never opened twice.
    inflight: Arc<Mutex<HashSet<String>>>,
    events: EventTx,
    packet_id: SharedPacketId,
    config: AppConfig,
}

impl ConnectSingleton {
    pub fn new(
        devices: DeviceRegistry,
        events: EventTx,
        packet_id: SharedPacketId,
        config: AppConfig,
    ) -> Self {
        Self {
            devices,
            inflight: Arc::new(Mutex::new(HashSet::new())),
            events,
            packet_id,
            config,
        }
    }

    /// 96439 `removeDevice(e)` — find by path, splice.
    pub fn remove_device(&self, path: &str) {
        let mut devices = self.devices.lock().unwrap();
        if let Some(pos) = devices.iter().position(|d| d.path() == path) {
            devices.remove(pos);
        }
    }

    /// 96439 `autoConnect(e)` — exact port.  `registrar.add_device` replaces
    /// `e.webContents.send("getDeviceData", I)`.
    ///
    /// v0.2.11 addition: each path is CLAIMED in [`ConnectSingleton::inflight`]
    /// before connecting, so two concurrent `autoConnect` runs (the 2 s initial
    /// one racing a hotplug-triggered one) never open the same device twice.
    pub async fn auto_connect(&self, registrar: &DeviceRegistrar) {
        let mut list = ConnManager::list();

        // `t.find(e => e.productId === DONGLE_PID) && (t = t.filter(e => e.productId !== BLE_PID))`
        if list.iter().any(|d| d.product_id == DONGLE_PID) {
            list.retain(|d| d.product_id != BLE_PID);
        }

        for u in list.iter() {
            // Skip if the path is already registered.
            {
                let devices = self.devices.lock().unwrap();
                if devices.iter().any(|d| d.path() == u.path) {
                    continue;
                }
            }

            // Claim the path (another concurrent autoConnect may hold it).
            if !self.inflight.lock().unwrap().insert(u.path.clone()) {
                debug!(path = %u.path, "autoConnect: path already in flight, skipping");
                continue;
            }

            // Per-device try/catch.
            if let Err(e) = self.connect_one(u, registrar).await {
                warn!(path = %u.path, error = %e, "device connect error");
            }

            self.inflight.lock().unwrap().remove(&u.path);
        }
    }

    /// The body of one autoConnect iteration (the original's `try { ... }`).
    async fn connect_one(
        &self,
        u: &DiscoveredDevice,
        registrar: &DeviceRegistrar,
    ) -> Result<(), String> {
        let path = u.path.clone();
        let mut cm = ConnManager::new(self.events.clone(), self.packet_id.clone());

        let c = cm.connect(u).await;
        if !c {
            // `p || (info, sleep(100), await r.connect(u))` — retry once, result ignored.
            info!(path = %path, status = false, "connect failed, retrying");
            sleep(Duration::from_millis(100)).await;
            let _ = cm.connect(u).await;
        }

        let mut d: Option<FullInfo> = match cm.current_device.as_ref() {
            Some(cd) => cd.get_device_full_info().await.ok(),
            None => None,
        };

        // Retry loop: `for(e=0; e<3 && (!d || "040404"!==d.id || (disconnect,
        // sleep300, connect, sleep100, d=info, "040404"===d.id)); e++);`
        for _ in 0..3 {
            let should_retry = match &d {
                None => true,
                Some(dd) => dd.id == "040404",
            };
            if !should_retry {
                break;
            }
            cm.disconnect();
            sleep(Duration::from_millis(300)).await;
            let _ = cm.connect(u).await;
            sleep(Duration::from_millis(100)).await;
            d = match cm.current_device.as_ref() {
                Some(cd) => cd.get_device_full_info().await.ok(),
                None => None,
            };
        }

        // `let {id, ...} = d` — throws when d is undefined (caught by the caller).
        let mut dd = match d {
            Some(dd) => dd,
            None => return Err("getDeviceFullInfo returned undefined".to_string()),
        };

        // Diagnostic: 040404 is the default-buffer fallback id (module 51545),
        // i.e. the device never answered — almost always hidraw permission.
        // The sync engine skips 040404 (module 90337 `T`), so the light stays
        // dark until access is fixed.
        if dd.id == "040404" {
            warn!(
                path = %path,
                "device unreadable (id 040404) — hidraw blocked (permission); sync will \
                 skip it. Fix: sudo usermod -aG input $USER, then log out / back in \
                 (or run `newgrp input` for the current shell)"
            );
        }

        let f = cm.get_type().unwrap_or_default();
        let h = cm.get_product_type();

        // Store fallback: unknown catalog id + hid + version < 1.7.3.
        if crate::catalog::find(&dd.id).is_none()
            && f == "hid"
            && compare(&dd.version, "1.7.3", "<")?
        {
            let saved_id: Option<String> = self
                .config
                .devices
                .iter()
                .find(|o| o.uuid.as_deref() == Some(&dd.uuid))
                .and_then(|o| o.id.clone());
            let new_id = match saved_id {
                Some(id) => id,
                None => {
                    // `return void await r.disconnect()` — RETURN from autoConnect.
                    cm.disconnect();
                    return Ok(());
                }
            };
            sleep(Duration::from_millis(80)).await;
            let bytes = crate::device::from_hex(&new_id);
            let n = if bytes.len() >= 2 {
                ((bytes[0] as u16) << 8 | bytes[1] as u16) as i32
            } else {
                0
            };
            let i = if bytes.len() >= 3 { bytes[2] as i32 } else { 0 };
            if let Some(cd) = cm.current_device.as_ref() {
                let _ = cd
                    .set_device_info(n, i, dd.display_size, dd.lamps_amount)
                    .await;
            }
            dd.id = new_id; // payload id changes; the device object keeps its own.
        }

        // `if(!("dongle" === f) && isInValidUUID(w)) return void await r.disconnect()`
        if f != "dongle" && is_in_valid_uuid(&dd.uuid) {
            cm.disconnect();
            return Ok(());
        }

        // `r.currentDevice.version = v`
        if let Some(cd) = cm.current_device.as_ref() {
            cd.set_version(&dd.version);
        }

        // `if(this.devices.some(e => e.uuid === w)) return` — uuid dedupe.
        // DOCUMENTED DEVIATION (v0.2.11): in the original the `return` exits
        // the ENTIRE autoConnect (later devices in the list are skipped this
        // round); this port returns from `connect_one` and the loop CONTINUES
        // — strictly more robust (the next hotplug round converges anyway, and
        // the stale duplicate object is never matched because entries are
        // uuid-deduped by the registrar and `T` looks objects up by path).
        {
            let devices = self.devices.lock().unwrap();
            // The device object's uuid is set by getDeviceFullInfo; read it back.
            let uuid = match cm.current_device.as_ref() {
                Some(DeviceObject::Hid(d)) => d.uuid.lock().unwrap().clone(),
                Some(DeviceObject::Serial(d)) => d.uuid.lock().unwrap().clone(),
                Some(DeviceObject::Ble(d)) => d.uuid.lock().unwrap().clone(),
                Some(DeviceObject::Dongle(d)) => d.uuid.lock().unwrap().clone(),
                None => String::new(),
            };
            if devices.iter().any(|d| obj_uuid(d) == uuid) {
                return Ok(());
            }
        }

        // Push the device object.
        if let Some(cd) = cm.current_device.take() {
            self.devices.lock().unwrap().push(Arc::new(cd));
        }

        // Build the payload and register the entry.
        let payload = DevicePayload {
            uuid: dd.uuid.clone(),
            path,
            id: dd.id.clone(),
            display_size: dd.display_size,
            version: dd.version.clone(),
            r#type: f,
            lamps_amount: dd.lamps_amount,
            location: dd.location,
            installation_method: dd.installation_method,
            wire_map: dd.wire_map.clone(),
            edge_number: dd.edge_number,
            white_color_driver: dd.white_color_driver,
            product_type: h,
            is_dongle_child: false,
        };
        registrar.add_device(&payload);

        info!(
            id = %payload.id,
            uuid = %payload.uuid,
            r#type = %payload.r#type,
            product_type = %payload.product_type,
            version = %payload.version,
            lamps_amount = payload.lamps_amount,
            display_size = payload.display_size,
            "device connected"
        );
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Fe() / ze() — the dongle-children poller (index.js)
// ---------------------------------------------------------------------------

/// The 3 s dongle-children poller (`Fe()`).  Runs until `stop` is set; the
/// `active` flag mirrors `Ne` (toggled by the `dongleScan` event).  The `Ce`
/// gone-child 2-cycle map is owned by the poller.
pub struct DonglePoller {
    pub devices: DeviceRegistry,
    pub registrar: Arc<DeviceRegistrar>,
    pub packet_id: SharedPacketId,
    pub events: EventTx,
    pub active: Arc<std::sync::atomic::AtomicBool>,
    pub stop: Arc<std::sync::atomic::AtomicBool>,
    gone_map: Mutex<HashMap<String, bool>>,
}

impl DonglePoller {
    pub fn new(
        devices: DeviceRegistry,
        registrar: Arc<DeviceRegistrar>,
        packet_id: SharedPacketId,
        events: EventTx,
    ) -> Self {
        Self {
            devices,
            registrar,
            packet_id,
            events,
            active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            gone_map: Mutex::new(HashMap::new()),
        }
    }

    /// One poll iteration (the setInterval body), faithful to `Fe()`.
    async fn poll_once(&self) {
        if !self.active.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }

        // Find the dongle device object.
        let dongle: Option<Arc<DeviceObject>> = {
            let devices = self.devices.lock().unwrap();
            devices.iter().find(|d| d.dev_type() == "dongle").cloned()
        };
        let Some(dongle) = dongle else { return };

        // Current children (device objects with isDongleChild === true).
        let current_children: Vec<Arc<DeviceObject>> = {
            let devices = self.devices.lock().unwrap();
            devices
                .iter()
                .filter(|d| d.is_dongle_child())
                .cloned()
                .collect()
        };

        // Hardware children.
        let children = match ConnManager::list_dongle_children(&dongle).await {
            Ok(c) => c,
            Err(e) => {
                warn!(error = %e, "listDongleChildren failed");
                return;
            }
        };

        // Build child device objects (share the dongle transport) + payloads,
        // keyed by uuid.  Push each child device if its uuid is not registered.
        let mut payloads: HashMap<String, DevicePayload> = HashMap::new();
        for child in children.iter() {
            let child_obj: DeviceObject = match dongle.as_ref() {
                DeviceObject::Dongle(d) => DeviceObject::Ble(BleDevice::sharing(
                    d.transport_ref(),
                    d.state_ref(),
                    self.packet_id.clone(),
                    child,
                )),
                _ => continue,
            };

            {
                let mut devices = self.devices.lock().unwrap();
                let exists = devices.iter().any(|d| obj_uuid(d) == child.uuid);
                if !exists {
                    devices.push(Arc::new(child_obj));
                }
            }

            payloads.insert(
                child.uuid.clone(),
                DevicePayload {
                    uuid: child.uuid.clone(),
                    path: child.path.clone(),
                    id: child.id.clone(),
                    display_size: 0,
                    version: child.version.clone(),
                    r#type: "ble".to_string(),
                    lamps_amount: child.lamps_amount,
                    location: Some(child.location),
                    installation_method: Some(child.installation_method),
                    wire_map: Some(child.wire_map.clone()),
                    edge_number: Some(child.edge_number),
                    white_color_driver: Some(child.white_color_driver),
                    product_type: "light".to_string(),
                    is_dongle_child: true,
                },
            );
        }

        // NEW children: hardware children whose uuid is not a current child.
        let new_children: Vec<&DongleChild> = children
            .iter()
            .filter(|c| !current_children.iter().any(|t| obj_uuid(t) == c.uuid))
            .collect();

        // GONE children: current children whose uuid is not in the hardware list.
        let gone_children: Vec<Arc<DeviceObject>> = current_children
            .iter()
            .filter(|t| !children.iter().any(|c| c.uuid == obj_uuid(t)))
            .cloned()
            .collect();

        for child in new_children.iter() {
            info!(uuid = %child.uuid, "Found BLE Device");
            // Remove a non-child BLE device with the same uuid.
            {
                let mut devices = self.devices.lock().unwrap();
                if let Some(pos) = devices.iter().position(|d| {
                    !d.is_dongle_child() && d.dev_type() == "ble" && obj_uuid(d) == child.uuid
                }) {
                    let removed = devices.remove(pos);
                    removed.disconnect();
                    let _ = self
                        .events
                        .send(TransportEvent::Disconnected(child.path.clone()));
                }
            }
            if let Some(payload) = payloads.get(&child.uuid) {
                self.registrar.add_device(payload);
            }
            sleep(Duration::from_millis(50)).await;
        }

        // Gone children: 2-cycle (`Ce[path] ? remove : mark`).
        let mut gone_map = self.gone_map.lock().unwrap();
        for gone in gone_children.iter() {
            let path = gone.path();
            if gone_map.get(&path).copied().unwrap_or(false) {
                gone.disconnect();
                let _ = self.events.send(TransportEvent::Disconnected(path.clone()));
                self.devices.lock().unwrap().retain(|d| d.path() != path);
                gone_map.remove(&path);
            } else {
                gone_map.insert(path, true);
            }
        }
    }

    /// Run the poller until `stop`.
    pub async fn run(&self) {
        loop {
            if self.stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            self.poll_once().await;
            sleep(Duration::from_millis(3000)).await;
        }
    }
}

fn obj_uuid(d: &DeviceObject) -> String {
    match d {
        DeviceObject::Hid(x) => x.uuid.lock().unwrap().clone(),
        DeviceObject::Serial(x) => x.uuid.lock().unwrap().clone(),
        DeviceObject::Ble(x) => x.uuid.lock().unwrap().clone(),
        DeviceObject::Dongle(x) => x.uuid.lock().unwrap().clone(),
    }
}
