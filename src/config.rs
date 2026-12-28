//! Configuration / "store" — replaces the Electron `electron-store` (module
//! 81687) and the in-`De()` constant object.
//!
//! The original reads runtime values from a persistent key-value store
//! (`ie.get("syncSpeed") ? ie.get("syncSpeed") : 0`, etc.) and from a plain
//! constant object (`v.samplingRate === 10`, `v.syncInterval === 10`).  This
//! port loads an optional TOML file and applies the SAME defaults with the
//! SAME JS coercion semantics:
//!
//!  * `syncColor`, `syncSpeed`, `fpsOptimization` — truthy pattern:
//!    `store.get(k) ? store.get(k) : <default>`  (0 / undefined -> default)
//!  * `isLightCompression` — `undefined === v ? 1 : v`  (None -> 1, Some(0) -> 0)
//!  * `syncSaturation`     — `undefined === v ? 0 : v`  (None -> 0)
//!
//! Because the truthy-pattern defaults are all `0`, `unwrap_or(0)` is exactly
//! equivalent to the JS ternary for those keys.

use serde::Deserialize;

use crate::color::Calibration;

/// Raw TOML configuration.  Every field is optional so the file can stay
/// minimal; unset fields fall back to the original defaults.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AppConfig {
    /// store key `syncColor` (default 0)
    pub sync_color: Option<i32>,
    /// store key `syncSaturation` (default 0)
    pub sync_saturation: Option<i32>,
    /// store key `syncSpeed` (default 0) — added to `syncInterval` (10) to get
    /// `finalSyncSpeed` (the capture throttle in ms).
    pub sync_speed: Option<i32>,
    /// store key `isLightCompression` (default 1)
    pub is_light_compression: Option<i32>,
    /// store key `fpsOptimization` (default 0)
    pub fps_optimization: Option<i32>,
    /// Port-only knob: drop captured frames while the mouse is moving.  The
    /// original gates the mouse worker on `process.platform === "win32"`, so on
    /// Linux it is effectively `false`; this flag reproduces that behaviour
    /// (default `false`) and can be enabled manually.
    pub skip_mouse_frames: Option<bool>,
    /// NEW (mission "APRIMORAMENTO ABSOLUTO", priority 1): perceptual colour
    /// enhancement stage.  See [`EnhanceConfig`].
    #[serde(default)]
    pub enhance: EnhanceConfig,
    /// NEW (mission priority 3): adaptive temporal smoothing.  See
    /// [`TemporalConfig`].
    #[serde(default)]
    pub temporal: TemporalConfig,
    /// NEW (mission priorities 1/4): sampling path selection.  See
    /// [`SamplingConfig`].
    #[serde(default)]
    pub sampling: SamplingConfig,
    /// Per-device overrides, matched by `uuid`.
    #[serde(default)]
    pub devices: Vec<DeviceOverride>,
}

/// `[enhance]` section — perceptual colour enhancement (mission priority 1).
///
/// Applied to the calibrated per-lamp grid colours BEFORE the temporal stage.
/// Hue-preserving; the electrical limit (per-segment channel sum <= 255) is
/// enforced downstream by `lowLightForSync`.  Setting `enabled = false` (or
/// `saturation = 1.0, gamma = 1.0, dark_lift = 0, adaptive = false`) reproduces
/// the un-enhanced colours.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EnhanceConfig {
    /// `true` (default) = apply enhancement.
    pub enabled: Option<bool>,
    /// HSV saturation multiplier (default 2.6, clamped 0..3).  `1.0` = off.
    /// The result is capped at 1.5 (super-saturation) so colours can be
    /// pushed past pure hue — a wider reproducible gamut ("gama de cor
    /// maior") — while pure hues stay exact and the dominant pigment is
    /// preserved.
    pub saturation: Option<f64>,
    /// Luminance gamma on the HSV value (default 0.82, clamped 0.2..2).
    /// `< 1` brightens midtones; `1.0` = off.
    pub gamma: Option<f64>,
    /// Dark-tone lift floor (default 45, clamped 0..128).  Colours whose
    /// brightest channel is below this are scaled up (hue preserved) so dark
    /// scenes stay visible.  `0` = off.
    pub dark_lift: Option<i32>,
    /// Automatic adaptation (default `true`): modulate the saturation boost
    /// by the frame's mean brightness.  Dark scenes get MORE saturation
    /// (colours pop out of the dark), bright scenes get LESS (avoids
    /// washing out).  Modulation clamped to [0.5, 1.5].
    pub adaptive: Option<bool>,
}

/// `[temporal]` section — adaptive temporal smoothing (mission priority 3).
///
/// Replaces the original linear 10-frame ring average with exponential
/// smoothing that is fast on large scene changes and smooth on small ones.
/// The smoothing stage keeps the original `syncMode == 1` gate.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TemporalConfig {
    /// `"adaptive"` (default) | `"ring"` (faithful legacy ring average) |
    /// `"off"` (no temporal smoothing; the enhanced frame is sent directly).
    pub mode: Option<String>,
    /// Blend factor for small changes (default 0.35, clamped 0..1).
    pub base: Option<f64>,
    /// Blend factor for significant scene changes (default 0.9, clamped 0..1).
    pub fast: Option<f64>,
    /// Max-channel delta (0..255) that maps to the `fast` end (default 64,
    /// clamped 1..255).
    pub threshold: Option<i32>,
}

