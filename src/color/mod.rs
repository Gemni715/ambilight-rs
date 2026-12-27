//! Color model and helpers — faithful port of the DX Light color modules.
//!
//! Source modules (minified webpack, extracted from `app.asar`):
//!  - 32071: `convertToBlack`, `isCloseToBlack`, `rgbChangerBili`
//!  - 42127: `ajustColorOrder`, `batchColorCalibration`, `colorCalibration`
//!
//! The original JS code passes two different object shapes around:
//!   * `{r, g, b}`            ("RGB variant")
//!   * `{red, green, blue}`   ("RGB2 variant", used for screen samples)
//!
//! and functions such as `convertToBlack` / `isCloseToBlack` behave
//! differently depending on which properties exist on the object
//! (`undefined <= n` is `false` in JS, `hasOwnProperty("red")` gates
//! `isCloseToBlack`).  The `Color` enum models this exactly.

pub mod border;
pub mod enhance;
pub mod grid;
pub mod layout;
pub mod lowlight;
pub mod sampling;
pub mod sync;
pub mod temporal;

/// A color value mirroring the JS object shapes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    /// `{r:0,g:0,b:0,red:0,green:0,blue:0}` — result of `convertToBlack` black case.
    Black,
    /// `{r, g, b}`
    Rgb { r: i32, g: i32, b: i32 },
    /// `{red, green, blue}`
    Rgb2 { red: i32, green: i32, blue: i32 },
    /// Both property sets present (only reachable through the `ajustColorOrder`
    /// default/passthrough branch in JS).
    RgbBoth {
        r: i32,
        g: i32,
        b: i32,
        red: i32,
        green: i32,
        blue: i32,
    },
    /// JS `undefined` pixel (only produced by sampling with non-divisible sizes;
    /// the original crashes there, we degrade gracefully).
    Undefined,
}

impl Color {
    /// JS `e.r` — returns `None` when the property is absent (undefined).
    pub fn r(&self) -> Option<i32> {
        match self {
            Color::Rgb { r, .. } => Some(*r),
            Color::RgbBoth { r, .. } => Some(*r),
            _ => None,
        }
    }
    pub fn g(&self) -> Option<i32> {
        match self {
            Color::Rgb { g, .. } => Some(*g),
            Color::RgbBoth { g, .. } => Some(*g),
            _ => None,
        }
    }
    pub fn b(&self) -> Option<i32> {
        match self {
            Color::Rgb { b, .. } => Some(*b),
            Color::RgbBoth { b, .. } => Some(*b),
            _ => None,
        }
    }
    pub fn red(&self) -> Option<i32> {
        match self {
            Color::Rgb2 { red, .. } => Some(*red),
            Color::RgbBoth { red, .. } => Some(*red),
            _ => None,
        }
    }
    pub fn green(&self) -> Option<i32> {
        match self {
            Color::Rgb2 { green, .. } => Some(*green),
            Color::RgbBoth { green, .. } => Some(*green),
            _ => None,
        }
    }
    pub fn blue(&self) -> Option<i32> {
        match self {
            Color::Rgb2 { blue, .. } => Some(*blue),
            Color::RgbBoth { blue, .. } => Some(*blue),
            _ => None,
        }
    }

    /// Numeric value of a property with the JS `undefined -> 0` coercion used by
    /// `ajustColorOrder`'s final `r.r = r.r || 0` lines.
    fn num_or_zero(v: Option<i32>) -> i32 {
        v.unwrap_or(0)
    }
}

