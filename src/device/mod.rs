//! Device layer — faithful ports of the four device classes and their helpers:
//!
//!  * module 51545  hid device   (LIGHT / keyboard / mouse over hidraw)
//!  * module 51070  serial device (CDC serial, LIGHT protocol)
//!  * module 73914  ble device   (BLE over hidraw RB base)
//!  * module 57069  dongle device (USB dongle over hidraw RB base)
//!  * module 10994  device utils (checkDeviceType, bleLocationConvert,
//!                  bleWireMapConvert, isInValidUUID)
//!  * module 51800  VID/PID constants + INDICES_TO_REMOVE
//!
//! The sync engine consumes two parallel structures (matching the original):
//!
//!  * `DeviceEntry` — the renderer's merged device shape (what `Le` holds and
//!    module 90337's `T` iterates): carries `displayId`, `syncArea`,
//!    `syncMode`, `isSyncScreen`, `colorCalibration`, `productType`, ...
//!    built by the renderer's `addDevice` equivalent (template 18798 +
//!    detected info + store/TOML overrides).
//!  * `DeviceObject` — the concrete device (transport + protocol) that the
//!    connect singleton (96439) holds in `devices` and that `T` looks up by
//!    `path` (`q = $.devices.find(e => e.path === a.path)`).

pub mod ble;
pub mod connect;
pub mod discovery;
pub mod dongle;
pub mod hid;
pub mod serial;

use std::sync::Mutex;

use crate::color::Color;
use crate::protocol::kb::KbProtocol;
use crate::protocol::rb::RbProtocol;
use crate::protocol::usb::UsbProtocol;
use crate::protocol::SharedPacketId;
use crate::transport::hid::HidTransport;
use crate::transport::hidrb::HidRbTransport;
use crate::transport::serial::SerialTransport;
use crate::transport::EventTx;

// ---------------------------------------------------------------------------
// module 51800 — VID/PID constants (decimal) + INDICES_TO_REMOVE
// ---------------------------------------------------------------------------

pub const LIGHT_PID: u16 = 65031; // 0xFE07
pub const LIGHT_VID: u16 = 6790; // 0x1A86
pub const KEYBOARD_PID: u16 = 825; // 0x0339
pub const KEYBOARD_VID: u16 = 5215; // 0x145F
pub const MOUSE_PID: u16 = 887; // 0x0377
pub const MOUSE_VID: u16 = 5215; // 0x145F
pub const CDC_PID: u16 = 65036; // 0xFE0C
pub const CDC_VID: u16 = 6790; // 0x1A86
pub const BLE_PID: u16 = 21845; // 0x5555
pub const BLE_VID: u16 = 65450; // 0xFF1A
pub const DONGLE_PID: u16 = 22102; // 0x5646
pub const DONGLE_VID: u16 = 65450; // 0xFF1A

/// `m` — indices removed from keyboard color payloads (module 90337 `T`).
pub const INDICES_TO_REMOVE: &[i32] = &[
    1, 17, 18, 19, 20, 79, 80, 81, 101, 102, 110, 112, 113, 114, 115, 116, 125,
];

// ---------------------------------------------------------------------------
// module 10994 — device utils
// ---------------------------------------------------------------------------

/// `f(e)` — checkDeviceType(productId).
pub fn check_device_type(product_id: u16) -> &'static str {
    if product_id == LIGHT_PID || product_id == KEYBOARD_PID || product_id == MOUSE_PID {
        "hid"
    } else if product_id == BLE_PID {
        "ble"
    } else if product_id == DONGLE_PID {
        "dongle"
    } else {
        "serialport"
    }
}

/// `h(e)` — isInValidUUID (name inverted: returns true when INVALID).
pub fn is_in_valid_uuid(uuid: &str) -> bool {
    uuid == "0000000000000000" || uuid.contains(',')
}

/// `m(e)` — bleLocationConvert.
pub fn ble_location_convert(e: i32) -> i32 {
    match e {
        0 => 1,
        1 => 2,
        2 => 3,
        3 => 4,
        4 => 5,
        5 => 7,
        6 => 6,
        _ => 0,
    }
}

