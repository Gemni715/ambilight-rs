//! Perceptual colour enhancement — NEW pipeline stage (mission
//! "APRIMORAMENTO ABSOLUTO", priority 1: visual quality / colour intensity).
//!
//! The original DX Light applies only the legacy `syncSaturation` HSL boost
//! (module 79539, default `0` = off), so out-of-the-box colours stay washed
//! out.  This stage adds a modern, hue-preserving enhancement applied to the
//! per-lamp grid colours right after per-device calibration:
//!
//!   1. **Dark-tone lift** — colours whose brightest channel is below
//!      `dark_lift` are scaled up (hue preserved) so dark scenes stay
//!      visible instead of collapsing to black (the original
//!      `convertToBlack(20)` would kill them).
//!   2. **Perceptual saturation boost** — the HSV saturation is multiplied
//!      by `saturation` (capped at 1).  Already-saturated colours are
//!      untouched; washed-out/low-saturation colours gain vividness.
//!   3. **Luminance gamma compensation** — the HSV value is raised to
//!      `gamma` (`< 1` brightens midtones).  Hue and saturation are
//!      preserved; only brightness changes.
//!
//! Hue is preserved by every step.  The electrical limit (per-segment channel
//! sum <= 255) is enforced DOWNSTREAM by `lowLightForSync`, so enhancement can
//! never push the LED strip past its safe operating range.  All parameters
//! are configurable and reversible (`saturation = 1.0`, `gamma = 1.0`,
//! `dark_lift = 0` reproduces the un-enhanced colours).
//!
//! This module is NOT a faithful port — it is the mission's new colour
//! pipeline.  The faithful path remains available via the config.

use super::Color;

/// Enhancement parameters (see `crate::config::Store`).
#[derive(Debug, Clone, Copy)]
pub struct Enhancer {
    /// HSV saturation multiplier.  `1.0` = off, `> 1` = more vivid
    /// (capped so no channel clips).  Default 2.6 (vivid preset).
    pub saturation: f64,
    /// Luminance gamma applied to the HSV value.  `< 1.0` brightens
    /// midtones, `1.0` = off.  Default 0.82 (vivid preset).
    pub gamma: f64,
    /// Minimum brightness floor for dark colours: any colour whose brightest
    /// channel is below this value is scaled up (hue preserved) so it stays
    /// visible.  `0` = off.  Default 45 (vivid preset).
    pub dark_lift: i32,
}

impl Default for Enhancer {
    fn default() -> Self {
        // Vivid preset (mission: "cores o mais fortes/vívidas possíveis").
        // Every value stays inside the config clamps (saturation <= 3.0,
        // gamma >= 0.2, dark_lift <= 128) and the hue is preserved by all
        // three steps, so pure hues (blue, red, ...) keep their identity.
        Self {
            saturation: 2.6,
            gamma: 0.82,
            dark_lift: 45,
        }
    }
}

impl Enhancer {
    /// Build from resolved store values.
    pub fn from_store(saturation: f64, gamma: f64, dark_lift: i32) -> Self {
        Self {
            saturation,
            gamma,
            dark_lift,
        }
    }

    /// Apply to a whole grid (allocates a new vector; the grid is small —
    /// `cols * rows`, e.g. 16x9 = 144 entries).
    pub fn apply(&self, colors: &[Color]) -> Vec<Color> {
        colors.iter().map(|&c| self.apply_one(c)).collect()
    }

    /// Apply to a single colour, preserving its JS object shape.
    pub fn apply_one(&self, c: Color) -> Color {
        match c {
            Color::Black | Color::Undefined => c,
            Color::Rgb { r, g, b } => {
                let (r, g, b) = self.enhance(r as f64, g as f64, b as f64);
                Color::Rgb { r, g, b }
            }
            Color::Rgb2 { red, green, blue } => {
                let (r, g, b) = self.enhance(red as f64, green as f64, blue as f64);
                Color::Rgb2 {
                    red: r,
                    green: g,
                    blue: b,
                }
            }
            Color::RgbBoth {
                r,
                g,
                b,
                red,
                green,
                blue,
            } => {
                let (nr, ng, nb) = self.enhance(r as f64, g as f64, b as f64);
                // Both property sets describe the same colour: keep them
                // consistent.
                let _ = (red, green, blue);
                Color::RgbBoth {
                    r: nr,
                    g: ng,
                    b: nb,
                    red: nr,
                    green: ng,
                    blue: nb,
                }
            }
        }
    }