/// `[sampling]` section — sampling path selection (mission priorities 1/4).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SamplingConfig {
    /// `"border"` (default) = narrow-border sampling (reads the raw RGB
    /// triples directly, no full-frame colour conversion; border cells sample
    /// a narrow strip hugging the corresponding screen edge).  `"original"` =
    /// the faithful four-way sampling of module 54790.
    pub mode: Option<String>,
    /// Border strip width in DOWNSAMPLED pixels (default 2, clamped 1..10).
    /// `strip = 2` with `samplingRate = 10` samples a 20-pixel band at full
    /// resolution hugging each edge.
    pub strip: Option<i32>,
}

/// Temporal smoothing implementation selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TemporalMode {
    /// Adaptive exponential smoothing (default — mission priority 3).
    #[default]
    Adaptive,
    /// Faithful legacy linear ring average (module 90337 `A`).
    Ring,
    /// No temporal smoothing.
    Off,
}

/// A per-device override block (matched by `uuid`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DeviceOverride {
    pub uuid: Option<String>,
    /// PORT ADDITION: the electron-store `devices` entry `id`.  Used by the
    /// 96439 store fallback (old firmware + unknown catalog id) and can pin
    /// the id for any device.
    pub id: Option<String>,
    /// store field `displayId`
    pub display_id: Option<String>,
    /// store field `syncArea`
    pub sync_area: Option<i32>,
    /// store field `syncMode`
    pub sync_mode: Option<i32>,
    /// store field `isSyncScreen`
    pub is_sync_screen: Option<bool>,
    /// store field `colorCalibration`
    pub color_calibration: Option<Calibration>,
    /// store field `location` (1..8 — which side the light bar is on).
    /// PORT ADDITION: the LIGHT hid/serial hardware does not report geometry,
    /// so headless users must configure this via TOML.
    pub location: Option<i32>,
    /// store field `installationMethod`
    pub installation_method: Option<i32>,
    /// store field `edgeNumber`
    pub edge_number: Option<i32>,
    /// store field `wireMap` ("RGB"/"RBG"/"GRB"/"GBR"/"BRG"/"BGR")
    pub wire_map: Option<String>,
}

/// Runtime store values with the original defaults applied, plus the resolved
/// values of the NEW mission pipeline stages (enhance / temporal / sampling).
#[derive(Debug, Clone, Copy)]
pub struct Store {
    pub sync_color: i32,
    pub sync_saturation: i32,
    pub sync_speed: i32,
    pub is_light_compression: i32,
    pub fps_optimization: i32,
    pub skip_mouse_frames: bool,
    // --- NEW pipeline stages (mission "APRIMORAMENTO ABSOLUTO") -----------
    pub enhance_enabled: bool,
    pub enhance_saturation: f64,
    pub enhance_gamma: f64,
    pub enhance_dark_lift: i32,
    pub enhance_adaptive: bool,
    pub temporal_mode: TemporalMode,
    pub temporal_base: f64,
    pub temporal_fast: f64,
    pub temporal_threshold: i32,
    /// `true` = narrow-border sampling (default); `false` = faithful original.
    pub sampling_border: bool,
    pub border_strip: i32,
}

impl Default for Store {
    fn default() -> Self {
        // Single source of truth: the defaults live in `from_config`.
        Store::from_config(&AppConfig::default())
    }
}

impl Store {
    /// Apply the original JS coercion semantics to a raw config, and resolve
    /// the NEW pipeline stages with safe defaults + clamping.
    pub fn from_config(c: &AppConfig) -> Self {
        let truthy_zero = |v: Option<i32>| match v {
            Some(x) if x != 0 => x,
            _ => 0,
        };
        Store {
            sync_color: truthy_zero(c.sync_color),
            // `undefined === v ? 0 : v`
            sync_saturation: c.sync_saturation.unwrap_or(0),
            sync_speed: truthy_zero(c.sync_speed),
            // `undefined === v ? 1 : v`
            is_light_compression: c.is_light_compression.unwrap_or(1),
            fps_optimization: truthy_zero(c.fps_optimization),
            skip_mouse_frames: c.skip_mouse_frames.unwrap_or(false),
            // NEW stages: safe defaults + clamping (never out of range).
            enhance_enabled: c.enhance.enabled.unwrap_or(true),
            enhance_saturation: c.enhance.saturation.unwrap_or(2.6).clamp(0.0, 3.0),
            enhance_gamma: c.enhance.gamma.unwrap_or(0.82).clamp(0.2, 2.0),
            enhance_dark_lift: c.enhance.dark_lift.unwrap_or(45).clamp(0, 128),
            enhance_adaptive: c.enhance.adaptive.unwrap_or(true),
            temporal_mode: match c.temporal.mode.as_deref() {
                Some("ring") => TemporalMode::Ring,
                Some("off") => TemporalMode::Off,
                _ => TemporalMode::Adaptive,
            },
            temporal_base: c.temporal.base.unwrap_or(0.35).clamp(0.0, 1.0),
            temporal_fast: c.temporal.fast.unwrap_or(0.9).clamp(0.0, 1.0),
            temporal_threshold: c.temporal.threshold.unwrap_or(64).clamp(1, 255),
            sampling_border: !matches!(c.sampling.mode.as_deref(), Some("original")),
            border_strip: c.sampling.strip.unwrap_or(2).clamp(1, 10),
        }
    }
}