/// `g(e)` — bleWireMapConvert.
pub fn ble_wire_map_convert(e: i32) -> &'static str {
    match e {
        1 => "RBG",
        2 => "GRB",
        3 => "GBR",
        4 => "BRG",
        5 => "BGR",
        _ => "RGB", // 0 and default
    }
}

// ---------------------------------------------------------------------------
// getDeviceFullInfo result
// ---------------------------------------------------------------------------

/// The result of `getDeviceFullInfo()` across the four device classes.
/// Fields the hardware does not report are `None` (the original destructures
/// them as `undefined` and the renderer template supplies defaults).
#[derive(Debug, Clone)]
pub struct FullInfo {
    pub id: String,
    pub uuid: String,
    pub version: String,
    pub display_size: i32,
    pub lamps_amount: i32,
    /// BLE only (`bleLocationConvert(t[21])`).
    pub location: Option<i32>,
    /// BLE only (`t[23]`).
    pub installation_method: Option<i32>,
    /// BLE only (`bleWireMapConvert(t[24])`).
    pub wire_map: Option<String>,
    /// BLE only (`t[22]`).
    pub edge_number: Option<i32>,
    /// BLE only (`t[30]`).
    pub white_color_driver: Option<i32>,
    /// BLE / dongle only.
    pub mac: Option<Vec<u8>>,
}

// ---------------------------------------------------------------------------
// DongleChild — a child reported by the dongle (module 70112 `list`)
// ---------------------------------------------------------------------------

/// One child reported by `DongleDevice.getDongleInfo()` + 70112 `list`.
///
/// NOTE (70112 EXACT): `path === uuid === mac.toString("hex")` — all three come
/// from the SAME 6-byte MAC slice `c = a.slice(0, 6)`.  The child device object
/// pushed into `Se.devices` by `Fe()` is a `cloneDeep(dongleDevice)` with the
/// fields below overwritten (`type="ble"`, `isDongleChild=true`, ...).
#[derive(Debug, Clone)]
pub struct DongleChild {
    pub id: String,
    pub mac: Vec<u8>,
    pub path: String,
    pub uuid: String,
    pub version: String,
    /// Always 0 in the 70112 payload.
    pub display_size: i32,
    pub lamps_amount: i32,
    pub location: i32,
    pub installation_method: i32,
    pub wire_map: String,
    pub edge_number: i32,
    pub white_color_driver: i32,
}

// ---------------------------------------------------------------------------
// DeviceEntry — the renderer's merged device shape (`Le` entries)
// ---------------------------------------------------------------------------

use crate::color::Calibration;

/// A merged device entry — exactly the shape the renderer's `addDevice`
/// produces and module 90337 `T` consumes.
#[derive(Debug, Clone)]
pub struct DeviceEntry {
    pub id: String,
    pub uuid: String,
    pub name: String,
    pub path: String,
    /// "hid" / "serialport" / "ble" / "dongle".
    pub r#type: String,
    /// "light" / "keyboard" / "mouse".
    pub product_type: String,
    pub version: String,
    pub display_size: i32,
    pub lamps_amount: i32,
    pub display_id: String,
    pub location: i32,
    pub installation_method: i32,
    pub edge_number: i32,
    pub wire_map: String,
    pub sync_area: i32,
    pub sync_mode: i32,
    /// Template default is `false`; the headless port defaults `true`
    /// (documented deviation — ambilight works out of the box).
    pub is_sync_screen: bool,
    pub white_color_driver: i32,
    pub is_dongle_child: bool,
    pub color_calibration: Calibration,
}

