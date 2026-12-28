//! Adaptive temporal smoothing — NEW pipeline stage (mission
//! "APRIMORAMENTO ABSOLUTO", priority 3: fast + smooth transitions).
//!
//! The original (module 90337 `A`) keeps a linear ring of the last 10 frames
//! per device and emits their plain mean — smooth but laggy, and it treats a
//! sudden scene change exactly like a small flicker.  This module replaces it
//! with **adaptive exponential smoothing**:
//!
//! ```text
//! delta = max-channel difference between the new sample and the previous
//!         output;
//! t     = clamp(delta / threshold, 0, 1);
//! alpha = base + (fast - base) * t;
//! out   = prev + (input - prev) * alpha;
//! ```
//!
//! * Small changes (delta <= threshold) -> alpha near `base` -> smooth.
//! * Significant scene changes (delta >= threshold) -> alpha near `fast` ->
//!   near-immediate response without a hard visual cut.
//! * The first frame for a device passes through unchanged.
//!
//! State is keyed by device uuid and persists across frames inside the sync
//! engine.  The faithful ring remains available via `temporal.mode = "ring"`.

use std::collections::HashMap;

use super::Color;

pub struct AdaptiveSmoother {
    /// Previous OUTPUT per device uuid (the smoothing state).
    state: HashMap<String, Vec<Color>>,
    /// Blend factor for small changes (lower = smoother).  Default 0.35.
    base: f64,
    /// Blend factor for significant scene changes (higher = faster).
    /// Default 0.9.
    fast: f64,
    /// Max-channel delta (0..255) that maps to the `fast` end.  Default 64.
    threshold: i32,
}

impl AdaptiveSmoother {
    pub fn new(base: f64, fast: f64, threshold: i32) -> Self {
        Self {
            state: HashMap::new(),
            base: base.clamp(0.0, 1.0),
            fast: fast.clamp(0.0, 1.0),
            threshold: threshold.max(1),
        }
    }

    /// Forget the state for one device (e.g. after a disconnect).
    pub fn reset(&mut self, uuid: &str) {
        self.state.remove(uuid);
    }

    /// Smooth one frame's grid against the stored previous output.
    ///
    /// `input` colours are the calibrated/enhanced per-lamp colours
    /// (`Rgb2` or `Undefined`).  `Undefined` pixels pass through unchanged.
    /// The returned vector has the same length and shape as the input
    /// (`Rgb2` outputs; `Undefined` preserved).
    pub fn smooth(&mut self, uuid: &str, input: &[Color]) -> Vec<Color> {
        let prev = self.state.get(uuid);
        let mut out: Vec<Color> = Vec::with_capacity(input.len());

        for (i, &c) in input.iter().enumerate() {
            let cur = match c {
                Color::Rgb2 { red, green, blue } => Some((red, green, blue)),
                Color::Rgb { r, g, b } => Some((r, g, b)),
                Color::RgbBoth { r, g, b, .. } => Some((r, g, b)),
                Color::Black => Some((0, 0, 0)),
                Color::Undefined => None,
            };

            let Some((cr, cg, cb)) = cur else {
                out.push(c); // Undefined passes through
                continue;
            };

            // Black (0,0,0) turns the light off immediately: skip blending
            // with the previous output (a black pixel must be off, not dim).
            if cr == 0 && cg == 0 && cb == 0 {
                out.push(Color::Rgb2 {
                    red: 0,
                    green: 0,
                    blue: 0,
                });
                continue;
            }

            let p = prev.and_then(|p| p.get(i)).and_then(|&p| match p {
                Color::Rgb2 { red, green, blue } => Some((red, green, blue)),
                Color::Rgb { r, g, b } => Some((r, g, b)),
                Color::RgbBoth { r, g, b, .. } => Some((r, g, b)),
                Color::Black => Some((0, 0, 0)),
                Color::Undefined => None,
            });

            let (pr, pg, pb) = match p {
                Some(v) => v,
                // First frame for this device: pass through.
                None => {
                    out.push(Color::Rgb2 {
                        red: cr,
                        green: cg,
                        blue: cb,
                    });
                    continue;
                }
            };

            let delta = (cr - pr).abs().max((cg - pg).abs()).max((cb - pb).abs());
            let t = (delta as f64 / self.threshold as f64).clamp(0.0, 1.0);
            let alpha = self.base + (self.fast - self.base) * t;

            let mix = |a: i32, b: i32| -> i32 {
                let v = a as f64 + (b as f64 - a as f64) * alpha;
                v.round().clamp(0.0, 255.0) as i32
            };
            out.push(Color::Rgb2 {
                red: mix(pr, cr),
                green: mix(pg, cg),
                blue: mix(pb, cb),
            });
        }

        self.state.insert(uuid.to_string(), out.clone());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: i32, g: i32, b: i32) -> Color {
        Color::Rgb2 {
            red: r,
            green: g,
            blue: b,
        }
    }

    #[test]
    fn first_frame_passes_through() {
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        let frame = vec![rgb(10, 20, 30), rgb(200, 100, 50)];
        let out = s.smooth("u1", &frame);
        assert_eq!(out, frame);
    }

    #[test]
    fn small_change_is_smoothed() {
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(100, 100, 100)]);
        // delta = 4 -> t = 4/64 = 0.0625 -> alpha = 0.35 + 0.55*0.0625 = 0.3844
        // -> out = 100 + 4*0.3844 = 101.54 -> round = 102 (smooth: far from 104)
        let out = s.smooth("u1", &[rgb(104, 100, 100)]);
        match out[0] {
            Color::Rgb2 { red, .. } => assert_eq!(red, 102),
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn large_change_responds_fast() {
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(0, 0, 0)]);
        // delta = 255 >= 64 -> alpha = 0.9 -> out = 0 + 255*0.9 = 230 (round)
        let out = s.smooth("u1", &[rgb(255, 0, 0)]);
        match out[0] {
            Color::Rgb2 { red, .. } => assert_eq!(red, 230), // round(229.5) = 230 (half-up)
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn converges_to_steady_input() {
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        let target = rgb(200, 100, 50);
        s.smooth("u1", &[target]);
        for _ in 0..10 {
            // Same input every frame: delta shrinks, alpha -> base, but the
            // output keeps approaching the target.
            let out = s.smooth("u1", &[target]);
            let _ = out;
        }
        let out = s.smooth("u1", &[target]);
        match out[0] {
            Color::Rgb2 { red, green, blue } => {
                assert!((red - 200).abs() <= 2, "red {red}");
                assert!((green - 100).abs() <= 2, "green {green}");
                assert!((blue - 50).abs() <= 2, "blue {blue}");
            }
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn black_turns_off_immediately() {
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(255, 255, 255)]);
        // Current pixel is black: output must be black, not a blend of the
        // previous bright output (which would leave the light dimly lit).
        let out = s.smooth("u1", &[rgb(0, 0, 0)]);
        assert_eq!(out[0], rgb(0, 0, 0));
    }

    #[test]
    fn undefined_pixels_pass_through() {
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(10, 10, 10)]);
        let out = s.smooth("u1", &[Color::Undefined]);
        assert_eq!(out[0], Color::Undefined);
    }

    #[test]
    fn devices_are_independent() {
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("a", &[rgb(0, 0, 0)]);
        s.smooth("b", &[rgb(200, 200, 200)]);
        // "a" sees its first frame -> passthrough; "b" same.
        let out_a = s.smooth("a", &[rgb(255, 0, 0)]);
        match out_a[0] {
            Color::Rgb2 { red, .. } => assert_eq!(red, 230),
            _ => panic!(),
        }
    }
}