    /// Core enhancement on float RGB in 0..255.  Returns rounded i32 in
    /// 0..=255.
    fn enhance(&self, r: f64, g: f64, b: f64) -> (i32, i32, i32) {
        // 1. Dark-tone lift (hue-preserving scale).
        let mut v = [r, g, b];
        let max0 = v.iter().copied().fold(f64::MIN, f64::max);
        if self.dark_lift > 0 && max0 > 0.0 && max0 < self.dark_lift as f64 {
            let scale = self.dark_lift as f64 / max0;
            for x in v.iter_mut() {
                *x *= scale;
            }
        }

        // 2+3. HSV saturation boost + value gamma (hue preserved).
        let (h, s, val) = rgb_to_hsv(v[0], v[1], v[2]);
        let s = if self.saturation != 1.0 {
            (s * self.saturation).min(1.0)
        } else {
            s
        };
        let val = if self.gamma != 1.0 && val > 0.0 {
            (val.powf(self.gamma)).min(1.0)
        } else {
            val
        };

        let (nr, ng, nb) = hsv_to_rgb(h, s, val);
        (clamp255(nr), clamp255(ng), clamp255(nb))
    }
}

fn clamp255(x: f64) -> i32 {
    if x <= 0.0 {
        0
    } else if x >= 255.0 {
        255
    } else {
        x.round() as i32
    }
}

/// RGB (0..255) -> HSV (h in 0..1, s in 0..1, v in 0..1).
fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let v = max / 255.0;
    let s = if max <= 0.0 { 0.0 } else { d / max };
    let mut h = if d <= 0.0 {
        0.0
    } else if max == r {
        (g - b) / d
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    if h < 0.0 {
        h += 1.0;
    }
    (h, s, v)
}