/// `convertToBlack(e, t)` — module 32071.
///
/// ```js
/// i=(e,t)=>{
///   if(e.r<=t&&e.g<=t&&e.b<=t||e.red<=t&&e.green<=t&&e.blue<=t)
///     return {r:0,g:0,b:0,red:0,green:0,blue:0};
///   const r=(e=>{
///     const t=Object.keys(e);let r=null;const n=[];
///     t.forEach(t=>{e[t]>=200?r=t:e[t]<=50&&n.push(t)}),
///     null!==r&&2===n.length&&(
///       e[r]=1.5*e[r]>255?255:1.5*e[r],
///       n.forEach(t=>{e[t]=0}))
///     return e
///   })(e);
///   return r
/// }
/// ```
/// MUTATES and returns the same object.
pub fn convert_to_black(c: Color, threshold: i32) -> Color {
    let first = match c {
        Color::Rgb { r, g, b } | Color::RgbBoth { r, g, b, .. } => {
            r <= threshold && g <= threshold && b <= threshold
        }
        // `{red,green,blue}` object: e.r/e.g/e.b are undefined -> false
        Color::Rgb2 { .. } | Color::Black | Color::Undefined => false,
    };
    let second = match c {
        Color::Rgb2 { red, green, blue } => {
            red <= threshold && green <= threshold && blue <= threshold
        }
        Color::Black => true, // has all six properties, all zero
        Color::RgbBoth {
            red, green, blue, ..
        } => red <= threshold && green <= threshold && blue <= threshold,
        _ => false,
    };
    if first || second {
        return Color::Black;
    }

    // Boost pass: iterate Object.keys in insertion order.
    // Keys >= 200 set `marked` (last one wins), keys <= 50 are collected.
    // If marked !== null and exactly two keys were collected:
    //   marked channel = 1.5*value clamped to 255, collected channels -> 0.
    let get = |c: &Color, idx: usize| -> Option<i32> {
        match (c, idx) {
            (Color::Rgb { r, g: _, b: _ }, 0) => Some(*r),
            (Color::Rgb { r: _, g, b: _ }, 1) => Some(*g),
            (Color::Rgb { r: _, g: _, b }, 2) => Some(*b),
            (
                Color::Rgb2 {
                    red,
                    green: _,
                    blue: _,
                },
                0,
            ) => Some(*red),
            (
                Color::Rgb2 {
                    red: _,
                    green,
                    blue: _,
                },
                1,
            ) => Some(*green),
            (
                Color::Rgb2 {
                    red: _,
                    green: _,
                    blue,
                },
                2,
            ) => Some(*blue),
            (
                Color::RgbBoth {
                    r,
                    g: _,
                    b: _,
                    red: _,
                    green: _,
                    blue: _,
                },
                0,
            ) => Some(*r),
            (
                Color::RgbBoth {
                    r: _,
                    g,
                    b: _,
                    red: _,
                    green: _,
                    blue: _,
                },
                1,
            ) => Some(*g),
            (
                Color::RgbBoth {
                    r: _,
                    g: _,
                    b,
                    red: _,
                    green: _,
                    blue: _,
                },
                2,
            ) => Some(*b),
            _ => None,
        }
    };

    let mut marked: Option<usize> = None;
    let mut collected: Vec<usize> = Vec::new();
    for idx in 0..3 {
        if let Some(v) = get(&c, idx) {
            if v >= 200 {
                marked = Some(idx);
            } else if v <= 50 {
                collected.push(idx);
            }
        }
    }

    if let Some(m) = marked {
        if collected.len() == 2 {
            let val = get(&c, m).unwrap();
            let boosted = if (1.5 * val as f64) > 255.0 {
                255
            } else {
                (1.5 * val as f64) as i32
            };
            let mut out = c;
            for idx in collected {
                set(&mut out, idx, 0);
            }
            set(&mut out, m, boosted);
            return out;
        }
    }
    c
}

fn set(c: &mut Color, idx: usize, v: i32) {
    match c {
        Color::Rgb { r, g, b } => match idx {
            0 => *r = v,
            1 => *g = v,
            _ => *b = v,
        },
        Color::Rgb2 { red, green, blue } => match idx {
            0 => *red = v,
            1 => *green = v,
            _ => *blue = v,
        },
        Color::RgbBoth { r, g, b, .. } => match idx {
            0 => *r = v,
            1 => *g = v,
            _ => *b = v,
        },
        _ => {}
    }
}

/// `isCloseToBlack(e, t)` — module 32071.
///
/// ```js
/// o=(e,t)=>{
///   if(e&&Object.prototype.hasOwnProperty.call(e,"red")){
///     const r=e.red,n=e.green,i=e.blue;
///     if(r<t&&n<t&&i<t)return!0
///   }
///   return!1
/// }
/// ```
/// Only objects that carry a `red` property are considered.
pub fn is_close_to_black(c: Color, threshold: i32) -> bool {
    match c {
        Color::Rgb2 { red, green, blue } => {
            red < threshold && green < threshold && blue < threshold
        }
        // r=g=b=0, so `0 < t && 0 < t && 0 < t` reduces to `0 < t`.
        Color::Black => 0 < threshold,
        Color::RgbBoth {
            red, green, blue, ..
        } => red < threshold && green < threshold && blue < threshold,
        _ => false,
    }
}

/// `rgbChangerBili(e)` — module 32071.
///
/// ```js
/// n=e=>{
///   const t=Math.max(...e);
///   if(0!==t){const r=255/t;e[0]=Math.floor(e[0]*r),e[1]=Math.floor(e[1]*r),e[2]=Math.floor(e[2]*r)}
///   return e
/// }
/// ```
/// MUTATES the input array (scale so the max channel becomes 255).
pub fn rgb_changer_bili(v: &mut [i32; 3]) {
    let max = v.iter().copied().max().unwrap_or(0);
    if max != 0 {
        let r = 255.0 / max as f64;
        v[0] = (v[0] as f64 * r).floor() as i32;
        v[1] = (v[1] as f64 * r).floor() as i32;
        v[2] = (v[2] as f64 * r).floor() as i32;
    }
}