/// Default device template (module 18798 `n`).  NOTE: id "999999" is NOT in
/// the catalog (verified).
pub fn default_device() -> DeviceEntry {
    DeviceEntry {
        id: "999999".to_string(),
        uuid: "9999999999999999".to_string(),
        name: String::new(),
        path: String::new(),
        r#type: "serialport".to_string(),
        product_type: "light".to_string(),
        version: String::new(),
        display_size: 0,
        lamps_amount: 254,
        display_id: String::new(),
        location: 1,
        installation_method: 0,
        edge_number: 3,
        wire_map: "RGB".to_string(),
        sync_area: 0,
        sync_mode: 1,
        is_sync_screen: true, // PORT DEVIATION: template is false; headless
        // default true so ambilight works without config.
        white_color_driver: 0,
        is_dongle_child: false,
        color_calibration: Calibration {
            r: 255,
            g: 255,
            b: 255,
        },
    }
}

// ---------------------------------------------------------------------------
// DeviceObject — concrete device (transport + protocol)
// ---------------------------------------------------------------------------

pub use ble::BleDevice;
pub use dongle::DongleDevice;
pub use hid::HidDevice;
pub use serial::SerialDevice;

/// The concrete device held by the connect singleton (96439 `devices`).
pub enum DeviceObject {
    Hid(HidDevice),
    Serial(SerialDevice),
    Ble(BleDevice),
    Dongle(DongleDevice),
}

impl DeviceObject {
    /// `this.path` — OWNED BY THE DEVICE, set inside each base class's
    /// `connect` (5786/5503/55883 all do `this.path = e` in their own
    /// `connect`), NOT read from the transport.  For dongle children the
    /// field is overwritten with the child MAC hex in `Fe()` (70112:
    /// `path === uuid === mac.toString("hex")`).
    pub fn path(&self) -> String {
        match self {
            DeviceObject::Hid(d) => d.path.lock().unwrap().clone(),
            DeviceObject::Serial(d) => d.path.lock().unwrap().clone(),
            DeviceObject::Ble(d) => d.path.lock().unwrap().clone(),
            DeviceObject::Dongle(d) => d.path.lock().unwrap().clone(),
        }
    }

    /// Overwrite the device's `path` (dongle children: `b.path = macHex`).
    pub fn set_path(&self, path: &str) {
        match self {
            DeviceObject::Hid(d) => *d.path.lock().unwrap() = path.to_string(),
            DeviceObject::Serial(d) => *d.path.lock().unwrap() = path.to_string(),
            DeviceObject::Ble(d) => *d.path.lock().unwrap() = path.to_string(),
            DeviceObject::Dongle(d) => *d.path.lock().unwrap() = path.to_string(),
        }
    }

    /// `this.isDongleChild` — true only for dongle children (set at
    /// construction in `Fe()`).  Used by the dongle-children poller to find
    /// the current children (`Se.devices.filter(e => e.isDongleChild === true)`).
    pub fn is_dongle_child(&self) -> bool {
        match self {
            DeviceObject::Hid(d) => d.is_dongle_child,
            DeviceObject::Serial(d) => d.is_dongle_child,
            DeviceObject::Ble(d) => d.is_dongle_child,
            DeviceObject::Dongle(d) => d.is_dongle_child,
        }
    }

    /// `this.currentDevice.type` — set by the conn manager (64025).
    pub fn dev_type(&self) -> String {
        match self {
            DeviceObject::Hid(d) => d.dev_type.clone(),
            DeviceObject::Serial(d) => d.dev_type.clone(),
            DeviceObject::Ble(d) => d.dev_type.clone(),
            DeviceObject::Dongle(d) => d.dev_type.clone(),
        }
    }

    /// `this.currentDevice.id` — set by `getDeviceFullInfo` (used by the
    /// sync engine's `O` for `lowLightForSync(e.id, v)`).
    pub fn id(&self) -> String {
        match self {
            DeviceObject::Hid(d) => d.id.lock().unwrap().clone(),
            DeviceObject::Serial(d) => d.id.lock().unwrap().clone(),
            DeviceObject::Ble(d) => d.id.lock().unwrap().clone(),
            DeviceObject::Dongle(d) => d.id.lock().unwrap().clone(),
        }
    }

