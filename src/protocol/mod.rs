//! Device communication protocols — faithful ports of:
//!  * module 60895  (USB / hid LIGHT protocol, "RB" header)
//!  * module 62564  (RB protocol for BLE / dongle over hidraw)
//!  * module 82553  (KB protocol for keyboard / mouse, "SC" header)
//!  * module 72299  (shared packet-id singleton)
//!
//! JS byte-write semantics (verified against Node v26):
//!  * `writeUInt8(v)`:  NaN -> 0;  v < 0 or v > 255 -> THROW (NaN exempt);
//!    decimals truncate toward zero (1.5 -> 1, -0.5 -> THROW).
//!  * `writeUInt16BE(v)`: same with 0..=65535 (65536 -> THROW, 1.9 -> 1).
//!  * `writeUInt16LE(v)`: same.
//!  * `undefined` read from an array beyond its length, passed to writeUInt8,
//!    behaves as 0 (verified: `writeUInt8(undefined)` -> 0).
//!
//! Checksum (USB + RB protocols): sum of ALL bytes % 256, computed BEFORE the
//! checksum slot is filled (the slot is still 0, so it contributes nothing).
//!
//! KB protocol CRC (module 82553): table [0, 21315];
//!   `for (i = t; i > 0; i--) { o = e[t-i]; for (8 bits) r = (r>>1) ^ table[(r^o)&1]; o >>= 1 }`
//! The result is written with writeUInt16BE (truncating); the value always fits
//! in 15 bits so the range check never trips.

pub mod kb;
pub mod rb;
pub mod usb;

use std::sync::{Arc, Mutex};

/// Module 72299 — the packet-id singleton, SHARED by every protocol instance
/// (USB, RB and KB all `require` the same module instance):
///
/// ```js
/// new class {
///   constructor() { this.id = 1 }
///   setID() { return this.id = this.id + 1, this.id >= 255 && (this.id = 1), this.id }
/// }
/// ```
///
/// `setID()` increments THEN returns; wrap at `id >= 255` resets to 1 and
/// returns 1.  First call returns 2.
#[derive(Default)]
pub struct PacketId {
    id: i32,
}

impl PacketId {
    pub fn new() -> Self {
        Self { id: 1 }
    }

    /// `setID()` — increment, wrap, return.
    pub fn set_id(&mut self) -> i32 {
        self.id += 1;
        if self.id >= 255 {
            self.id = 1;
        }
        self.id
    }

    pub fn get_id(&self) -> i32 {
        self.id
    }
}

/// Shared packet-id counter handed to every protocol instance.
pub type SharedPacketId = Arc<Mutex<PacketId>>;

pub fn new_shared_packet_id() -> SharedPacketId {
    Arc::new(Mutex::new(PacketId::new()))
}

/// `i(e)` — checksum: sum of all bytes % 256.
pub fn checksum(bytes: &[u8]) -> u8 {
    let mut sum: u32 = 0;
    for &b in bytes {
        sum += b as u32;
    }
    (sum % 256) as u8
}

/// JS `writeUInt8` semantics.  Returns Err when the value is out of range
/// (negative or > 255) OR the offset is out of range (Node throws
/// `ERR_OUT_OF_RANGE` for both); NaN maps to 0; decimals truncate toward zero.
pub fn js_write_u8(bytes: &mut Vec<u8>, idx: usize, v: f64) -> Result<(), String> {
    if !v.is_nan() && (v < 0.0 || v > 255.0) {
        return Err(format!("writeUInt8: value out of range: {v}"));
    }
    if idx >= bytes.len() {
        return Err(format!(
            "writeUInt8: offset out of range. It must be >= 0 and <= {}. Received {}",
            bytes.len().saturating_sub(1),
            idx
        ));
    }
    let n = if v.is_nan() { 0.0 } else { v.trunc() };
    bytes[idx] = n as u8;
    Ok(())
}