/// `ajustColorOrder(e, t)` — module 42127.
///
/// ```js
/// d=(e,t)=>{
///   let r={r:0,g:0,b:0};
///   switch(t){
///     case"RGB":r={r:e.r||e.red,g:e.g||e.green,b:e.b||e.blue};break;
///     case"RBG":r={r:e.r||e.red,g:e.b||e.blue,b:e.g||e.green};break;
///     case"GRB":r={r:e.g||e.green,g:e.r||e.red,b:e.b||e.blue};break;
///     case"GBR":r={r:e.g||e.green,g:e.b||e.blue,b:e.r||e.red};break;
///     case"BRG":r={r:e.b||e.blue,g:e.r||e.red,b:e.g||e.green};break;
///     case"BGR":r={r:e.b||e.blue,g:e.g||e.green,b:e.r||e.red};break;
///     default:r=e
///   }
///   return r.r=r.r||0,r.g=r.g||0,r.b=r.b||0,r
/// }
/// ```
/// Returns an `{r,g,b}` object (the `||0` fallback turns `undefined` into 0).
pub fn ajust_color_order(c: Color, wire_map: &str) -> Color {
    let pick = |a: Option<i32>, b: Option<i32>| -> i32 {
        // JS `a || b` — first truthy value; both falsy -> the last one (0/undefined).
        match a {
            Some(v) if v != 0 => v,
            _ => b.unwrap_or_default(),
        }
    };
    let (r0, g0, b0) = (c.r(), c.g(), c.b());
    let (red, green, blue) = (c.red(), c.green(), c.blue());
    match wire_map {
        "RGB" => Color::Rgb {
            r: pick(r0, red),
            g: pick(g0, green),
            b: pick(b0, blue),
        },
        "RBG" => Color::Rgb {
            r: pick(r0, red),
            g: pick(b0, blue),
            b: pick(g0, green),
        },
        "GRB" => Color::Rgb {
            r: pick(g0, green),
            g: pick(r0, red),
            b: pick(b0, blue),
        },
        "GBR" => Color::Rgb {
            r: pick(g0, green),
            g: pick(b0, blue),
            b: pick(r0, red),
        },
        "BRG" => Color::Rgb {
            r: pick(b0, blue),
            g: pick(r0, red),
            b: pick(g0, green),
        },
        "BGR" => Color::Rgb {
            r: pick(b0, blue),
            g: pick(g0, green),
            b: pick(r0, red),
        },
        // default: `r = e` (same object) then r/g/b coerced to 0 when absent.
        // For an `{red,green,blue}` input this ADDS r:0,g:0,b:0 to the object,
        // which makes the following `convertToBlack` see `0<=t` on r/g/b and
        // return black for every color.  We model that by returning RgbBoth.
        _ => match c {
            Color::Rgb { r, g, b } => Color::Rgb { r, g, b },
            Color::Rgb2 { red, green, blue } => Color::RgbBoth {
                r: 0,
                g: 0,
                b: 0,
                red,
                green,
                blue,
            },
            other => other,
        },
    }
}

/// `colorCalibration(e, t)` — module 42127 (single color variant).
///
/// ```js
/// s=(e,t)=>{const{r,g:n,b:i}=e;return{r:Math.floor(t.r*(r/255)),g:Math.floor(t.g*(n/255)),b:Math.floor(t.b*(i/255))}}
/// ```
/// NOTE the f64 order: `t.r * (r/255)` — division first, then multiply.
pub fn color_calibration(cal: &Calibration, c: Color) -> Color {
    let (r, g, b) = (c.r().unwrap_or(0), c.g().unwrap_or(0), c.b().unwrap_or(0));
    Color::Rgb {
        r: (cal.r as f64 * (r as f64 / 255.0)).floor() as i32,
        g: (cal.g as f64 * (g as f64 / 255.0)).floor() as i32,
        b: (cal.b as f64 * (b as f64 / 255.0)).floor() as i32,
    }
}

