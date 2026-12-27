//! Device discovery — sysfs-based enumeration replacing the Windows
//! `node-hid` / `node-serialport` `list()` calls (modules 5786 / 55883 /
//! 5503).  No libudev dependency: everything is read from
//! `/sys/class/hidraw`, `/sys/class/tty` and `/sys/bus/usb/devices`.
//!
//! Filters (EXACT ports):
//!
//!  * 5786 hid list:
//!      (pid==LIGHT && vid==LIGHT_VID && interface==0 && manufacturer=="ROBOBLOQ")
//!      || (pid==KEYBOARD && vid==KEYBOARD_VID && interface==2)
//!      || (pid==MOUSE && vid==MOUSE_VID && interface==2)
//!
//!  * 55883 rb list:
//!      manufacturer=="ROBOBLOQ" && (pid==BLE && vid==BLE_VID && interface==2)
//!      or (dongle) (pid==DONGLE && vid==DONGLE_VID && interface==2)
//!
//!  * 5503 serial list:
//!      parseInt(productId,16)==CDC_PID && parseInt(vendorId,16)==CDC_VID
//!
//! `interface` is the USB `bInterfaceNumber` (the same value Windows
//! hidapi extracts from the `MI_xx` token — verified against the bundled
//! node-hid 3.1.0 `devices.cc` + `windows/hid.c`).

use std::fs;
use std::path::{Path, PathBuf};

use super::{

    check_device_type,
    BLE_PID,
    BLE_VID,
    CDC_PID,
    CDC_VID,
    DONGLE_PID,
    DONGLE_VID,
    KEYBOARD_PID,
    KEYBOARD_VID,
    LIGHT_PID,
    LIGHT_VID,
    MOUSE_PID,
    MOUSE_VID,
};

