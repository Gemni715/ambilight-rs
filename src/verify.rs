//! Faithful port of the DX Light device verification module (18272).
//!
//! ```js
//! class i {
//!   static PID_LENGTH = 6;
//!   static MAC_LENGTH = 50;
//!   static SALT_LENGTH = 12;
//!   static HMAC_LENGTH = 32;
//!   static K = [26,63,124,146,213,230,169,11,77,136,242,51,199,113,158,5,43,
//!              100,168,223,2,94,145,236,118,57,172,208,69,123,179,24];
//!   static verify(e, t) {
//!     try {
//!       const r = t.slice(0, 6);                 // pid
//!       const i = t.slice(6, 18);                // salt
//!       const o = t.slice(18);                   // hmac
//!       const s = r.concat(e, i);                // pid || uuid || salt
//!       const a = crypto.createHmac("sha256", Buffer.from(i.K));
//!       a.update(Buffer.from(s));
//!       const c = a.digest();
//!       return crypto.timingSafeEqual(c, Buffer.from(o));
//!     } catch (e) { return false; }
//!   }
//! }
//! ```
//! `e` is the UUID byte array (6 bytes), `t` the activation byte array
//! (pid 6 | salt 12 | hmac 32 = 50 bytes).  A length mismatch makes
//! `timingSafeEqual` throw, which the catch turns into `false`.

use hmac::{Hmac, Mac};
use sha2::Sha256;

const K: [u8; 32] = [
    26, 63, 124, 146, 213, 230, 169, 11, 77, 136, 242, 51, 199, 113, 158, 5, 43, 100, 168, 223, 2,
    94, 145, 236, 118, 57, 172, 208, 69, 123, 179, 24,
];

/// Timing-safe equality mirroring `crypto.timingSafeEqual` (throws on length
/// mismatch -> we return false).
fn timing_safe_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub fn verify(uuid_bytes: &[u8], activation: &[u8]) -> bool {
    // JS slice() clamps instead of throwing; a short activation buffer yields
    // a short hmac slice which fails the length check below.
    let pid = &activation[..activation.len().min(6)];
    let salt = activation.get(6..activation.len().min(18)).unwrap_or(&[]);
    let hmac = activation.get(18..).unwrap_or(&[]);

    let mut msg: Vec<u8> = Vec::with_capacity(pid.len() + uuid_bytes.len() + salt.len());
    msg.extend_from_slice(pid);
    msg.extend_from_slice(uuid_bytes);
    msg.extend_from_slice(salt);

    let mut mac = match Hmac::<Sha256>::new_from_slice(&K) {
        Ok(m) => m,
        Err(_) => return false,
    };
    mac.update(&msg);
    let digest = mac.finalize().into_bytes();
    timing_safe_eq(&digest, hmac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_activation_fails() {
        assert!(!verify(&[1, 2, 3, 4, 5, 6], &[4u8; 6]));
        assert!(!verify(&[1, 2, 3, 4, 5, 6], &[]));
    }

    #[test]
    fn wrong_hmac_fails() {
        let activation = vec![0u8; 50];
        // pid/salt zeros, hmac all 0xff -> will not match
        assert!(!verify(&[0u8; 6], &activation));
    }

    #[test]
    fn correct_hmac_passes() {
        let uuid = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        let mut activation = vec![0u8; 50];
        activation[..6].copy_from_slice(&uuid); // pid == uuid bytes (self-consistent)
        let mut msg: Vec<u8> = Vec::new();
        msg.extend_from_slice(&activation[..6]);
        msg.extend_from_slice(&uuid);
        msg.extend_from_slice(&activation[6..18]);
        let mut mac = Hmac::<Sha256>::new_from_slice(&K).unwrap();
        mac.update(&msg);
        let digest = mac.finalize().into_bytes();
        activation[18..50].copy_from_slice(&digest);
        assert!(verify(&uuid, &activation));
    }
}