/// `batchColorCalibration(e, t)` — module 42127.
///
/// ```js
/// a=(e,t)=>{const{r,g:n,b:i}=e;return t.map(e=>({red:Math.floor(e.red*(r/255)),green:Math.floor(e.green*(n/255)),blue:Math.floor(e.blue*(i/255))}))}
/// ```
/// Returns an `{red,green,blue}` object per element.  An `undefined` element
/// throws in JS (`e.red` on undefined) — modeled as `Err`.
pub fn batch_color_calibration(cal: &Calibration, colors: &[Color]) -> Result<Vec<Color>, ()> {
    colors
        .iter()
        .map(|c| {
            let (red, green, blue) = match c.red() {
                Some(red) => (red, c.green().unwrap_or(0), c.blue().unwrap_or(0)),
                None => return Err(()), // JS: (undefined).red throws
            };
            Ok(Color::Rgb2 {
                red: (red as f64 * (cal.r as f64 / 255.0)).floor() as i32,
                green: (green as f64 * (cal.g as f64 / 255.0)).floor() as i32,
                blue: (blue as f64 * (cal.b as f64 / 255.0)).floor() as i32,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct Calibration {
    pub r: i32,
    pub g: i32,
    pub b: i32,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            r: 255,
            g: 255,
            b: 255,
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests (ported expectations from the original JS behavior)
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_to_black_all_below_threshold() {
        let c = Color::Rgb { r: 5, g: 5, b: 5 };
        assert_eq!(convert_to_black(c, 20), Color::Black);
    }

    #[test]
    fn convert_to_black_rgb2_variant() {
        let c = Color::Rgb2 {
            red: 5,
            green: 5,
            blue: 5,
        };
        assert_eq!(convert_to_black(c, 20), Color::Black);
        let c2 = Color::Rgb2 {
            red: 200,
            green: 10,
            blue: 10,
        };
        match convert_to_black(c2, 20) {
            Color::Rgb2 { red, green, blue } => {
                assert_eq!(red, 255); // 1.5*200=300 > 255 -> 255
                assert_eq!(green, 0);
                assert_eq!(blue, 0);
            }
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn convert_to_black_no_boost_without_two_collected() {
        // only one key <= 50 -> no boost
        let c = Color::Rgb {
            r: 250,
            g: 100,
            b: 30,
        };
        assert_eq!(
            convert_to_black(c, 20),
            Color::Rgb {
                r: 250,
                g: 100,
                b: 30
            }
        );
    }

    #[test]
    fn is_close_to_black_only_red_variant() {
        assert!(is_close_to_black(
            Color::Rgb2 {
                red: 1,
                green: 2,
                blue: 3
            },
            10
        ));
        assert!(!is_close_to_black(Color::Rgb { r: 1, g: 2, b: 3 }, 10));
        assert!(is_close_to_black(Color::Black, 10));
    }

    #[test]
    fn rgb_changer_bili_scales_max() {
        let mut v = [100, 50, 25];
        rgb_changer_bili(&mut v);
        // f64: 255/100 = 2.54999..., so 100*2.55 -> 254.999... -> floor 254.
        // floor(50*2.55)=127, floor(25*2.55)=63.  Verified against Node.
        assert_eq!(v, [254, 127, 63]);
    }

    #[test]
    fn ajust_color_order_variants() {
        let c = Color::Rgb2 {
            red: 10,
            green: 20,
            blue: 30,
        };
        assert_eq!(
            ajust_color_order(c, "RGB"),
            Color::Rgb {
                r: 10,
                g: 20,
                b: 30
            }
        );
        assert_eq!(
            ajust_color_order(c, "RBG"),
            Color::Rgb {
                r: 10,
                g: 30,
                b: 20
            }
        );
        assert_eq!(
            ajust_color_order(c, "GRB"),
            Color::Rgb {
                r: 20,
                g: 10,
                b: 30
            }
        );
        assert_eq!(
            ajust_color_order(c, "GBR"),
            Color::Rgb {
                r: 20,
                g: 30,
                b: 10
            }
        );
        assert_eq!(
            ajust_color_order(c, "BRG"),
            Color::Rgb {
                r: 30,
                g: 10,
                b: 20
            }
        );
        assert_eq!(
            ajust_color_order(c, "BGR"),
            Color::Rgb {
                r: 30,
                g: 20,
                b: 10
            }
        );
    }

    #[test]
    fn batch_color_calibration_scales() {
        let cal = Calibration {
            r: 255,
            g: 128,
            b: 0,
        };
        let out = batch_color_calibration(
            &cal,
            &[Color::Rgb2 {
                red: 255,
                green: 255,
                blue: 255,
            }],
        )
        .unwrap();
        assert_eq!(
            out[0],
            Color::Rgb2 {
                red: 255,
                green: 128,
                blue: 0
            }
        );
    }

    #[test]
    fn batch_color_calibration_undefined_throws() {
        let cal = Calibration::default();
        assert!(batch_color_calibration(&cal, &[Color::Undefined]).is_err());
    }
}
