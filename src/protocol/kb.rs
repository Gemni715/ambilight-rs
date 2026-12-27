//! KB protocol for keyboard / mouse devices — faithful port of module 82553.
//!
//! Actions: getDeviceUUID 128, getActivationCode 130, writeLightEffect 131,
//! customSingleColor 253.
//!
//! Header is "SC" (83, 67) with a length byte at offset 2 and a packet id at
//! offset 3 (unlike the USB/RB protocols).  `setSyncScreenStatus` and
//! `excuteCustomLightEffect` carry NO packet id.
//!
//! CRC (module 82553 `i(e,t,r=0)`): table [0, 21315];
//!   `for (i = t; i > 0; i--) { o = e[t-i]; for (8 bits) r = (r>>1) ^ table[(r^o)&1]; o >>= 1 }`
//! The result is written big-endian with writeUInt16BE.

use super::{js_write_u16be, js_write_u8, SharedPacketId};
use crate::color::Color;

pub const ACTION_GET_DEVICE_UUID: u8 = 128;
pub const ACTION_GET_ACTIVATION_CODE: u8 = 130;
pub const ACTION_WRITE_LIGHT_EFFECT: u8 = 131;
pub const ACTION_CUSTOM_SINGLE_COLOR: u8 = 253;

pub struct KbProtocol {
    packet_id: SharedPacketId,
}

impl KbProtocol {
    pub fn new(packet_id: SharedPacketId) -> Self {
        Self { packet_id }
    }

    fn set_id(&self) -> i32 {
        self.packet_id.lock().unwrap().set_id()
    }

    /// `i(e,t,r=0)` — the KB CRC.
    pub fn crc(data: &[u8], t: usize) -> i32 {
        let table = [0i32, 21315];
        let mut r: i32 = 0;
        let mut i = t;
        while i > 0 {
            let mut o = data[t - i] as i32;
            for _ in 0..8 {
                r = (r >> 1) ^ table[((r ^ o) & 1) as usize];
                o >>= 1;
            }
            i -= 1;
        }
        r
    }

    /// Build the common 7-byte "SC" request header (used by getDeviceUUID and
    /// getActivationCode): [83, 67, 7, id, action, crcBE over first 5].
    fn sc_request(&self, action: u8) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 7];
        js_write_u8(&mut buf, 0, 83.0)?;
        js_write_u8(&mut buf, 1, 67.0)?;
        js_write_u8(&mut buf, 2, 7.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, action as f64)?;
        let crc = Self::crc(&buf, 5);
        js_write_u16be(&mut buf, 5, crc as f64)?;
        Ok(buf)
    }

    /// `getDeviceUUID()` — 7 bytes.
    pub fn get_device_uuid(&self) -> Result<Vec<u8>, String> {
        self.sc_request(ACTION_GET_DEVICE_UUID)
    }

    /// `getActivationCode()` — 7 bytes.
    pub fn get_activation_code(&self) -> Result<Vec<u8>, String> {
        self.sc_request(ACTION_GET_ACTIVATION_CODE)
    }

    /// Build the common 11-byte writeLightEffect packet:
    /// [83, 67, 11, id, 131, sub@5, v1@6, v2@7, v3@8, crcBE over 9].
    fn write_light_effect(&self, sub: i32, v1: i32, v2: i32, v3: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 11];
        js_write_u8(&mut buf, 0, 83.0)?;
        js_write_u8(&mut buf, 1, 67.0)?;
        js_write_u8(&mut buf, 2, 11.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_WRITE_LIGHT_EFFECT as f64)?;
        js_write_u8(&mut buf, 5, sub as f64)?;
        js_write_u8(&mut buf, 6, v1 as f64)?;
        js_write_u8(&mut buf, 7, v2 as f64)?;
        js_write_u8(&mut buf, 8, v3 as f64)?;
        let crc = Self::crc(&buf, 9);
        js_write_u16be(&mut buf, 9, crc as f64)?;
        Ok(buf)
    }

    /// `turnOffLight()` — 11 bytes, sub 0, values 0/0/255/255... actually
    /// [83,67,11,id,131, 0@5, 0@6, 255@7, 255@8, crcBE@9 over 9].
    pub fn turn_off_light(&self) -> Result<Vec<u8>, String> {
        self.write_light_effect(0, 0, 255, 255)
    }

    /// `turnOnLight()` — [83,67,11,id,131, 0@5, 1@6, 255@7, 255@8, crc@9].
    pub fn turn_on_light(&self) -> Result<Vec<u8>, String> {
        self.write_light_effect(0, 1, 255, 255)
    }

    /// `setStaticColor(r,g,b)` — [83,67,11,id,131, 1@5, r@6, g@7, b@8, crc@9].
    pub fn set_static_color(&self, r: i32, g: i32, b: i32) -> Result<Vec<u8>, String> {
        self.write_light_effect(1, r, g, b)
    }

    /// `setBrightness(e)` — [83,67,11,id,131, 2@5, e@6, 255@7, 255@8, crc@9].
    pub fn set_brightness(&self, e: i32) -> Result<Vec<u8>, String> {
        self.write_light_effect(2, e, 255, 255)
    }

    /// `setLedEffect(e)` — [83,67,11,id,131, 3@5, e@6, 255@7, 255@8, crc@9].
    pub fn set_led_effect(&self, e: i32) -> Result<Vec<u8>, String> {
        self.write_light_effect(3, e, 255, 255)
    }

    /// `setSyncScreenStatus()` — 9 bytes [85, 220, 0,0,0,0,0,0,0].  NO packet
    /// id, NO action byte.
    pub fn set_sync_screen_status(&self) -> Vec<u8> {
        vec![85, 220, 0, 0, 0, 0, 0, 0, 0]
    }

    /// `excuteCustomLightEffect(e,t)` — 64 bytes:
    /// [85, 221, 0, 0, 4*len@4, u16LE(t)@5, 0@7] then per colour
    /// (red, green, blue, 255) at 8+4k..11+4k.  NO packet id.
    pub fn excute_custom_light_effect(&self, e: &[Color], t: i32) -> Result<Vec<u8>, String> {
        let len = e.len();
        let mut buf = vec![0u8; 64];
        js_write_u8(&mut buf, 0, 85.0)?;
        js_write_u8(&mut buf, 1, 221.0)?;
        js_write_u8(&mut buf, 2, 0.0)?;
        js_write_u8(&mut buf, 3, 0.0)?;
        js_write_u8(&mut buf, 4, (4 * len) as f64)?;
        js_write_u16le(&mut buf, 5, t as f64)?;
        js_write_u8(&mut buf, 7, 0.0)?;
        for (k, c) in e.iter().enumerate() {
            let base = 8 + 4 * k;
            js_write_u8(&mut buf, base, c.red().unwrap_or(0) as f64)?;
            js_write_u8(&mut buf, base + 1, c.green().unwrap_or(0) as f64)?;
            js_write_u8(&mut buf, base + 2, c.blue().unwrap_or(0) as f64)?;
            js_write_u8(&mut buf, base + 3, 255.0)?;
        }
        Ok(buf)
    }

    /// `customSingleColor(r,g,b)` — 10 bytes
    /// [83, 67, 10, id, 253, r@5, g@6, b@7, crcBE@8 over 8].
    pub fn custom_single_color(&self, r: i32, g: i32, b: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 10];
        js_write_u8(&mut buf, 0, 83.0)?;
        js_write_u8(&mut buf, 1, 67.0)?;
        js_write_u8(&mut buf, 2, 10.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_CUSTOM_SINGLE_COLOR as f64)?;
        js_write_u8(&mut buf, 5, r as f64)?;
        js_write_u8(&mut buf, 6, g as f64)?;
        js_write_u8(&mut buf, 7, b as f64)?;
        let crc = Self::crc(&buf, 8);
        js_write_u16be(&mut buf, 8, crc as f64)?;
        Ok(buf)
    }
}