/// HSV (h in 0..1, s in 0..1, v in 0..1) -> RGB (0..255 floats).
fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let h = h.rem_euclid(1.0);
    let hh = h * 6.0;
    let i = (hh.floor() as i32).clamp(0, 5);
    let f = hh - i as f64;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    // Sector table (H/60 sector -> RGB blend).  Sector 4 covers hues
    // [240°,300°) (blue->magenta) and sector 5 [300°,360°) (magenta->red).
    // These two were once swapped, which rotated R<->B for every hue in
    // [240°,360°): pure blue (0,0,255) came out magenta (255,0,255) — the
    // "azul veio roxo" bug.  Sector 4 = (t, p, v), sector 5 = (v, p, q).
    let (r, g, b) = match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    (r * 255.0, g * 255.0, b * 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Enhancer {
        Enhancer {
            saturation: 1.0,
            gamma: 1.0,
            dark_lift: 0,
        }
    }

    #[test]
    fn identity_is_noop() {
        let e = identity();
        for c in [
            Color::Rgb2 {
                red: 200,
                green: 100,
                blue: 50,
            },
            Color::Rgb {
                r: 10,
                g: 20,
                b: 30,
            },
            Color::Black,
            Color::Undefined,
            Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0,
            },
        ] {
            assert_eq!(e.apply_one(c), c, "identity changed {c:?}");
        }
    }

    #[test]
    fn dark_tones_are_lifted() {
        let e = Enhancer {
            saturation: 1.0,
            gamma: 1.0,
            dark_lift: 40,
        };
        // (10,20,30): max 30 < 40 -> scaled by 40/30 -> (13.3,26.7,40)
        match e.apply_one(Color::Rgb2 {
            red: 10,
            green: 20,
            blue: 30,
        }) {
            Color::Rgb2 { red, green, blue } => {
                assert!((13..=14).contains(&red), "red {red}");
                assert!((26..=27).contains(&green), "green {green}");
                assert!((39..=41).contains(&blue), "blue {blue}");
            }
            _ => panic!("expected Rgb2"),
        }
        // A colour already above the floor is untouched.
        assert_eq!(
            e.apply_one(Color::Rgb2 {
                red: 100,
                green: 50,
                blue: 25
            }),
            Color::Rgb2 {
                red: 100,
                green: 50,
                blue: 25
            }
        );
    }

    #[test]
    fn pure_black_stays_black() {
        let e = Enhancer {
            saturation: 1.4,
            gamma: 0.9,
            dark_lift: 40,
        };
        assert_eq!(
            e.apply_one(Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0
            }),
            Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0
            }
        );
        assert_eq!(e.apply_one(Color::Black), Color::Black);
    }

    #[test]
    fn saturation_boost_preserves_hue() {
        let e = Enhancer {
            saturation: 2.0,
            gamma: 1.0,
            dark_lift: 0,
        };
        // (200,100,50): HSV s ~ 0.75 -> boosted; hue (red-orange) preserved.
        match e.apply_one(Color::Rgb2 {
            red: 200,
            green: 100,
            blue: 50,
        }) {
            Color::Rgb2 { red, green, blue } => {
                // Channel ordering preserved (r > g > b).
                assert!(
                    red > green && green > blue,
                    "hue order lost: {red},{green},{blue}"
                );
                // More vivid than the input: the spread between max and min
                // channels increases.
                let spread_in = 200 - 50;
                let spread_out = red - blue;
                assert!(spread_out >= spread_in, "spread {spread_out} < {spread_in}");
            }
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn gray_is_not_tinted() {
        let e = Enhancer {
            saturation: 2.0,
            gamma: 1.0,
            dark_lift: 0,
        };
        // s = 0 -> stays gray (no colour cast on neutrals).
        assert_eq!(
            e.apply_one(Color::Rgb2 {
                red: 128,
                green: 128,
                blue: 128
            }),
            Color::Rgb2 {
                red: 128,
                green: 128,
                blue: 128
            }
        );
    }

    #[test]
    fn gamma_brightens_dark_midtones() {
        let e = Enhancer {
            saturation: 1.0,
            gamma: 0.5,
            dark_lift: 0,
        };
        // (50,50,50): v = 50/255 = 0.196 -> 0.196^0.5 = 0.443 -> ~113
        match e.apply_one(Color::Rgb2 {
            red: 50,
            green: 50,
            blue: 50,
        }) {
            Color::Rgb2 { red, .. } => {
                assert!((100..=125).contains(&red), "brightened value {red}");
            }
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn output_is_clamped() {
        let e = Enhancer {
            saturation: 3.0,
            gamma: 0.5,
            dark_lift: 200,
        };
        match e.apply_one(Color::Rgb2 {
            red: 255,
            green: 255,
            blue: 255,
        }) {
            Color::Rgb2 { red, green, blue } => {
                assert!((0..=255).contains(&red));
                assert!((0..=255).contains(&green));
                assert!((0..=255).contains(&blue));
            }
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn apply_preserves_length_and_shape() {
        let e = Enhancer::default();
        let grid = vec![
            Color::Rgb2 {
                red: 200,
                green: 100,
                blue: 50,
            },
            Color::Rgb2 {
                red: 10,
                green: 20,
                blue: 30,
            },
            Color::Undefined,
        ];
        let out = e.apply(&grid);
        assert_eq!(out.len(), 3);
        assert_eq!(out[2], Color::Undefined);
        assert!(matches!(out[0], Color::Rgb2 { .. }));
        assert!(matches!(out[1], Color::Rgb2 { .. }));
    }

    #[test]
    fn hsv_roundtrip_preserves_all_hues() {
        // Regression: the HSV sector table once had sectors 4 and 5 swapped,
        // which rotated R<->B for every hue in [240°,360°) — pure blue
        // (0,0,255) came out magenta (255,0,255) ("azul veio roxo").  Every
        // hue must survive the rgb->hsv->rgb round-trip unchanged.
        for (r, g, b) in [
            (0, 0, 255),     // blue
            (100, 0, 200),   // violet
            (255, 0, 255),   // magenta
            (255, 100, 200), // pink
            (20, 20, 120),   // deep blue
            (0, 255, 255),   // cyan
            (255, 0, 0),     // red
            (0, 255, 0),     // green
            (255, 128, 0),   // orange
            (100, 149, 237), // sky blue
        ] {
            let (h, s, v) = rgb_to_hsv(r as f64, g as f64, b as f64);
            let (nr, ng, nb) = hsv_to_rgb(h, s, v);
            assert!((nr - r as f64).abs() <= 1.0, "r {r} -> {nr}");
            assert!((ng - g as f64).abs() <= 1.0, "g {g} -> {ng}");
            assert!((nb - b as f64).abs() <= 1.0, "b {b} -> {nb}");
        }
    }

    #[test]
    fn blue_stays_blue_through_enhancement() {
        // Integration: with the DEFAULT enhancer settings a pure/dark blue must
        // stay blue-dominant, never flip to magenta/purple.
        let e = Enhancer::default();
        for (r, g, b) in [(0, 0, 255), (0, 0, 100), (30, 60, 200)] {
            match e.apply_one(Color::Rgb2 {
                red: r,
                green: g,
                blue: b,
            }) {
                Color::Rgb2 { red, green, blue } => {
                    assert!(
                        blue > red && blue > green,
                        "blue ({r},{g},{b}) became ({red},{green},{blue})"
                    );
                }
                _ => panic!("expected Rgb2"),
            }
        }
    }
}
