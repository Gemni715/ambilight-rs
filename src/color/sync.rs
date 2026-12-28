//! Ring-buffer colour smoothing — faithful port of `A(e, t, r)` from module
//! 90337.
//!
//! ```js
//! A=(e,t,r)=>{
//!   e[t]||(e[t]=[]);
//!   const n=e[t];
//!   n.length>=10&&n.shift(),
//!   n.push(r);
//!   return (e=>{
//!     if(0===e.length)return[];
//!     const t=e.length,r=e[0].length,n=Array.from({length:r},(()=>({red:0,green:0,blue:0})));
//!     return e.forEach((e=>{e.forEach(((e,t)=>{n[t].red+=e.red,n[t].green+=e.green,n[t].blue+=e.blue}))})),
//!     n.forEach((e=>{e.red=Math.round(e.red/t),e.green=Math.round(e.green/t),e.blue=Math.round(e.blue/t)})),
//!     n
//!   })(n)
//! }
//! ```
//!
//! The ring map is keyed by device uuid; each device keeps at most 10 frames.
//! The averaged frame is the per-pixel mean over ALL buffered frames (sum /
//! `ring.length`), rounded half-up (`Math.round`).  An `undefined` pixel makes
//! its channel `NaN` (JS `undefined` added to a number); `NaN` is stored as 0
//! downstream.

use std::collections::HashMap;

use super::Color;

/// `A(ringMap, uuid, frame)` — push `frame` into the uuid's ring (max 10) and
/// return the ring average.  `frame` is consumed.
pub fn ring_average(
    ring_map: &mut HashMap<String, Vec<Vec<Color>>>,
    uuid: &str,
    frame: Vec<Color>,
) -> Vec<Color> {
    let ring = ring_map.entry(uuid.to_string()).or_default();
    if ring.len() >= 10 {
        ring.remove(0);
    }
    ring.push(frame);

    if ring.is_empty() {
        return Vec::new();
    }
    let t = ring.len();
    let r = ring[0].len();

    let mut acc_r = vec![0f64; r];
    let mut acc_g = vec![0f64; r];
    let mut acc_b = vec![0f64; r];

    for f in ring.iter() {
        for idx in 0..r {
            let pixel = f.get(idx).copied().unwrap_or(Color::Undefined);
            // JS `n[t].red += e.red` — an undefined/missing `.red` yields NaN,
            // which poisons the accumulator.
            match (pixel.red(), pixel.green(), pixel.blue()) {
                (Some(red), Some(green), Some(blue)) => {
                    acc_r[idx] += red as f64;
                    acc_g[idx] += green as f64;
                    acc_b[idx] += blue as f64;
                }
                _ => {
                    acc_r[idx] = f64::NAN;
                    acc_g[idx] = f64::NAN;
                    acc_b[idx] = f64::NAN;
                }
            }
        }
    }

    let t_f = t as f64;
    let mut out: Vec<Color> = Vec::with_capacity(r);
    // The frame just pushed (the current sample) — black pixels turn the
    // light off immediately, skipping the ring mean.
    let current = ring.last();
    for idx in 0..r {
        let is_black = match current.and_then(|f| f.get(idx)).copied() {
            Some(Color::Rgb2 { red, green, blue }) => red == 0 && green == 0 && blue == 0,
            Some(Color::RgbBoth {
                red, green, blue, ..
            }) => red == 0 && green == 0 && blue == 0,
            Some(Color::Rgb { r, g, b }) => r == 0 && g == 0 && b == 0,
            Some(Color::Black) => true,
            _ => false,
        };
        if is_black {
            out.push(Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0,
            });
            continue;
        }
        let red = if acc_r[idx].is_nan() {
            0
        } else {
            js_round(acc_r[idx] / t_f)
        };
        let green = if acc_g[idx].is_nan() {
            0
        } else {
            js_round(acc_g[idx] / t_f)
        };
        let blue = if acc_b[idx].is_nan() {
            0
        } else {
            js_round(acc_b[idx] / t_f)
        };
        out.push(Color::Rgb2 { red, green, blue });
    }
    out
}

/// JS `Math.round` — rounds half UP (toward +Infinity).  Distinct from Rust
/// `.round()` (half away from zero) only for negatives; channel sums are
/// non-negative so the results agree, but implement it exactly anyway.
fn js_round(x: f64) -> i32 {
    if x.is_nan() {
        0
    } else {
        (x + 0.5).floor() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_frame_average_is_identity() {
        let mut map = HashMap::new();
        let frame = vec![
            Color::Rgb2 {
                red: 10,
                green: 20,
                blue: 30,
            },
            Color::Rgb2 {
                red: 40,
                green: 50,
                blue: 60,
            },
        ];
        let out = ring_average(&mut map, "u", frame);
        assert_eq!(
            out,
            vec![
                Color::Rgb2 {
                    red: 10,
                    green: 20,
                    blue: 30
                },
                Color::Rgb2 {
                    red: 40,
                    green: 50,
                    blue: 60
                },
            ]
        );
    }

    #[test]
    fn two_frames_average() {
        let mut map = HashMap::new();
        ring_average(
            &mut map,
            "u",
            vec![Color::Rgb2 {
                red: 10,
                green: 0,
                blue: 0,
            }],
        );
        let out = ring_average(
            &mut map,
            "u",
            vec![Color::Rgb2 {
                red: 21,
                green: 0,
                blue: 0,
            }],
        );
        // (10+21)/2 = 15.5 -> Math.round -> 16
        assert_eq!(
            out,
            vec![Color::Rgb2 {
                red: 16,
                green: 0,
                blue: 0
            }]
        );
    }

    #[test]
    fn black_turns_off_immediately() {
        let mut map = HashMap::new();
        ring_average(
            &mut map,
            "u",
            vec![Color::Rgb2 {
                red: 255,
                green: 255,
                blue: 255,
            }],
        );
        // Current pixel is black: output must be black, not the mean with
        // the previous bright frame (which would leave the light dimly lit).
        let out = ring_average(
            &mut map,
            "u",
            vec![Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0,
            }],
        );
        assert_eq!(
            out,
            vec![Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0
            }]
        );
    }

    #[test]
    fn ring_caps_at_ten() {
        let mut map = HashMap::new();
        for i in 0..15 {
            ring_average(
                &mut map,
                "u",
                vec![Color::Rgb2 {
                    red: i,
                    green: 0,
                    blue: 0,
                }],
            );
        }
        let ring = &map["u"];
        assert_eq!(ring.len(), 10);
        // last 10 frames are 5..=14 -> sum=95, avg=9.5 -> 10
        assert_eq!(
            ring[0],
            vec![Color::Rgb2 {
                red: 5,
                green: 0,
                blue: 0
            }]
        );
    }

    #[test]
    fn undefined_pixel_is_nan_to_zero() {
        let mut map = HashMap::new();
        ring_average(&mut map, "u", vec![Color::Undefined]);
        let out = ring_average(
            &mut map,
            "u",
            vec![Color::Rgb2 {
                red: 100,
                green: 0,
                blue: 0,
            }],
        );
        // first frame undefined poisons the accumulator -> NaN -> 0
        assert_eq!(
            out,
            vec![Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0
            }]
        );
    }
}
