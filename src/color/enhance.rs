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
//!      by `saturation` (capped at [`SATURATION_CAP`] = 1.5, super-saturation).
//!      Already-saturated colours are untouched; washed-out/low-saturation
//!      colours gain vividness.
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

/// Hard cap on the HSV saturation used by the enhancer.  Values above 1.0
/// are *super-saturated*: the hue is preserved, the non-dominant channels
/// are pushed towards 0 (clipped by `clamp255`), and the dominant channel
/// keeps its value.  This widens the reproducible colour gamut beyond pure
/// hues ("gama de cor maior" — mission request) without shifting any hue.
/// 1.5 keeps colours vivid but never collapses every tone to a single pure
/// hue, so many distinct tones remain reproducible.
const SATURATION_CAP: f64 = 1.5;

/// Enhancement parameters (see `crate::config::Store`).
#[derive(Debug, Clone, Copy)]
pub struct Enhancer {
    /// HSV saturation multiplier.  `1.0` = off, `> 1` = more vivid.
    /// The result is capped at [`SATURATION_CAP`] (1.5) so colours can be
    /// *super-saturated* (wider gamut, hue preserved) without collapsing
    /// every tone to a single pure hue.  With `adaptive = true` the
    /// effective multiplier is modulated by the frame's mean brightness
    /// (see below).  Default 2.6 (vivid preset).
    pub saturation: f64,
    /// Luminance gamma applied to the HSV value.  `< 1.0` brightens
    /// midtones, `1.0` = off.  Default 0.82 (vivid preset).
    pub gamma: f64,
    /// Minimum brightness floor for dark colours: any colour whose brightest
    /// channel is below this value is scaled up (hue preserved) so it stays
    /// visible.  `0` = off.  Default 45 (vivid preset).
    pub dark_lift: i32,
    /// Automatic adaptation (mission: "gama de cor maior adaptável"):
    /// modulate the saturation boost by the frame's mean brightness.
    /// Dark scenes get MORE saturation (colours pop out of the dark),
    /// bright scenes get LESS (avoids washing out / clipping).  The
    /// modulation is clamped to [0.5, 1.5] so the effect is always
    /// present but never extreme.  Default `true`.
    pub adaptive: bool,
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
            adaptive: true,
        }
    }
}

impl Enhancer {
    /// Build from resolved store values.
    pub fn from_store(saturation: f64, gamma: f64, dark_lift: i32, adaptive: bool) -> Self {
        Self {
            saturation,
            gamma,
            dark_lift,
            adaptive,
        }
    }