/// A discovered device (the shape node-hid / node-serialport return).
#[derive(Debug, Clone)]
pub struct DiscoveredDevice {
    /// `/dev/hidrawN` or `/dev/ttyACMN`.
    pub path: String,
    /// Decimal (node-hid returns decimal; sysfs files are hex — parsed).
    pub product_id: u16,
    pub vendor_id: u16,
    /// USB `bInterfaceNumber`.
    pub interface: i32,
    pub manufacturer: String,
    /// `checkDeviceType(productId)` — "hid"/"ble"/"dongle"/"serialport".
    pub device_type: &'static str,
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn parse_hex_u16(s: &str) -> Option<u16> {
    u16::from_str_radix(s.trim(), 16).ok()
}

/// Read the USB device directory attributes for a `/sys/bus/usb/devices` dir.
fn usb_device_info(usbdev_dir: &Path) -> Option<(u16, u16, String)> {
    let vid = read_trimmed(&usbdev_dir.join("idVendor"))
        .and_then(|s| parse_hex_u16(&s))?;
    let pid = read_trimmed(&usbdev_dir.join("idProduct"))
        .and_then(|s| parse_hex_u16(&s))?;
    let manufacturer = read_trimmed(&usbdev_dir.join("manufacturer")).unwrap_or_default();
    Some((vid, pid, manufacturer))
}

fn read_interface_number(iface_dir: &Path) -> i32 {
    read_trimmed(&iface_dir.join("bInterfaceNumber"))
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(-1)
}

/// Walk up from a canonicalized sysfs path to find the USB interface dir and
/// the USB device dir.  `marker` is the sysfs class dir name ("hidraw"/"tty")
/// whose child is the node dir; the interface dir is 2 levels above the node
/// dir's parent... we instead locate the `X-Y:Z.W` interface component and the
/// `X-Y` device component by pattern, which is robust to hub nesting.
fn find_usb_dirs(canonical: &Path) -> Option<(PathBuf, PathBuf)> {
    let comps: Vec<String> = canonical
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();

    // Find the interface component: contains exactly one ':' and matches
    // something like "3-1:1.0" (digits/dots before ':', digits/dots after).
    let mut iface_idx: Option<usize> = None;
    for (i, c) in comps.iter().enumerate() {
        if c.contains(':') && c.contains('.') && !c.starts_with("0003:") {
            // modalias-like "0003:1A86:FE07.0001" has two colons -> skip
            if c.matches(':').count() == 1 {
                iface_idx = Some(i);
            }
        }
    }
    let iface_idx = iface_idx?;
    // The USB device dir is the component before the interface dir.
    if iface_idx == 0 {
        return None;
    }
    let usbdev = &comps[iface_idx - 1];
    let iface = &comps[iface_idx];

    let base = Path::new("/sys/bus/usb/devices");
    Some((base.join(usbdev), base.join(iface)))
}

/// Enumerate one `/sys/class/hidraw/hidrawN` node.
fn hidraw_entry(node_name: &str) -> Option<DiscoveredDevice> {
    let link = Path::new("/sys/class/hidraw").join(node_name);
    let canonical = fs::canonicalize(&link).ok()?;
    let (usbdev_dir, iface_dir) = find_usb_dirs(&canonical)?;
    let (vid, pid, manufacturer) = usb_device_info(&usbdev_dir)?;
    let interface = read_interface_number(&iface_dir);
    Some(DiscoveredDevice {
        path: format!("/dev/{}", node_name),
        product_id: pid,
        vendor_id: vid,
        interface,
        manufacturer,
        device_type: check_device_type(pid),
    })
}

/// Enumerate one `/sys/class/tty/<name>` node.
fn tty_entry(node_name: &str) -> Option<DiscoveredDevice> {
    let link = Path::new("/sys/class/tty").join(node_name);
    let canonical = fs::canonicalize(&link).ok()?;
    let (usbdev_dir, _iface_dir) = find_usb_dirs(&canonical)?;
    let (vid, pid, manufacturer) = usb_device_info(&usbdev_dir)?;
    Some(DiscoveredDevice {
        path: format!("/dev/{}", node_name),
        product_id: pid,
        vendor_id: vid,
        interface: -1,
        manufacturer,
        device_type: check_device_type(pid),
    })
}

fn list_dir_names(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

/// 5786 `static async list()` — HID filter.
pub fn list_hid() -> Vec<DiscoveredDevice> {
    let mut out = Vec::new();
    for name in list_dir_names("/sys/class/hidraw") {
        if let Some(d) = hidraw_entry(&name) {
            let match_light = d.product_id == LIGHT_PID
                && d.vendor_id == LIGHT_VID
                && d.interface == 0
                && d.manufacturer == "ROBOBLOQ";
            let match_keyboard =
                d.product_id == KEYBOARD_PID && d.vendor_id == KEYBOARD_VID && d.interface == 2;
            let match_mouse =
                d.product_id == MOUSE_PID && d.vendor_id == MOUSE_VID && d.interface == 2;
            if match_light || match_keyboard || match_mouse {
                out.push(d);
            }
        }
    }
    out
}

/// 55883 `static async list(dongle?)` — RB filter (BLE or dongle).
pub fn list_rb(dongle: bool) -> Vec<DiscoveredDevice> {
    let mut out = Vec::new();
    for name in list_dir_names("/sys/class/hidraw") {
        if let Some(d) = hidraw_entry(&name) {
            if d.manufacturer != "ROBOBLOQ" {
                continue;
            }
            let ok = if dongle {
                d.product_id == DONGLE_PID && d.vendor_id == DONGLE_VID && d.interface == 2
            } else {
                d.product_id == BLE_PID && d.vendor_id == BLE_VID && d.interface == 2
            };
            if ok {
                out.push(d);
            }
        }
    }
    out
}

/// 5503 `static async list()` — CDC serial filter.
pub fn list_serial() -> Vec<DiscoveredDevice> {
    let mut out = Vec::new();
    for name in list_dir_names("/sys/class/tty") {
        if let Some(d) = tty_entry(&name) {
            if d.product_id == CDC_PID && d.vendor_id == CDC_VID {
                out.push(d);
            }
        }
    }
    out
}

/// 64025 `static async list()` — serial ++ hid ++ rb(ble) ++ rb(dongle).
pub fn list_all() -> Vec<DiscoveredDevice> {
    let mut out = list_serial();
    out.extend(list_hid());
    out.extend(list_rb(false));
    out.extend(list_rb(true));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::ble_wire_map_convert;

    #[test]
    fn enumeration_does_not_panic() {
        // May be empty in CI; just must not panic.
        let _ = list_all();
    }

    #[test]
    fn find_usb_dirs_parses_interface() {
        // Synthetic path check.
        let p = Path::new("/sys/devices/pci0000:00/0000:00:14.0/usb3/3-1/3-1:1.0/0003:1A86:FE07.0001/hidraw/hidraw0");
        let (usbdev, iface) = find_usb_dirs(p).expect("should parse");
        assert!(usbdev.ends_with("3-1"));
        assert!(iface.ends_with("3-1:1.0"));
    }

    #[test]
    fn ble_wire_map_smoke() {
        assert_eq!(ble_wire_map_convert(2), "GRB");
    }
}