    pub fn version(&self) -> String {
        match self {
            DeviceObject::Hid(d) => d.version.lock().unwrap().clone(),
            DeviceObject::Serial(d) => d.version.lock().unwrap().clone(),
            DeviceObject::Ble(d) => d.version.lock().unwrap().clone(),
            DeviceObject::Dongle(d) => d.version.lock().unwrap().clone(),
        }
    }

    pub fn set_version(&self, v: &str) {
        match self {
            DeviceObject::Hid(d) => *d.version.lock().unwrap() = v.to_string(),
            DeviceObject::Serial(d) => *d.version.lock().unwrap() = v.to_string(),
            DeviceObject::Ble(d) => *d.version.lock().unwrap() = v.to_string(),
            DeviceObject::Dongle(d) => *d.version.lock().unwrap() = v.to_string(),
        }
    }

    pub fn disconnect(&self) {
        match self {
            DeviceObject::Hid(d) => {
                d.transport.disconnect();
            }
            DeviceObject::Serial(d) => {
                d.transport.disconnect();
            }
            DeviceObject::Ble(d) => {
                d.transport.disconnect();
            }
            DeviceObject::Dongle(d) => {
                d.transport.disconnect();
            }
        }
    }

    // -- sync-engine operations --------------------------------------------

    /// `device.setSyncScreen(colors)` — hid/serial (module 90337 `O` with
    /// version > 1.0.2: fire-and-forget, NOT awaited).
    pub fn set_sync_screen(&self, colors: &[i32]) {
        match self {
            DeviceObject::Hid(d) => d.issue_set_sync_screen(colors),
            DeviceObject::Serial(d) => d.issue_set_sync_screen(colors),
            _ => {}
        }
    }

    /// `device.setSectionLED(colors)` — hid/serial (module 90337 `O`,
    /// version <= 1.0.2 path: AWAITED by the original; for serial the
    /// original method is synchronous fire-and-forget so the await is a
    /// no-op).
    pub async fn set_section_led(&self, colors: &[i32]) {
        match self {
            DeviceObject::Hid(d) => {
                let _ = d.set_section_led(colors).await;
            }
            DeviceObject::Serial(d) => d.set_section_led(colors),
            _ => {}
        }
    }

    /// `device.setSyncScreen(colors, cols, rows, cols, rows)` — BLE/dongle
    /// (module 90337 `R`; fire-and-forget in both 73914 and 57069).
    pub fn set_sync_screen_ble(&self, colors: &[i32], cols: i32, rows: i32) {
        match self {
            DeviceObject::Ble(d) => d.set_sync_screen(colors, cols, rows),
            DeviceObject::Dongle(d) => d.set_sync_screen(colors, cols, rows),
            _ => {}
        }
    }

    /// `device.setSyncScreenStatus(e)` — hid (async), ble/dongle (sync
    /// fire-and-forget), serial (noop).
    pub async fn set_sync_screen_status(&self, e: bool) {
        match self {
            DeviceObject::Hid(d) => d.set_sync_screen_status(e).await,
            DeviceObject::Ble(d) => d.set_sync_screen_status(e as i32),
            DeviceObject::Dongle(d) => d.set_sync_screen_status(e as i32),
            DeviceObject::Serial(_) => {}
        }
    }

    /// `device.turnOffLight()` — hid (51545, returns the status byte),
    /// serial (51070, noop).  BLE/dongle have no `turnOffLight` in 73914/
    /// 57069 (the quit path `Be()` turns them off via the dongle/BLE switch
    /// protocol instead), so they are a noop here.
    pub async fn turn_off_light(&self) -> u8 {
        match self {
            DeviceObject::Hid(d) => d.turn_off_light().await,
            DeviceObject::Serial(d) => {
                d.turn_off_light().await;
                0
            }
            _ => 0,
        }
    }

    /// `device.excuteCustomLightEffect(colors, t)` — hid keyboard (`P`).
    pub fn excute_custom_light_effect(&self, colors: &[Color], t: i32) {
        if let DeviceObject::Hid(d) = self {
            d.excute_custom_light_effect(colors, t);
        }
    }

