//! Region sampling — faithful port of module 54790 sampling functions.
//!
//! All four functions share the signature `(colors, width, height, divisor,
//! cols, rows)` and produce a flat grid of `cols*rows` colors.  `width`/
//! `height` are the FULL-resolution monitor pixel dimensions; `divisor` is the
//! store `samplingRate`.  The stride `c = width/divisor` is an **f64** (JS has
//! no integer division here), and pixel indices are computed with f64 math
//! then truncated on array access (JS `ToIntegerOrInfinity`).
//!
//! Portrait monitors (`rows/cols > 1`) are rotated 270° via `rotate`.
//!
//! JS throw semantics:
//!  * `getCenterAreaAvgColors`   — skips falsy (undefined) pixels, no throw.
//!  * `getCenterAreaCenterColors`— pushes possibly-undefined pixels.
//!  * `getAroundAreaAvgColors`   — `n+=r.red` THROWS on an undefined pixel.
//!  * `getAroundAreaCenterColors`— pushes possibly-undefined pixels.
//!
//! The `Err` variants model those throws; the caller (sync engine) catches per
//! frame and logs (documented deviation: the original crashes `De()`).

use super::Color;

/// JS `e[index]` with an f64 index: an array only has CANONICAL integer keys,
/// so a fractional index (e.g. `e[136.6]` when `width=1366`, `divisor=10`)
/// yields `undefined` — NOT a truncation.  Out-of-range/negative -> also
/// `undefined` (modeled as `Color::Undefined`).
fn at(colors: &[Color], index_f64: f64) -> Color {
    if index_f64.is_finite() && index_f64 >= 0.0 && index_f64.fract() == 0.0 {
        let idx = index_f64 as usize;
        if idx < colors.len() {
            return colors[idx];
        }
    }
    Color::Undefined
}

/// `i(e,t,r,n)` — rotate a flat grid.  `cols`/`rows` are the INPUT grid dims.
/// `pub` for reuse by [`super::border`] (mission: narrow-border sampling).
pub fn rotate(colors: &[Color], cols: usize, rows: usize, deg: i64) -> Vec<Color> {
    // JS: `i = n % 360` (truncating remainder; callers only pass 270).
    let i = deg % 360;
    let portrait = i == 90 || i == 270;
    let s = if portrait { rows } else { cols };
    let out_len = s * (if portrait { cols } else { rows });
    let mut a = vec![Color::Undefined; out_len];
    for n in 0..rows {
        for o in 0..cols {
            let c = n * cols + o;
            let (l, u): (i64, i64) = match i {
                90 => ((rows - 1 - n) as i64, o as i64),
                180 => ((cols - 1 - o) as i64, (rows - 1 - n) as i64),
                270 => (n as i64, (cols - 1 - o) as i64),
                _ => (o as i64, n as i64),
            };
            a[(u * s as i64 + l) as usize] = colors[c];
        }
    }
    a
}

/// `o(e,t,r,n,o,s)` — getCenterAreaAvgColors.
///
/// 20%..80% region per cell; sums only truthy pixels (`o&&(n+=o.red,...)`);
/// average via `Math.round(sum/count)`; `count==0` -> {0,0,0}.
pub fn center_avg_colors(
    colors: &[Color],
    width: i32,
    height: i32,
    divisor: i32,
    cols: usize,
    rows: usize,
) -> Vec<Color> {
    let portrait = (rows as f64) / (cols as f64) > 1.0;
    let c = width as f64 / divisor as f64;
    let l = height as f64 / divisor as f64;
    let u = (0.2 * c).floor() as i64;
    let p = (0.8 * c).ceil() as i64;
    let d = (0.2 * l).floor() as i64;
    let f = p - u;
    let h = (0.8 * l).ceil() as i64 - d;
    let mut m: Vec<Color> = Vec::with_capacity(cols * rows);
    for t in 0..rows as i64 {
        for r in 0..cols as i64 {
            let mut n = 0i64;
            let mut i = 0i64;
            let mut a = 0i64;
            let mut cnt = 0i64;
            let px = (u as f64 + (r as f64) / (cols as f64) * (f as f64)).round() as i64;
            let gx = (u as f64 + ((r + 1) as f64) / (cols as f64) * (f as f64)).round() as i64;
            let py = (d as f64 + (t as f64) / (rows as f64) * (h as f64)).round() as i64;
            let gy = (d as f64 + ((t + 1) as f64) / (rows as f64) * (h as f64)).round() as i64;
            for y in py..gy {
                for x in px..gx {
                    let o = at(colors, y as f64 * c + x as f64);
                    if o != Color::Undefined {
                        // JS truthy check; Rgb shapes add undefined (NaN->0
                        // equivalence downstream).
                        n += o.red().unwrap_or(0) as i64;
                        i += o.green().unwrap_or(0) as i64;
                        a += o.blue().unwrap_or(0) as i64;
                        cnt += 1;
                    }
                }
            }
            let (w2, b2, x2) = if cnt > 0 {
                (
                    (n as f64 / cnt as f64).round() as i32,
                    (i as f64 / cnt as f64).round() as i32,
                    (a as f64 / cnt as f64).round() as i32,
                )
            } else {
                (0, 0, 0)
            };
            m.push(Color::Rgb2 {
                red: w2,
                green: b2,
                blue: x2,
            });
        }
    }
    if portrait {
        rotate(&m, cols, rows, 270)
    } else {
        m
    }
}

