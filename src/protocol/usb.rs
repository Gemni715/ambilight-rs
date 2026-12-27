//! USB / hid LIGHT protocol — faithful port of module 60895.
//!
//! Actions: setSyncScreen 128, setSectionLED 134, writeDeviceInfo 129,
//! readDeviceInfo 130, readDeviceUUID 131, setLedEffect 133, setBrightness 135,
//! setAutoOff 137, setDynamicSpeed 138, setSoundSensitivity 139,
//! setExternalAudio 145, setOpenUrl 147, setLampsAmount 149, setWhiteBright 150,
//! turnOffLight 151, setComputerRhythm 152.
//!
//! QUIRK — `setSyncScreen`: header is "SC" (83,67) with a u16BE length at
//! offset 2, the packet id sits at offset **4** and the action at offset
//! **5** (all other actions put the id at 3 and the action at 4).  Byte 3 is
//! the low byte of the u16BE length.
//!
//! QUIRK — `setSectionLED`: 5-byte segments start at offset **5** (not 6),
//! total length `6 + e.length`.
//!
//! QUIRK — `setLedQuantity(e,t,r,n,i)` delegates to `setDeviceInfo(e,t,r,n)`,
//! dropping the 5th argument.

use super::{byte_or_zero, checksum, js_write_u16be, js_write_u8, write_rb, SharedPacketId};

pub const ACTION_SET_SYNC_SCREEN: u8 = 128;
pub const ACTION_SET_SECTION_LED: u8 = 134;
pub const ACTION_WRITE_DEVICE_INFO: u8 = 129;
pub const ACTION_READ_DEVICE_INFO: u8 = 130;
pub const ACTION_READ_DEVICE_UUID: u8 = 131;
pub const ACTION_SET_LED_EFFECT: u8 = 133;
pub const ACTION_SET_BRIGHTNESS: u8 = 135;
pub const ACTION_SET_AUTO_OFF: u8 = 137;
pub const ACTION_SET_DYNAMIC_SPEED: u8 = 138;
pub const ACTION_SET_SOUND_SENSITIVITY: u8 = 139;
pub const ACTION_SET_EXTERNAL_AUDIO: u8 = 145;
pub const ACTION_SET_OPEN_URL: u8 = 147;
pub const ACTION_SET_LAMPS_AMOUNT: u8 = 149;
pub const ACTION_SET_WHITE_BRIGHT: u8 = 150;
pub const ACTION_TURN_OFF_LIGHT: u8 = 151;
pub const ACTION_SET_COMPUTER_RHYTHM: u8 = 152;

pub struct UsbProtocol {
    packet_id: SharedPacketId,
}

impl UsbProtocol {
    pub fn new(packet_id: SharedPacketId) -> Self {
        Self { packet_id }
    }

    fn set_id(&self) -> i32 {
        self.packet_id.lock().unwrap().set_id()
    }