/// Load the TOML config from `path`.  A missing file yields the default config
/// (all `None` -> defaults).  A malformed file is an error.
pub fn load(path: &std::path::Path) -> anyhow::Result<AppConfig> {
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let text = std::fs::read_to_string(path)?;
    let cfg: AppConfig = toml::from_str(&text)?;
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_original_store() {
        let s = Store::from_config(&AppConfig::default());
        assert_eq!(s.sync_color, 0);
        assert_eq!(s.sync_saturation, 0);
        assert_eq!(s.sync_speed, 0);
        assert_eq!(s.is_light_compression, 1);
        assert_eq!(s.fps_optimization, 0);
        assert!(!s.skip_mouse_frames);
    }

    #[test]
    fn truthy_pattern_for_sync_speed() {
        let c = AppConfig {
            sync_speed: Some(0),
            ..Default::default()
        };
        assert_eq!(Store::from_config(&c).sync_speed, 0); // 0 -> default 0
        let c2 = AppConfig {
            sync_speed: Some(25),
            ..Default::default()
        };
        assert_eq!(Store::from_config(&c2).sync_speed, 25);
    }

    #[test]
    fn compression_zero_is_preserved() {
        // `undefined === v ? 1 : v` — an explicit 0 must stay 0.
        let c = AppConfig {
            is_light_compression: Some(0),
            ..Default::default()
        };
        assert_eq!(Store::from_config(&c).is_light_compression, 0);
    }

    #[test]
    fn new_stage_defaults_are_active_and_safe() {
        let s = Store::from_config(&AppConfig::default());
        // Enhancement ON with the vivid mission defaults.
        assert!(s.enhance_enabled);
        assert!((s.enhance_saturation - 2.6).abs() < f64::EPSILON);
        assert!((s.enhance_gamma - 0.82).abs() < f64::EPSILON);
        assert_eq!(s.enhance_dark_lift, 45);
        // Temporal smoothing: adaptive by default.
        assert_eq!(s.temporal_mode, TemporalMode::Adaptive);
        assert!((s.temporal_base - 0.35).abs() < f64::EPSILON);
        assert!((s.temporal_fast - 0.9).abs() < f64::EPSILON);
        assert_eq!(s.temporal_threshold, 64);
        // Sampling: border path by default.
        assert!(s.sampling_border);
        assert_eq!(s.border_strip, 2);
    }

    #[test]
    fn new_stage_values_are_clamped() {
        let c = AppConfig {
            enhance: EnhanceConfig {
                saturation: Some(99.0),
                gamma: Some(0.01),
                dark_lift: Some(-5),
                enabled: Some(false),
                adaptive: Some(false),
            },
            temporal: TemporalConfig {
                mode: Some("bogus".to_string()), // unknown -> adaptive
                base: Some(2.0),
                fast: Some(-1.0),
                threshold: Some(0),
            },
            sampling: SamplingConfig {
                mode: Some("original".to_string()),
                strip: Some(99),
            },
            ..Default::default()
        };
        let s = Store::from_config(&c);
        assert!(!s.enhance_enabled);
        assert!((s.enhance_saturation - 3.0).abs() < f64::EPSILON);
        assert!((s.enhance_gamma - 0.2).abs() < f64::EPSILON);
        assert_eq!(s.enhance_dark_lift, 0);
        assert_eq!(s.temporal_mode, TemporalMode::Adaptive);
        assert!((s.temporal_base - 1.0).abs() < f64::EPSILON);
        assert!((s.temporal_fast - 0.0).abs() < f64::EPSILON);
        assert_eq!(s.temporal_threshold, 1);
        assert!(!s.sampling_border);
        assert_eq!(s.border_strip, 10);
    }

    #[test]
    fn temporal_mode_strings() {
        let mk = |mode: &str| AppConfig {
            temporal: TemporalConfig {
                mode: Some(mode.to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            Store::from_config(&mk("ring")).temporal_mode,
            TemporalMode::Ring
        );
        assert_eq!(
            Store::from_config(&mk("off")).temporal_mode,
            TemporalMode::Off
        );
        assert_eq!(
            Store::from_config(&mk("adaptive")).temporal_mode,
            TemporalMode::Adaptive
        );
    }
}