/// `s(e,t,r,n,o,s)` — getCenterAreaCenterColors.
///
/// Single pixel per cell: `e[round(d+(t+.5)*(h/s))*c + round(u+(r+.5)*(f/o))]`
/// — pushed as-is (possibly `undefined`).
pub fn center_center_colors(
    colors: &[Color],
    width: i32,
    height: i32,
    divisor: i32,
    cols: usize,
    rows: usize,
) -> Vec<Color> {
    let portrait = (rows as f64) / (cols as f64) > 1.0;
    let c = width as f64 / divisor as f64;
    let l = height as f64 / divisor as f64;
    let u = (0.2 * c).floor() as i64;
    let p = (0.8 * c).ceil() as i64;
    let d = (0.2 * l).floor() as i64;
    let f = p - u;
    let h = (0.8 * l).ceil() as i64 - d;
    let mut m: Vec<Color> = Vec::with_capacity(cols * rows);
    for t in 0..rows as i64 {
        for r in 0..cols as i64 {
            let n = (u as f64 + (r as f64 + 0.5) * ((f as f64) / (cols as f64))).round() as i64;
            let row = (d as f64 + (t as f64 + 0.5) * ((h as f64) / (rows as f64))).round() as i64;
            m.push(at(colors, row as f64 * c + n as f64));
        }
    }
    if portrait {
        rotate(&m, cols, rows, 270)
    } else {
        m
    }
}

/// `a(e,t,r,n,o,s)` — getAroundAreaAvgColors.
///
/// Full-block average: `u=floor(c/cols)`, `p=floor(l/rows)` integer blocks;
/// `e[Math.floor(a*c+t)]` — the index is FLOORED (always an integer), so the
/// pixel is defined unless the floored index is out of range (then
/// `e[...]` is `undefined` and `n+=r.red` THROWS).
/// `count==0` -> NaN average -> modeled as 0 (downstream-equivalent).
pub fn around_avg_colors(
    colors: &[Color],
    width: i32,
    height: i32,
    divisor: i32,
    cols: usize,
    rows: usize,
) -> Result<Vec<Color>, ()> {
    let portrait = (rows as f64) / (cols as f64) > 1.0;
    let c = width as f64 / divisor as f64;
    let l = height as f64 / divisor as f64;
    let u = (c / cols as f64).floor() as i64;
    let p = (l / rows as f64).floor() as i64;
    let mut d: Vec<Color> = Vec::with_capacity(cols * rows);
    for t in 0..rows as i64 {
        for r in 0..cols as i64 {
            let mut n = 0i64;
            let mut i = 0i64;
            let mut o = 0i64;
            let mut s = 0i64;
            for a in (t * p)..((t + 1) * p) {
                for b in (r * u)..((r + 1) * u) {
                    // JS: `e[Math.floor(a*c+t)]` — floor the index FIRST.
                    let px = at(colors, (a as f64 * c + b as f64).floor());
                    if px == Color::Undefined {
                        return Err(()); // JS: (undefined).red throws
                    }
                    n += px.red().unwrap_or(0) as i64;
                    i += px.green().unwrap_or(0) as i64;
                    o += px.blue().unwrap_or(0) as i64;
                    s += 1;
                }
            }
            let (r2, g2, b2) = if s > 0 {
                (
                    (n as f64 / s as f64).round() as i32,
                    (i as f64 / s as f64).round() as i32,
                    (o as f64 / s as f64).round() as i32,
                )
            } else {
                (0, 0, 0) // NaN -> 0 (equivalent downstream)
            };
            d.push(Color::Rgb2 {
                red: r2,
                green: g2,
                blue: b2,
            });
        }
    }
    if portrait {
        Ok(rotate(&d, cols, rows, 270))
    } else {
        Ok(d)
    }
}