    /// `setDeviceInfo(e,t,r,o)` — 13 bytes.
    pub fn set_device_info(&self, e: i32, t: i32, r: i32, o: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 13];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 13.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_WRITE_DEVICE_INFO as f64)?;
        js_write_u16be(&mut buf, 5, e as f64)?;
        js_write_u8(&mut buf, 7, t as f64)?;
        js_write_u8(&mut buf, 8, r as f64)?;
        js_write_u8(&mut buf, 9, 1.0)?;
        js_write_u16be(&mut buf, 10, o as f64)?;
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

    /// `getDeviceUUID()` — action 131.
    pub fn get_device_uuid(&self) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 6];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 6.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_READ_DEVICE_UUID as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 5, cks as f64)?;
        Ok(buf)
    }

    /// `setSectionLED(e)` — 5-byte segments from offset 5, length `6+e.length`.
    pub fn set_section_led(&self, e: &[i32]) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let len = 6 + e.len();
        let mut buf = vec![0u8; len];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, len as f64)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_SECTION_LED as f64)?;
        let mut t = 0usize;
        while t < e.len() {
            let r = t + 5;
            for k in 0..5 {
                let v = *e.get(t + k).unwrap_or(&0) as f64;
                js_write_u8(&mut buf, r + k, v)?;
            }
            t += 5;
        }
        let cks = checksum(&buf);
        js_write_u8(&mut buf, len - 1, cks as f64)?;
        Ok(buf)
    }

    /// `setSyncScreen(e)` — "SC" header QUIRK: id@4, action@5, 5-byte
    /// segments from offset 6, length `7+e.length`.
    pub fn set_sync_screen(&self, e: &[i32]) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let len = 7 + e.len();
        let mut buf = vec![0u8; len];
        buf[0] = 83; // 'S'
        buf[1] = 67; // 'C'
        js_write_u16be(&mut buf, 2, len as f64)?;
        js_write_u8(&mut buf, 4, id)?;
        js_write_u8(&mut buf, 5, ACTION_SET_SYNC_SCREEN as f64)?;
        let mut t = 0usize;
        while t < e.len() {
            let r = t + 6;
            for k in 0..5 {
                let v = *e.get(t + k).unwrap_or(&0) as f64;
                js_write_u8(&mut buf, r + k, v)?;
            }
            t += 5;
        }
        let cks = checksum(&buf);
        js_write_u8(&mut buf, len - 1, cks as f64)?;
        Ok(buf)
    }

    /// `setLedEffect(e,t)` — 8 bytes.
    pub fn set_led_effect(&self, e: i32, t: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 8];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 8.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_LED_EFFECT as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        js_write_u8(&mut buf, 6, t as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 7, cks as f64)?;
        Ok(buf)
    }

    /// `setBrightness(e)` — 7 bytes.
    pub fn set_brightness(&self, e: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 7];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 7.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_BRIGHTNESS as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 6, cks as f64)?;
        Ok(buf)
    }

    /// `setDynamicSpeed(e)` — 7 bytes.
    pub fn set_dynamic_speed(&self, e: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 7];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 7.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_DYNAMIC_SPEED as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 6, cks as f64)?;
        Ok(buf)
    }

    /// `setSoundSensitivity(e)` — 7 bytes.
    pub fn set_sound_sensitivity(&self, e: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 7];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 7.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_SOUND_SENSITIVITY as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 6, cks as f64)?;
        Ok(buf)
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

    /// `setOpenUrl(e)` — 7 bytes.
    pub fn set_open_url(&self, e: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 7];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 7.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_OPEN_URL as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 6, cks as f64)?;
        Ok(buf)
    }

    /// `setLampsAmount(e)` — 7 bytes.
    pub fn set_lamps_amount(&self, e: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 7];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 7.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_LAMPS_AMOUNT as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 6, cks as f64)?;
        Ok(buf)
    }

    /// `setWhiteBright(e,t)` — 8 bytes.
    pub fn set_white_bright(&self, e: i32, t: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 8];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 8.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_WHITE_BRIGHT as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        js_write_u8(&mut buf, 6, t as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 7, cks as f64)?;
        Ok(buf)
    }

    /// `turnOffLight()` — 6 bytes.
    pub fn turn_off_light(&self) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 6];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 6.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_TURN_OFF_LIGHT as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 5, cks as f64)?;
        Ok(buf)
    }

    /// `setComputerRhythm(e,t)` — 8 bytes.
    pub fn set_computer_rhythm(&self, e: i32, t: i32) -> Result<Vec<u8>, String> {
        let id = self.set_id() as f64;
        let mut buf = vec![0u8; 8];
        write_rb(&mut buf);
        js_write_u8(&mut buf, 2, 8.0)?;
        js_write_u8(&mut buf, 3, id)?;
        js_write_u8(&mut buf, 4, ACTION_SET_COMPUTER_RHYTHM as f64)?;
        js_write_u8(&mut buf, 5, e as f64)?;
        js_write_u8(&mut buf, 6, t as f64)?;
        let cks = checksum(&buf);
        js_write_u8(&mut buf, 7, cks as f64)?;
        Ok(buf)
    }

    /// `setLedQuantity(e,t,r,n,i)` — delegates to setDeviceInfo, 5th arg dropped.
    pub fn set_led_quantity(
        &self,
        e: i32,
        t: i32,
        r: i32,
        n: i32,
        _i: i32,
    ) -> Result<Vec<u8>, String> {
        self.set_device_info(e, t, r, n)
    }
}