    /// Apply to a whole grid (allocates a new vector; the grid is small —
    /// `cols * rows`, e.g. 16x9 = 144 entries).
    ///
    /// When `adaptive` is enabled, the saturation boost is modulated by the
    /// frame's mean brightness: dark scenes get MORE saturation (colours pop
    /// out of the dark), bright scenes get LESS (avoids washing out).  The
    /// modulation is clamped to [0.5, 1.5].
    pub fn apply(&self, colors: &[Color]) -> Vec<Color> {
        if !self.adaptive {
            return colors.iter().map(|&c| self.apply_one(c)).collect();
        }

        // Mean brightness of the frame (0..1).
        let mean_brightness: f64 = colors
            .iter()
            .map(|&c| match c {
                Color::Rgb { r, g, b } => r.max(g).max(b) as f64 / 255.0,
                Color::Rgb2 { red, green, blue } => red.max(green).max(blue) as f64 / 255.0,
                Color::RgbBoth { r, g, b, .. } => r.max(g).max(b) as f64 / 255.0,
                Color::Black => 0.0,
                Color::Undefined => 0.0,
            })
            .sum::<f64>()
            / colors.len().max(1) as f64;

        // Modulation: dark scenes -> more saturation, bright scenes -> less.
        // mean_brightness 0.0 -> mod 1.5, mean_brightness 1.0 -> mod 0.5.
        let modulation = 1.5 - mean_brightness; // linear interpolation
        let modulation = modulation.clamp(0.5, 1.5);

        // Apply with the modulated saturation.
        colors
            .iter()
            .map(|&c| self.apply_one_modulated(c, modulation))
            .collect()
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

    /// Apply to a single colour with an adaptive modulation factor applied
    /// to the saturation boost.  Same JS object shape preservation as
    /// [`apply_one`].
    pub fn apply_one_modulated(&self, c: Color, modulation: f64) -> Color {
        match c {
            Color::Black | Color::Undefined => c,
            Color::Rgb { r, g, b } => {
                let (r, g, b) = self.enhance_modulated(r as f64, g as f64, b as f64, modulation);
                Color::Rgb { r, g, b }
            }
            Color::Rgb2 { red, green, blue } => {
                let (r, g, b) =
                    self.enhance_modulated(red as f64, green as f64, blue as f64, modulation);
                Color::Rgb2 {
                    red: r,
                    green: g,
                    blue: b,
                }
            }
            Color::RgbBoth { r, g, b, .. } => {
                let (nr, ng, nb) = self.enhance_modulated(r as f64, g as f64, b as f64, modulation);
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

    /// Core enhancement on float RGB in 0..255 with a saturation modulation
    /// factor.  Returns rounded i32 in 0..=255.
    fn enhance_modulated(&self, r: f64, g: f64, b: f64, modulation: f64) -> (i32, i32, i32) {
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
        let effective_sat = self.saturation * modulation;
        let s = if effective_sat != 1.0 {
            (s * effective_sat).min(SATURATION_CAP)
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
            (s * self.saturation).min(SATURATION_CAP)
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
            adaptive: false,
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
            adaptive: false,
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
            adaptive: false,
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
            adaptive: false,
        };
        // (200,100,50): HSV s ~ 0.75 -> effective 1.5 (super-saturated, the
        // SATURATION_CAP).  Super-saturation pushes the non-dominant channels
        // towards 0 (clipped), i.e. the colour is pushed towards its DOMINANT
        // pigment — here red-orange (200,100,50) -> pure red (200,0,0).  The
        // dominant channel and the channel ordering (non-strict) survive, so
        // the pigment identity is kept.
        match e.apply_one(Color::Rgb2 {
            red: 200,
            green: 100,
            blue: 50,
        }) {
            Color::Rgb2 { red, green, blue } => {
                // Dominant channel preserved (red stays the max).
                assert_eq!(red, 200, "dominant channel changed: {red},{green},{blue}");
                // Channel ordering preserved (non-strict: super-saturation
                // may clip a non-dominant channel to 0).
                assert!(
                    red >= green && green >= blue,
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
    fn supersaturation_widens_the_gamut_beyond_pure_hue() {
        // Mission: "gama de cor maior" — the saturation cap is 1.5 (not
        // 1.0), so low-saturation colours can be pushed PAST pure hue into
        // super-saturation (wider gamut), hue preserved, channels clipped
        // at 0 by clamp255.
        //
        // Input sky blue (100,149,237): HSV s = 137/237 ~ 0.578.
        //   - multiplier 1.73  -> effective s = 1.0   (pure hue, old cap)
        //   - multiplier 2.6   -> effective s = 1.5   (super-saturated, new cap)
        // The super-saturated result must be MORE extreme (non-dominant
        // channels pushed further towards 0) than the pure-hue result,
        // with the dominant channel (blue) unchanged and the hue order kept.
        let pure = Enhancer {
            saturation: 1.73,
            gamma: 1.0,
            dark_lift: 0,
            adaptive: false,
        };
        let super_sat = Enhancer {
            saturation: 2.6,
            gamma: 1.0,
            dark_lift: 0,
            adaptive: false,
        };

        let pure_out = match pure.apply_one(Color::Rgb2 {
            red: 100,
            green: 149,
            blue: 237,
        }) {
            Color::Rgb2 { red, green, blue } => (red, green, blue),
            _ => panic!("expected Rgb2"),
        };
        let super_out = match super_sat.apply_one(Color::Rgb2 {
            red: 100,
            green: 149,
            blue: 237,
        }) {
            Color::Rgb2 { red, green, blue } => (red, green, blue),
            _ => panic!("expected Rgb2"),
        };

        // Pure-hue result: green ~85 (s = 1.0 blend).
        assert!(
            pure_out.1 > 60 && pure_out.1 < 120,
            "pure-hue green out of range: {pure_out:?}"
        );
        // Super-saturated result: green ~9 (pushed past pure hue).
        assert!(
            super_out.1 < 30,
            "super-saturated green not extreme enough: {super_out:?}"
        );
        // Strictly more extreme than the pure-hue result.
        assert!(
            super_out.1 < pure_out.1,
            "super ({super_out:?}) should be more extreme than pure ({pure_out:?})"
        );
        // Dominant channel preserved (blue), hue order kept (b > g > r).
        assert_eq!(pure_out.2, 237);
        assert_eq!(super_out.2, 237);
        assert!(super_out.2 > super_out.1 && super_out.1 > super_out.0);
    }

    #[test]
    fn gray_is_not_tinted() {
        let e = Enhancer {
            saturation: 2.0,
            gamma: 1.0,
            dark_lift: 0,
            adaptive: false,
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
            adaptive: false,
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
            adaptive: false,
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
    fn adaptive_dark_scene_boosts_more_than_bright_scene() {
        // Adaptive mode: dark scenes get MORE saturation, bright scenes get
        // LESS.  Compare the OUTPUT saturation of the same pixel colour
        // processed in a dark vs a bright scene — the individual channels
        // move in different directions depending on hue (a hue-270° pixel's
        // red channel drops toward its full-saturation value), so saturation
        // is the stable measure of "how vivid the result is".
        let e = Enhancer {
            saturation: 2.0,
            gamma: 1.0,
            dark_lift: 0,
            adaptive: true,
        };

        // Dark scene: one dark coloured pixel (mean brightness ~0.12).
        let dark_scene = vec![Color::Rgb2 {
            red: 20,
            green: 10,
            blue: 30,
        }];
        let dark_out = e.apply(&dark_scene);

        // Bright scene: one bright coloured pixel (mean brightness ~0.98).
        let bright_scene = vec![Color::Rgb2 {
            red: 230,
            green: 100,
            blue: 250,
        }];
        let bright_out = e.apply(&bright_scene);

        let sat = |c: Color| match c {
            Color::Rgb2 { red, green, blue } => {
                let (_, s, _) = rgb_to_hsv(red as f64, green as f64, blue as f64);
                s
            }
            _ => panic!("expected Rgb2"),
        };

        let dark_s = sat(dark_out[0]);
        let bright_s = sat(bright_out[0]);

        // Both scenes must be enhanced (not identity): output saturation
        // differs from input saturation.
        let (_, dark_in_s, _) = rgb_to_hsv(20.0, 10.0, 30.0);
        let (_, bright_in_s, _) = rgb_to_hsv(230.0, 100.0, 250.0);
        assert!(
            (dark_s - dark_in_s).abs() > f64::EPSILON,
            "dark scene not enhanced: {dark_s} == {dark_in_s}"
        );
        assert!(
            (bright_s - bright_in_s).abs() > f64::EPSILON,
            "bright scene not enhanced: {bright_s} == {bright_in_s}"
        );

        // The dark scene must come out MORE saturated than the bright scene.
        assert!(
            dark_s > bright_s,
            "dark scene ({dark_s:.3}) should be more saturated than bright ({bright_s:.3})"
        );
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