/// JS `writeUInt16BE` semantics (big endian).
pub fn js_write_u16be(bytes: &mut Vec<u8>, idx: usize, v: f64) -> Result<(), String> {
    if !v.is_nan() && (v < 0.0 || v > 65535.0) {
        return Err(format!("writeUInt16BE: value out of range: {v}"));
    }
    if idx + 1 >= bytes.len() {
        return Err(format!(
            "writeUInt16BE: offset out of range. It must be >= 0 and <= {}. Received {}",
            bytes.len().saturating_sub(2),
            idx
        ));
    }
    let n = if v.is_nan() { 0.0 } else { v.trunc() } as u16;
    bytes[idx] = (n >> 8) as u8;
    bytes[idx + 1] = n as u8;
    Ok(())
}

/// JS `writeUInt16LE` semantics (little endian).
pub fn js_write_u16le(bytes: &mut Vec<u8>, idx: usize, v: f64) -> Result<(), String> {
    if !v.is_nan() && (v < 0.0 || v > 65535.0) {
        return Err(format!("writeUInt16LE: value out of range: {v}"));
    }
    if idx + 1 >= bytes.len() {
        return Err(format!(
            "writeUInt16LE: offset out of range. It must be >= 0 and <= {}. Received {}",
            bytes.len().saturating_sub(2),
            idx
        ));
    }
    let n = if v.is_nan() { 0.0 } else { v.trunc() } as u16;
    bytes[idx] = n as u8;
    bytes[idx + 1] = (n >> 8) as u8;
    Ok(())
}

/// Write an "RB" header (the JS code writes `this.header[0]` which is the
/// single character "R" at offset 0 — actually `write("RB", 0, 2)` writes both
/// characters; the header array holds one string "RB").
pub fn write_rb(bytes: &mut Vec<u8>) {
    bytes[0] = b'R';
    bytes[1] = b'B';
}

/// Read byte at `idx`, modelling an out-of-range JS array read as 0
/// (`writeUInt8(undefined)` -> 0).
pub fn byte_or_zero(bytes: &[u8], idx: usize) -> u8 {
    bytes.get(idx).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_id_sequence() {
        let mut p = PacketId::new();
        assert_eq!(p.get_id(), 1);
        assert_eq!(p.set_id(), 2); // first call returns 2
        assert_eq!(p.set_id(), 3);
        // wrap: id >= 255 -> id = 1, returns 1
        for i in 4..=254 {
            assert_eq!(p.set_id(), i);
        }
        assert_eq!(p.set_id(), 1); // 255 -> wraps to 1
        assert_eq!(p.set_id(), 2);
    }

    #[test]
    fn checksum_basic() {
        assert_eq!(checksum(&[0, 0, 255, 1]), 0);
        assert_eq!(checksum(&[1, 2, 3]), 6);
    }

    #[test]
    fn js_u8_semantics() {
        let mut b = vec![0u8; 4];
        js_write_u8(&mut b, 0, 1.5).unwrap();
        assert_eq!(b[0], 1);
        js_write_u8(&mut b, 1, f64::NAN).unwrap();
        assert_eq!(b[1], 0);
        js_write_u8(&mut b, 2, -1.2).unwrap_err();
        js_write_u8(&mut b, 2, 256.0).unwrap_err();
        js_write_u8(&mut b, 2, f64::INFINITY).unwrap_err();
        js_write_u8(&mut b, 3, 255.0).unwrap();
        assert_eq!(b[3], 255);
    }

    #[test]
    fn js_u16be_semantics() {
        let mut b = vec![0u8; 4];
        js_write_u16be(&mut b, 0, 65536.0).unwrap_err();
        js_write_u16be(&mut b, 0, f64::NAN).unwrap();
        assert_eq!(b.read_exact_u16be(0), 0);
        js_write_u16be(&mut b, 2, 1.9).unwrap();
        assert_eq!(b[2], 0);
        assert_eq!(b[3], 1);
    }

    trait ReadU16Be {
        fn read_exact_u16be(&self, idx: usize) -> u16;
    }
    impl ReadU16Be for [u8] {
        fn read_exact_u16be(&self, idx: usize) -> u16 {
            u16::from_be_bytes([self[idx], self[idx + 1]])
        }
    }
}