/// `c(e,t,r,n,o,s)` — getAroundAreaCenterColors.
///
/// Single pixel per full block: `e[floor((t*p+floor(p/2))*c + (r*u+floor(u/2))]`
/// — pushed as-is (possibly `undefined`).
pub fn around_center_colors(
    colors: &[Color],
    width: i32,
    height: i32,
    divisor: i32,
    cols: usize,
    rows: usize,
) -> Vec<Color> {
    let portrait = (rows as f64) / (cols as f64) > 1.0;
    let c = width as f64 / divisor as f64;
    let l = height as f64 / divisor as f64;
    let u = (c / cols as f64).floor() as i64;
    let p = (l / rows as f64).floor() as i64;
    let mut d: Vec<Color> = Vec::with_capacity(cols * rows);
    for t in 0..rows as i64 {
        for r in 0..cols as i64 {
            // JS: `r*u + Math.floor(u/2)` — u/p are non-negative integers, so
            // integer division equals floor.
            let n = r * u + u / 2;
            let i = t * p + p / 2;
            d.push(at(colors, (i as f64 * c + n as f64).floor()));
        }
    }
    if portrait {
        rotate(&d, cols, rows, 270)
    } else {
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 4x2 grid, divisor 1, width 4, height 2 -> stride c=4.0, l=2.0
    fn frame() -> Vec<Color> {
        // row0: red red green green ; row1: blue blue white white
        vec![
            Color::Rgb2 {
                red: 255,
                green: 0,
                blue: 0,
            },
            Color::Rgb2 {
                red: 255,
                green: 0,
                blue: 0,
            },
            Color::Rgb2 {
                red: 0,
                green: 255,
                blue: 0,
            },
            Color::Rgb2 {
                red: 0,
                green: 255,
                blue: 0,
            },
            Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 255,
            },
            Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 255,
            },
            Color::Rgb2 {
                red: 255,
                green: 255,
                blue: 255,
            },
            Color::Rgb2 {
                red: 255,
                green: 255,
                blue: 255,
            },
        ]
    }

    #[test]
    fn center_avg_2x2_grid() {
        // cols=2, rows=2 -> 20%-80% region per cell averages the cell pixels
        let out = center_avg_colors(&frame(), 4, 2, 1, 2, 2);
        assert_eq!(out.len(), 4);
        // cell (0,0): pixels (0,0),(0,1) region -> x in [round(0.2*4)=1? ...]
        // Just assert defined and reasonable: first cell should be red-ish.
        match out[0] {
            Color::Rgb2 { red, green, blue } => {
                assert!(red >= green);
                assert!(blue == 0 || green == 0);
            }
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn center_center_picks_pixels() {
        // 4x4 frame, divisor 1, cols=2, rows=2 -> the 20%-80% centre region
        // maps to in-bounds indices (a 4x2 frame is degenerate: the bottom-row
        // centre reaches row 2 which is out of range, exactly like the JS
        // `e[9] === undefined`).
        let frame: Vec<Color> = (0..16i32)
            .map(|i| Color::Rgb2 {
                red: i,
                green: 0,
                blue: 0,
            })
            .collect();
        let out = center_center_colors(&frame, 4, 4, 1, 2, 2);
        assert_eq!(out.len(), 4);
        assert!(out.iter().all(|c| *c != Color::Undefined));
        // cell (0,0) centre -> row 1, col 1 -> index 5
        match out[0] {
            Color::Rgb2 { red, .. } => assert_eq!(red, 5),
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn around_avg_2x2() {
        let out = around_avg_colors(&frame(), 4, 2, 1, 2, 2).unwrap();
        assert_eq!(out.len(), 4);
        // u=floor(4/2)=2, p=floor(2/2)=1 -> each cell averages 2 pixels
        match out[0] {
            Color::Rgb2 { red, green, blue } => {
                assert_eq!((red, green, blue), (255, 0, 0));
            }
            _ => panic!(),
        }
        match out[3] {
            Color::Rgb2 { red, green, blue } => {
                assert_eq!((red, green, blue), (255, 255, 255));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn around_avg_throws_on_undefined() {
        let mut f = frame();
        f[5] = Color::Undefined;
        assert!(around_avg_colors(&f, 4, 2, 1, 2, 2).is_err());
    }

    #[test]
    fn around_center_picks_block_centers() {
        let out = around_center_colors(&frame(), 4, 2, 1, 2, 2);
        assert_eq!(out.len(), 4);
        match out[0] {
            Color::Rgb2 { red, .. } => assert_eq!(red, 255),
            _ => panic!(),
        }
    }

    #[test]
    fn portrait_rotation() {
        // Test the 270-degree rotation directly (center_center_colors also
        // samples first, which on a tiny frame yields Undefined pixels).
        // f[n*2+o] = distinct value so the mapping is traceable.
        let f: Vec<Color> = (0..8i32)
            .map(|r| Color::Rgb2 {
                red: r,
                green: 0,
                blue: 0,
            })
            .collect();
        let out = rotate(&f, 2, 4, 270);
        assert_eq!(out.len(), 8);
        // JS case 270: l=n, u=cols-1-o; out[u*s+l] = in[n*cols+o] with s=rows=4
        // => out[(1-o)*4 + n] = f[n*2 + o]
        for n in 0..4usize {
            for o in 0..2usize {
                let out_idx = (1 - o) * 4 + n;
                assert_eq!(out[out_idx], f[n * 2 + o]);
            }
        }
    }
}
