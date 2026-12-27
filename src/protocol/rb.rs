//! RB protocol for BLE / dongle devices — faithful port of module 62564.
//!
//! Actions: dongleChildrenInfo 0, notSyncEffect 2, setSyncScreenStatus 13,
//! setSyncScreen 128, setSectionLED 134, writeDeviceInfo 129, readDeviceInfo
//! 130, setLedEffect 133, setBrightness 135, setAutoOff 137, setDynamicSpeed
//! 138, setSoundSensitivity 139, setExternalAudio 145.
//!
//! The 20-byte "notSyncEffect" packets carry the 6-byte MAC at offset 5..10,
//! a sub-action at 11, values at 12..14, the SAME sub-action repeated at 15
//! and the same values at 16..18, then a checksum at 19.  `setLedQuantity`
//! is the exception: it uses u16BE at 12..13 and 16..17 with a single 255 at
//! 14 and 18.
//!
//! QUIRK — `setSyncScreen` here has NO "SC" header: it is a plain "RB" packet
//! with id@3, action@4, the four control bytes t/r/o/s at 5..8 and colour
//! triplets from offset 9 (length `10 + e.length`).

use super::{byte_or_zero, checksum, js_write_u16be, js_write_u8, write_rb, SharedPacketId};

pub const ACTION_DONGLE_CHILDREN_INFO: u8 = 0;
pub const ACTION_NOT_SYNC_EFFECT: u8 = 2;
pub const ACTION_SET_SYNC_SCREEN_STATUS: u8 = 13;
pub const ACTION_SET_SYNC_SCREEN: u8 = 128;
pub const ACTION_SET_SECTION_LED: u8 = 134;
pub const ACTION_WRITE_DEVICE_INFO: u8 = 129;
pub const ACTION_READ_DEVICE_INFO: u8 = 130;
pub const ACTION_SET_LED_EFFECT: u8 = 133;
pub const ACTION_SET_BRIGHTNESS: u8 = 135;
pub const ACTION_SET_AUTO_OFF: u8 = 137;
pub const ACTION_SET_DYNAMIC_SPEED: u8 = 138;
pub const ACTION_SET_SOUND_SENSITIVITY: u8 = 139;
pub const ACTION_SET_EXTERNAL_AUDIO: u8 = 145;

pub struct RbProtocol {
    packet_id: SharedPacketId,
}

impl RbProtocol {
    pub fn new(packet_id: SharedPacketId) -> Self {
        Self { packet_id }
    }

    fn set_id(&self) -> i32 {
        self.packet_id.lock().unwrap().set_id()
    }