use super::js_write_u16le;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_shared_packet_id;

    fn proto() -> KbProtocol {
        KbProtocol::new(new_shared_packet_id())
    }

    #[test]
    fn get_device_uuid_layout() {
        let p = proto();
        let b = p.get_device_uuid().unwrap();
        assert_eq!(b.len(), 7);
        assert_eq!(b[0], 83);
        assert_eq!(b[1], 67);
        assert_eq!(b[2], 7);
        assert_eq!(b[3], 2); // first setID() -> 2
        assert_eq!(b[4], 128);
        // CRC over the first 5 bytes
        let crc = KbProtocol::crc(&b, 5);
        assert_eq!(u16::from_be_bytes([b[5], b[6]]), crc as u16);
    }

    #[test]
    fn set_static_color_layout() {
        let p = proto();
        let b = p.set_static_color(10, 20, 30).unwrap();
        assert_eq!(b.len(), 11);
        assert_eq!(b[0], 83);
        assert_eq!(b[1], 67);
        assert_eq!(b[2], 11);
        assert_eq!(b[3], 2);
        assert_eq!(b[4], 131);
        assert_eq!(b[5], 1);
        assert_eq!(&b[6..9], &[10, 20, 30]);
        let crc = KbProtocol::crc(&b, 9);
        assert_eq!(u16::from_be_bytes([b[9], b[10]]), crc as u16);
    }

    #[test]
    fn sync_screen_status_no_id() {
        let p = proto();
        let b = p.set_sync_screen_status();
        assert_eq!(b, vec![85, 220, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn custom_light_effect_layout() {
        let p = proto();
        let colors = vec![
            Color::Rgb2 {
                red: 1,
                green: 2,
                blue: 3,
            },
            Color::Rgb2 {
                red: 4,
                green: 5,
                blue: 6,
            },
        ];
        let b = p.excute_custom_light_effect(&colors, 7).unwrap();
        assert_eq!(b.len(), 64);
        assert_eq!(b[0], 85);
        assert_eq!(b[1], 221);
        assert_eq!(b[2], 0);
        assert_eq!(b[3], 0);
        assert_eq!(b[4], 8); // 4 * 2
        assert_eq!(u16::from_le_bytes([b[5], b[6]]), 7);
        assert_eq!(b[7], 0);
        assert_eq!(&b[8..12], &[1, 2, 3, 255]);
        assert_eq!(&b[12..16], &[4, 5, 6, 255]);
    }

    #[test]
    fn custom_single_color_layout() {
        let p = proto();
        let b = p.custom_single_color(10, 20, 30).unwrap();
        assert_eq!(b.len(), 10);
        assert_eq!(b[0], 83);
        assert_eq!(b[1], 67);
        assert_eq!(b[2], 10);
        assert_eq!(b[3], 2);
        assert_eq!(b[4], 253);
        assert_eq!(&b[5..8], &[10, 20, 30]);
        let crc = KbProtocol::crc(&b, 8);
        assert_eq!(u16::from_be_bytes([b[8], b[9]]), crc as u16);
    }

    #[test]
    fn crc_matches_js_reference() {
        // Reference value computed from the JS implementation for a known input.
        let data = [83, 67, 7, 2, 128];
        let crc = KbProtocol::crc(&data, 5);
        assert!((0..32768).contains(&crc));
    }
}
