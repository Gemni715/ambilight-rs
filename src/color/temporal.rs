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
//! # Exact convergence (v0.2.9)
//!
//! The smoothing state is kept in **FLOAT** (unrounded) and the blend runs in
//! `f32`; only the value sent to the device is rounded.  When the blended
//! output already rounds to the input on every channel (|out - in| <= 0.5),
//! the float state **snaps** to the input exactly.  This removes the
//! ±1 rounding deadband of the integer-state version: with integer state a
//! 1-unit difference (`prev=100`, `input=101`, `alpha≈0.36` → `100.36` →
//! rounds back to `100`) stuck the lamp on the OLD colour forever — the
//! "some colours do not sync" symptom.  With float state + snap the same
//! change converges to the EXACT input in ~2 frames, and any steady input is
//! reproduced exactly (no asymptotic residual, no deadband).
//!
//! State is keyed by device uuid and persists across frames inside the sync
//! engine.  The faithful ring remains available via `temporal.mode = "ring"`.

use std::collections::HashMap;

use super::Color;

pub struct AdaptiveSmoother {
    /// Previous OUTPUT per device uuid, in FLOAT (unrounded) — the exact
    /// smoothing state.  `None` = `Undefined` (passes through).
    state: HashMap<String, Vec<Option<[f32; 3]>>>,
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
        let mut new_state: Vec<Option<[f32; 3]>> = Vec::with_capacity(input.len());

        for (i, &c) in input.iter().enumerate() {
            let cur = match c {
                Color::Rgb2 { red, green, blue } => Some([red as f32, green as f32, blue as f32]),
                Color::Rgb { r, g, b } => Some([r as f32, g as f32, b as f32]),
                Color::RgbBoth { r, g, b, .. } => Some([r as f32, g as f32, b as f32]),
                Color::Black => Some([0.0, 0.0, 0.0]),
                Color::Undefined => None,
            };

            let Some(cur) = cur else {
                out.push(c); // Undefined passes through
                new_state.push(None);
                continue;
            };

            // Black (0,0,0) turns the light off immediately: skip blending
            // with the previous output (a black pixel must be off, not dim).
            if cur[0] == 0.0 && cur[1] == 0.0 && cur[2] == 0.0 {
                out.push(Color::Rgb2 {
                    red: 0,
                    green: 0,
                    blue: 0,
                });
                new_state.push(Some([0.0, 0.0, 0.0]));
                continue;
            }

            let prev_f = prev.and_then(|p| p.get(i).copied()).flatten();

            let Some(pf) = prev_f else {
                // First frame for this pixel: pass through exactly.
                out.push(Color::Rgb2 {
                    red: cur[0] as i32,
                    green: cur[1] as i32,
                    blue: cur[2] as i32,
                });
                new_state.push(Some(cur));
                continue;
            };

            let delta = (cur[0] - pf[0])
                .abs()
                .max((cur[1] - pf[1]).abs())
                .max((cur[2] - pf[2]).abs());
            let t = (delta / self.threshold as f32).clamp(0.0, 1.0);
            let alpha = (self.base + (self.fast - self.base) * t as f64) as f32;

            let mix = |a: f32, b: f32| -> f32 { a + (b - a) * alpha };
            let of = [mix(pf[0], cur[0]), mix(pf[1], cur[1]), mix(pf[2], cur[2])];

            // Exact convergence: when the blended output already rounds to
            // the input on every channel, snap the float state to the input
            // so the lamp reaches the EXACT screen colour (no ±1 deadband,
            // no asymptotic residual — v0.2.9 "some colours do not sync").
            let snapped = of
                .iter()
                .zip(cur.iter())
                .all(|(&o, &c)| (o - c).abs() <= 0.5);
            new_state.push(Some(if snapped { cur } else { of }));

            out.push(Color::Rgb2 {
                red: of[0].round().clamp(0.0, 255.0) as i32,
                green: of[1].round().clamp(0.0, 255.0) as i32,
                blue: of[2].round().clamp(0.0, 255.0) as i32,
            });
        }