    /// `getDongleInfo(e)` — 7 bytes.
    pub fn get_dongle_info(&self, e: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 7];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 7.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_DONGLE_CHILDREN_INFO as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 6, cks as f64)?;
        Ok(buf)
    }

    /// `setDeviceInfo(e,t,r,o,s)` — 13 bytes (5 arguments, unlike the USB one).
    pub fn set_device_info(
        &self,
        e: i32,
        t: i32,
        r: i32,
        o: i32,
        s: i32,
    ) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 13];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 13.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_WRITE_DEVICE_INFO as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        js_write_u8(&mut buf, 6, t as f64)?;
        js_write_u8(&mut buf, 7, r as f64)?;
        js_write_u8(&mut buf, 8, o as f64)?;
        js_write_u8(&mut buf, 9, 1.0)?;
        js_write_u16be(&mut buf, 10, s as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 12, cks as f64)?;
        Ok(buf)
    }

    /// `getDeviceInfo()` / `getDeviceFullInfo()` / `getDeviceID()` /
    /// `getLampAmount()` — identical 6-byte packets.
    pub fn get_device_info(&self) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 6];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 6.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_READ_DEVICE_INFO as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 5, cks as f64)?;
        Ok(buf)
    }

    pub fn get_device_full_info(&self) -> Result<Vec<u8>, String> {
        self.get_device_info()
    }

    pub fn get_device_id(&self) -> Result<Vec<u8>, String> {
        self.get_device_info()
    }

    pub fn get_lamp_amount(&self) -> Result<Vec<u8>, String> {
        self.get_device_info()
    }

    /// Build a 20-byte notSyncEffect packet.  `vals` are the three value
    /// slots at 12..14; `None` writes 255.  The same sub-action and values are
    /// repeated at 15..18.
    fn not_sync_effect(
        &self,
        mac: &[u8],
        sub: i32,
        vals: [Option<i32>; 3],
    ) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 20];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 20.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_NOT_SYNC_EFFECT as f64)?;
        for k in 0..6 {
            js_write_u8(&mut buf, 5 + k, byte_or_zero(mac, k) as f64)?;
        }
        js_write_u8(&mut buf, 11, sub as f64)?;
        js_write_u8(&mut buf, 12, vals[0].unwrap_or(255) as f64)?;
        js_write_u8(&mut buf, 13, vals[1].unwrap_or(255) as f64)?;
        js_write_u8(&mut buf, 14, vals[2].unwrap_or(255) as f64)?;
        js_write_u8(&mut buf, 15, sub as f64)?;
        js_write_u8(&mut buf, 16, vals[0].unwrap_or(255) as f64)?;
        js_write_u8(&mut buf, 17, vals[1].unwrap_or(255) as f64)?;
        js_write_u8(&mut buf, 18, vals[2].unwrap_or(255) as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 19, cks as f64)?;
        Ok(buf)
    }

    /// `setSwitchStatus(mac,t)`.
    pub fn set_switch_status(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 1, [Some(t), None, None])
    }

    /// `setSectionLED(mac,t,r,o)`.
    pub fn set_section_led(&self, mac: &[u8], t: i32, r: i32, o: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 3, [Some(t), Some(r), Some(o)])
    }

    /// `setSyncScreenStatus(mac,t)`.
    pub fn set_sync_screen_status(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 13, [Some(t), None, None])
    }

    /// `setLedEffect(mac,t,r)` — `o = (t===3) ? 6 : 4`, value `r` written at
    /// 12 and 16.  (The BLE device calls this as `setLedEffect(mac, e, t)`
    /// where `e` is the effect and `t` the value; the protocol picks `o` from
    /// its middle argument `t`.)
    pub fn set_led_effect(&self, mac: &[u8], t: i32, r: i32) -> Result<Vec<u8>, String> {
        let o = if t == 3 { 6 } else { 4 };
        self.not_sync_effect(mac, o, [Some(r), None, None])
    }

    /// `setBrightness(mac,t)` — clamps `t` to a minimum of 5.
    pub fn set_brightness(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        let v = if t < 5 { 5 } else { t };
        self.not_sync_effect(mac, 2, [Some(v), None, None])
    }

    /// `setDynamicSpeed(mac,t)` — clamps to 5..=100.
    pub fn set_dynamic_speed(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        let v = clamp_5_100(t);
        self.not_sync_effect(mac, 5, [Some(v), None, None])
    }

    /// `setSoundSensitivity(mac,t)` — clamps to 5..=100.
    pub fn set_sound_sensitivity(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        let v = clamp_5_100(t);
        self.not_sync_effect(mac, 7, [Some(v), None, None])
    }

    /// `setOpenUrl(mac,t)`.
    pub fn set_open_url(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 17, [Some(t), None, None])
    }

    /// `setLedQuantity(mac,t)` — u16BE at 12..13 and 16..17, 255 at 14/18.
    pub fn set_led_quantity(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 20];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 20.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_NOT_SYNC_EFFECT as f64)?;
        for k in 0..6 {
            js_write_u8(&mut buf, 5 + k, byte_or_zero(mac, k) as f64)?;
        }
        js_write_u8(&mut buf, 11, 8.0)?;
        js_write_u16be(&mut buf, 12, t as f64)?;
        js_write_u8(&mut buf, 14, 255.0)?;
        js_write_u8(&mut buf, 15, 8.0)?;
        js_write_u16be(&mut buf, 16, t as f64)?;
        js_write_u8(&mut buf, 18, 255.0)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 19, cks as f64)?;
        Ok(buf)
    }

    /// `setLineSequence(mac,t,r)`.
    pub fn set_line_sequence(&self, mac: &[u8], t: i32, r: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 12, [Some(t), Some(r), None])
    }

    /// `setDeviceLocation(mac,t)`.
    pub fn set_device_location(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 9, [Some(t), None, None])
    }

    /// `setEdgeNumber(mac,t)`.
    pub fn set_edge_number(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 10, [Some(t), None, None])
    }

    /// `setPowerDirection(mac,t)`.
    pub fn set_power_direction(&self, mac: &[u8], t: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 11, [Some(t), None, None])
    }

    /// `setWhiteBright(mac,t,r)`.
    pub fn set_white_bright(&self, mac: &[u8], t: i32, r: i32) -> Result<Vec<u8>, String> {
        self.not_sync_effect(mac, 24, [Some(t), Some(r), None])
    }

    /// `setAutoOff(e,t)` — 8 bytes.
    pub fn set_auto_off(&self, e: i32, t: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 8];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 8.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_AUTO_OFF as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        js_write_u8(&mut buf, 6, t as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 7, cks as f64)?;
        Ok(buf)
    }

    /// `setExternalAudio(e)` — 8 bytes, u16BE payload.
    pub fn set_external_audio(&self, e: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 8];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 8.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_EXTERNAL_AUDIO as f64)?;
        js_write_u16be(&mut buf, 5, e as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 7, cks as f64)?;
        Ok(buf)
    }

    /// `setSyncScreen(e,t,r,o,s)` — "RB" header, NO "SC" quirk.  Length
    /// `10 + e.length`; colour triplets from offset 9.
    pub fn set_sync_screen(
        &self,
        e: &[i32],
        t: i32,
        r: i32,
        o: i32,
        s: i32,
    ) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let len = 10 + e.len();
        let mut buf = vec![0u8; len];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, len as f64)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_SYNC_SCREEN as f64)?;
        js_write_u8(&mut buf, 5, t as f64)?;
        js_write_u8(&mut buf, 6, r as f64)?;
        js_write_u8(&mut buf, 7, o as f64)?;
        js_write_u8(&mut buf, 8, s as f64)?;
        let mut i = 0usize;
        while i < e.len() {
            let r = i + 9;
            for k in 0..3 {
                let v = *e.get(i + k).unwrap_or(&0) as f64;
                js_write_u8(&mut buf, r + k, v)?;
            }
            i += 3;
        }
        let cks = checksum(&buf);
        js_write_u8(&mut buf, len - 1, cks as f64)?;
        Ok(buf)
    }
}