    /// `device.customSingleColor(r, g, b)` — hid mouse (`k`).
    pub fn custom_single_color(&self, r: i32, g: i32, b: i32) {
        if let DeviceObject::Hid(d) = self {
            d.custom_single_color(r, g, b);
        }
    }

    // -- connect lifecycle --------------------------------------------------

    /// `currentDevice.getDeviceFullInfo()`.
    pub async fn get_device_full_info(&self) -> Result<FullInfo, String> {
        match self {
            DeviceObject::Hid(d) => d.get_device_full_info().await,
            DeviceObject::Serial(d) => d.get_device_full_info().await,
            DeviceObject::Ble(d) => d.get_device_full_info().await,
            DeviceObject::Dongle(d) => d.get_device_full_info().await,
        }
    }

    /// `currentDevice.setDeviceInfo(e, t, r, n)` (hid/serial) or
    /// `setDeviceInfo(e, t, r, n, i)` (ble/dongle — `i` unused here).
    pub async fn set_device_info(&self, e: i32, t: i32, r: i32, n: i32) -> Result<u8, String> {
        match self {
            DeviceObject::Hid(d) => d.set_device_info(e, t, r, n).await,
            DeviceObject::Serial(d) => d.set_device_info(e, t, r, n).await,
            DeviceObject::Ble(d) => d.set_device_info(e, t, r, n).await,
            DeviceObject::Dongle(d) => d.set_device_info(e, t, r, n).await,
        }
    }

    /// `currentDevice.getDongleInfo()` — dongle only.
    pub async fn get_dongle_info(&self) -> Result<Vec<u8>, String> {
        match self {
            DeviceObject::Dongle(d) => d.get_dongle_info().await,
            _ => Err("not a dongle".to_string()),
        }
    }
}

// ---------------------------------------------------------------------------
// helpers shared by device implementations
// ---------------------------------------------------------------------------

/// `Buffer.from(hex, "hex")` — parse an even-length hex string.
pub fn from_hex(hex: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let b = hex.as_bytes();
    let mut i = 0;
    while i + 1 < b.len() {
        let hi = (b[i] as char).to_digit(16).unwrap_or(0);
        let lo = (b[i + 1] as char).to_digit(16).unwrap_or(0);
        out.push((hi * 16 + lo) as u8);
        i += 2;
    }
    out
}

/// Build the shared protocol stack for a device.  The original uses ONE
/// module-level PacketId singleton (72299) across all protocols; the port
/// threads a single `SharedPacketId` through every device.
pub fn make_usb_protocol(packet_id: SharedPacketId) -> UsbProtocol {
    UsbProtocol::new(packet_id)
}

pub fn make_kb_protocol(packet_id: SharedPacketId) -> KbProtocol {
    KbProtocol::new(packet_id)
}

pub fn make_rb_protocol(packet_id: SharedPacketId) -> RbProtocol {
    RbProtocol::new(packet_id)
}

/// Open a hidraw device and wrap it in the 5786 transport.
pub fn open_hid_transport(path: &str, events: EventTx) -> Result<HidTransport, String> {
    let state = crate::transport::SharedState::new(events);
    HidTransport::open(path, state)
}

/// Open a hidraw device and wrap it in the 55883 RB transport.
pub fn open_hidrb_transport(path: &str, events: EventTx) -> Result<HidRbTransport, String> {
    let state = crate::transport::SharedState::new(events);
    HidRbTransport::open(path, state)
}

/// Open a CDC serial device (5503 transport).
pub fn open_serial_transport(path: &str, events: EventTx) -> Result<SerialTransport, String> {
    let state = crate::transport::SharedState::new(events);
    SerialTransport::open(path, state)
}

/// `readUInt8(idx)` with bounds check — returns 0 for short buffers only
/// where the original would throw; callers handle the throw semantics.
pub fn byte_at(buf: &[u8], idx: usize) -> u8 {
    crate::protocol::byte_or_zero(buf, idx)
}