/// Helper used by the hid device: read a byte with the `byte_or_zero`
/// semantics (kept here so the device layer can reuse it).
pub fn resp_byte(resp: &[u8], idx: usize) -> u8 {
    byte_or_zero(resp, idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_shared_packet_id;

    fn proto() -> UsbProtocol {
        UsbProtocol::new(new_shared_packet_id())
    }

    #[test]
    fn get_device_info_layout() {
        let p = proto();
        let b = p.get_device_info().unwrap();
        assert_eq!(b.len(), 6);
        assert_eq!(&b[0..2], b"RB");
        assert_eq!(b[2], 6);
        assert_eq!(b[3], 2); // first setID() call returns 2
        assert_eq!(b[4], 130);
        // checksum over ALL 6 bytes [R,B,6,2,130,0] = 82+66+6+2+130+0 = 286
        // -> 286 % 256 = 30  (JS `i(t)` sums the whole buffer incl. header).
        assert_eq!(b[5], 30);
    }

    #[test]
    fn set_device_info_layout() {
        let p = proto();
        let b = p.set_device_info(0x1234, 5, 60, 254).unwrap();
        assert_eq!(b.len(), 13);
        assert_eq!(&b[0..2], b"RB");
        assert_eq!(b[2], 13);
        assert_eq!(b[3], 2);
        assert_eq!(b[4], 129);
        assert_eq!(u16::from_be_bytes([b[5], b[6]]), 0x1234);
        assert_eq!(b[7], 5);
        assert_eq!(b[8], 60);
        assert_eq!(b[9], 1);
        assert_eq!(u16::from_be_bytes([b[10], b[11]]), 254);
        let sum: u32 = b[..12].iter().map(|&x| x as u32).sum();
        assert_eq!(b[12], (sum % 256) as u8);
    }

    #[test]
    fn set_section_led_segments_at_offset_5() {
        let p = proto();
        // one 5-byte segment: [1, 10, 20, 30, 40]
        let b = p.set_section_led(&[1, 10, 20, 30, 40]).unwrap();
        assert_eq!(b.len(), 11); // 6 + 5
        assert_eq!(&b[0..2], b"RB");
        assert_eq!(b[2], 11);
        assert_eq!(b[3], 2);
        assert_eq!(b[4], 134);
        assert_eq!(&b[5..10], &[1, 10, 20, 30, 40]);
        let sum: u32 = b[..10].iter().map(|&x| x as u32).sum();
        assert_eq!(b[10], (sum % 256) as u8);
    }

    #[test]
    fn set_section_led_fractional_segment_overflows() {
        let p = proto();
        // QUIRK: buffer is `6+e.len()` bytes, but the segment loop ALWAYS writes
        // 5-byte segments.  For 7 values the 2nd segment writes offsets 10..14,
        // but the buffer only has indices 0..12 -> Node's writeUInt8 throws
        // RangeError (offset 13 out of range).  Faithful port returns Err.
        let r = p.set_section_led(&[1, 2, 3, 4, 5, 6, 7]);
        assert!(r.is_err());
        // 9 values (len % 5 == 4) does NOT overflow: offsets 10..14 fit in a
        // 15-byte buffer; the trailing undefined byte is overwritten by the
        // checksum, so b[5..14] holds e[0..8].
        let b = p.set_section_led(&[1, 2, 3, 4, 5, 6, 7, 8, 9]).unwrap();
        assert_eq!(b.len(), 15); // 6 + 9
        assert_eq!(&b[5..14], &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn set_sync_screen_sc_quirk() {
        let p = proto();
        let b = p.set_sync_screen(&[1, 2, 3, 4, 5]).unwrap();
        assert_eq!(b.len(), 12); // 7 + 5
        assert_eq!(&b[0..2], b"SC");
        assert_eq!(u16::from_be_bytes([b[2], b[3]]), 12);
        assert_eq!(b[3], 12); // low byte of u16BE length
        assert_eq!(b[4], 2); // packet id at offset 4 (QUIRK)
        assert_eq!(b[5], 128); // action at offset 5 (QUIRK)
        assert_eq!(&b[6..11], &[1, 2, 3, 4, 5]);
        let sum: u32 = b[..11].iter().map(|&x| x as u32).sum();
        assert_eq!(b[11], (sum % 256) as u8);
    }

    #[test]
    fn turn_off_light_layout() {
        let p = proto();
        let b = p.turn_off_light().unwrap();
        assert_eq!(b.len(), 6);
        assert_eq!(&b[0..2], b"RB");
        assert_eq!(b[4], 151);
        let sum: u32 = b[..5].iter().map(|&x| x as u32).sum();
        assert_eq!(b[5], (sum % 256) as u8);
    }

    #[test]
    fn set_led_quantity_drops_fifth_arg() {
        let p = proto();
        let a = p.set_led_quantity(0x1234, 5, 60, 254, 99).unwrap();
        let b = p.set_device_info(0x1234, 5, 60, 254).unwrap();
        // packet ids differ (each call increments), but layouts match
        assert_eq!(a.len(), b.len());
        assert_eq!(a[4], b[4]);
        assert_eq!(&a[5..12], &b[5..12]);
    }
}