fn clamp_5_100(t: i32) -> i32 {
    t.clamp(5, 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_shared_packet_id;

    fn proto() -> RbProtocol {
        RbProtocol::new(new_shared_packet_id())
    }

    #[test]
    fn get_dongle_info_layout() {
        let p = proto();
        let b = p.get_dongle_info(0).unwrap();
        assert_eq!(b.len(), 7);
        assert_eq!(&b[0..2], b"RB");
        assert_eq!(b[2], 7);
        assert_eq!(b[3], 2);
        assert_eq!(b[4], 0);
        assert_eq!(b[5], 0);
        let sum: u32 = b[..6].iter().map(|&x| x as u32).sum();
        assert_eq!(b[6], (sum % 256) as u8);
    }

    #[test]
    fn set_section_led_not_sync_layout() {
        let p = proto();
        let mac = [1, 2, 3, 4, 5, 6];
        let b = p.set_section_led(&mac, 10, 20, 30).unwrap();
        assert_eq!(b.len(), 20);
        assert_eq!(&b[0..2], b"RB");
        assert_eq!(b[2], 20);
        assert_eq!(b[3], 2);
        assert_eq!(b[4], 2);
        assert_eq!(&b[5..11], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(b[11], 3);
        assert_eq!(&b[12..15], &[10, 20, 30]);
        assert_eq!(b[15], 3);
        assert_eq!(&b[16..19], &[10, 20, 30]);
        let sum: u32 = b[..19].iter().map(|&x| x as u32).sum();
        assert_eq!(b[19], (sum % 256) as u8);
    }

    #[test]
    fn set_led_effect_subaction_selection() {
        let p = proto();
        let mac = [1, 2, 3, 4, 5, 6];
        // effect === 3 -> o = 6, value 42
        let b = p.set_led_effect(&mac, 3, 42).unwrap();
        assert_eq!(b[11], 6);
        assert_eq!(b[12], 42);
        // effect !== 3 -> o = 4
        let b2 = p.set_led_effect(&mac, 1, 42).unwrap();
        assert_eq!(b2[11], 4);
        assert_eq!(b2[12], 42);
    }

    #[test]
    fn set_sync_screen_no_sc_quirk() {
        let p = proto();
        let b = p.set_sync_screen(&[1, 2, 3], 16, 9, 16, 9).unwrap();
        assert_eq!(b.len(), 13); // 10 + 3
        assert_eq!(&b[0..2], b"RB");
        assert_eq!(b[2], 13);
        assert_eq!(b[3], 2);
        assert_eq!(b[4], 128);
        assert_eq!(b[5], 16);
        assert_eq!(b[6], 9);
        assert_eq!(b[7], 16);
        assert_eq!(b[8], 9);
        assert_eq!(&b[9..12], &[1, 2, 3]);
        let sum: u32 = b[..12].iter().map(|&x| x as u32).sum();
        assert_eq!(b[12], (sum % 256) as u8);
    }

    #[test]
    fn set_led_quantity_u16be() {
        let p = proto();
        let mac = [1, 2, 3, 4, 5, 6];
        let b = p.set_led_quantity(&mac, 0x1234).unwrap();
        assert_eq!(b.len(), 20);
        assert_eq!(b[11], 8);
        assert_eq!(u16::from_be_bytes([b[12], b[13]]), 0x1234);
        assert_eq!(b[14], 255);
        assert_eq!(b[15], 8);
        assert_eq!(u16::from_be_bytes([b[16], b[17]]), 0x1234);
        assert_eq!(b[18], 255);
    }

    #[test]
    fn brightness_clamps_minimum() {
        let p = proto();
        let mac = [0; 6];
        let b = p.set_brightness(&mac, 2).unwrap();
        assert_eq!(b[12], 5);
        let b2 = p.set_brightness(&mac, 80).unwrap();
        assert_eq!(b2[12], 80);
    }
}