/// Join byte slices with "." (decimal) — `[t[12],t[13],t[14]].join(".")`.
pub fn join_decimal(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| b.to_string())
        .collect::<Vec<_>>()
        .join(".")
}

/// `[t[a],t[b],t[c]].join(".")` with DIRECT index access: a missing byte is
/// `undefined`, and JS `Array.join` renders undefined/null as the EMPTY
/// string (not "0").  E.g. `[undefined,4,4].join(".")` -> ".4.4".
pub fn join_decimal_opt(bytes: &[u8], idxs: &[usize]) -> String {
    idxs
        .iter()
        .map(|i| match bytes.get(*i) {
            Some(b) => b.to_string(),
            None => String::new(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// Hex-encode a byte slice (lowercase, like Buffer.toString("hex")).
pub fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

/// Mutex re-export for device structs.
pub type VersionCell = Mutex<String>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_device_type_matches_original() {
        assert_eq!(check_device_type(LIGHT_PID), "hid");
        assert_eq!(check_device_type(KEYBOARD_PID), "hid");
        assert_eq!(check_device_type(MOUSE_PID), "hid");
        assert_eq!(check_device_type(BLE_PID), "ble");
        assert_eq!(check_device_type(DONGLE_PID), "dongle");
        assert_eq!(check_device_type(CDC_PID), "serialport");
        assert_eq!(check_device_type(1234), "serialport");
    }

    #[test]
    fn is_in_valid_uuid_quirk() {
        // Name is inverted: returns true when the uuid is INVALID.
        assert!(is_in_valid_uuid("0000000000000000"));
        assert!(is_in_valid_uuid("aa,bb"));
        assert!(!is_in_valid_uuid("0404040404040404"));
    }

    #[test]
    fn ble_conversions() {
        assert_eq!(ble_location_convert(0), 1);
        assert_eq!(ble_location_convert(5), 7);
        assert_eq!(ble_location_convert(6), 6);
        assert_eq!(ble_location_convert(9), 0);
        assert_eq!(ble_wire_map_convert(0), "RGB");
        assert_eq!(ble_wire_map_convert(1), "RBG");
        assert_eq!(ble_wire_map_convert(5), "BGR");
        assert_eq!(ble_wire_map_convert(9), "RGB");
    }

    #[test]
    fn hex_roundtrip() {
        assert_eq!(to_hex(&[0x04, 0xab, 0xff]), "04abff");
        assert_eq!(from_hex("04abff"), vec![0x04, 0xab, 0xff]);
        assert_eq!(from_hex("04a"), vec![0x04]); // odd length: last nibble dropped
    }

    #[test]
    fn join_decimal_matches_js() {
        assert_eq!(join_decimal(&[1, 2, 3]), "1.2.3");
        assert_eq!(join_decimal(&[213, 1, 5]), "213.1.5");
    }

    #[test]
    fn default_device_template() {
        let d = default_device();
        assert_eq!(d.id, "999999");
        assert_eq!(d.uuid, "9999999999999999");
        assert_eq!(d.lamps_amount, 254);
        assert_eq!(d.location, 1);
        assert_eq!(d.installation_method, 0);
        assert_eq!(d.edge_number, 3);
        assert_eq!(d.wire_map, "RGB");
        assert_eq!(d.sync_area, 0);
        assert_eq!(d.sync_mode, 1);
        assert_eq!(d.r#type, "serialport");
        assert_eq!(d.product_type, "light");
        assert_eq!(d.display_size, 0);
        assert_eq!(d.white_color_driver, 0);
        assert!(!d.is_dongle_child);
        assert_eq!(d.color_calibration.r, 255);
        assert_eq!(d.color_calibration.g, 255);
        assert_eq!(d.color_calibration.b, 255);
        // PORT DEVIATION: isSyncScreen defaults true (template is false).
        assert!(d.is_sync_screen);
    }
}