        self.state.insert(uuid.to_string(), new_state);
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
    fn converges_to_steady_input_exactly() {
        // v0.2.9: float state + snap — a steady input is reproduced EXACTLY
        // (the old integer-state version converged only asymptotically).
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        let target = rgb(200, 100, 50);
        s.smooth("u1", &[target]); // first frame: pass through
        for _ in 0..5 {
            let out = s.smooth("u1", &[target]);
            match out[0] {
                Color::Rgb2 { red, green, blue } => {
                    assert_eq!((red, green, blue), (200, 100, 50), "steady input not exact");
                }
                _ => panic!("expected Rgb2"),
            }
        }
    }

    #[test]
    fn single_unit_change_converges_exactly() {
        // Regression ("some colours do not sync"): the integer-state smoother
        // had a ±1 rounding deadband — prev=100, input=101 blended to 100.36,
        // which rounds BACK to 100 and stuck the lamp on the old colour
        // forever.  With float state + snap the output must reach the exact
        // input within a few frames.
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(100, 100, 100)]); // first frame: pass through
        let mut last = rgb(100, 100, 100);
        for frame in 0..5 {
            last = s.smooth("u1", &[rgb(101, 100, 100)])[0];
            match last {
                Color::Rgb2 { red, .. } => {
                    if frame >= 2 {
                        assert_eq!(red, 101, "±1 deadband stuck at {red}");
                    }
                }
                _ => panic!("expected Rgb2"),
            }
        }
        match last {
            Color::Rgb2 { red, green, blue } => assert_eq!((red, green, blue), (101, 100, 100)),
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn two_unit_change_converges_exactly() {
        // prev=100, input=102: the old version stuck at 101 forever (each
        // further ±1 step rounded back).  New version must reach 102 exactly.
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(100, 100, 100)]);
        let mut last = rgb(100, 100, 100);
        for _ in 0..6 {
            last = s.smooth("u1", &[rgb(102, 100, 100)])[0];
        }
        match last {
            Color::Rgb2 { red, green, blue } => assert_eq!((red, green, blue), (102, 100, 100)),
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn near_black_dark_color_converges() {
        // Black state (0,0,0) then a near-black (1,0,0): the deadband used to
        // keep the lamp OFF while the screen showed (1,0,0).  Must converge.
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(0, 0, 0)]); // black: off immediately
        let mut last = rgb(0, 0, 0);
        for _ in 0..4 {
            last = s.smooth("u1", &[rgb(1, 0, 0)])[0];
        }
        match last {
            Color::Rgb2 { red, green, blue } => assert_eq!((red, green, blue), (1, 0, 0)),
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn gradual_changes_stay_smooth() {
        // The fix must NOT make small changes jump instantly: a slow ramp
        // still blends (output trails the input by < the deadband, and the
        // trail converges when the ramp pauses).
        let mut s = AdaptiveSmoother::new(0.35, 0.9, 64);
        s.smooth("u1", &[rgb(100, 100, 100)]);
        let mut prev_out = 100;
        for step in 1..=10 {
            let target = 100 + step;
            let out = s.smooth("u1", &[rgb(target, 100, 100)])[0];
            let r = match out {
                Color::Rgb2 { red, .. } => red,
                _ => panic!("expected Rgb2"),
            };
            // Never overshoot the input; always move towards it.
            assert!(r >= prev_out && r <= target, "step {step}: out {r}");
            prev_out = r;
        }
        // Ramp pauses at 110: must converge to EXACTLY 110 (smoothly —
        // never overshooting, never decreasing).
        let mut last = prev_out;
        for _ in 0..5 {
            let out = s.smooth("u1", &[rgb(110, 100, 100)])[0];
            let r = match out {
                Color::Rgb2 { red, .. } => red,
                _ => panic!("expected Rgb2"),
            };
            assert!(r >= last && r <= 110, "pause: out {r} after {last}");
            last = r;
        }
        assert_eq!(last, 110, "ramp pause not exact");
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
