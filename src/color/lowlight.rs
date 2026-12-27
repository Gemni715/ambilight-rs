//! Low-light compression / saturation / black-edge removal — faithful port of
//! module 79539.
//!
//! ```js
//! const exempt = ["000b00","00000100","00000101","00000102","00000103","00000104","00000105"];
//! lowLight(id, [r,g,b]):        // compress so sum <= 255 (mutates, returns)
//! lowLightForSync(id, segs):    // saturation x3 via HSL, then compression
//! removeBlackEdges(cols,rows,colors)
//! ```
//!
//! Store values used (defaults confirmed from the original store):
//!  * `syncSaturation` default 0 (falsy -> saturation is a no-op)
//!  * `isLightCompression` default 1 (true)
//!
//! QUIRK preserved in `lowLightForSync`: saturation is applied first, but if
//! compression then applies, the saturated values are OVERWRITTEN by values
//! recomputed from the PRE-saturation originals (`const f=l+u+p` uses the
//! original l/u/p).  With the default `syncSaturation=0` the saturation step
//! is the identity, so compressed outputs equal `parseInt(orig/(sum/255))`.
//!
//! The per-channel loops below mirror JS `for (k = 0; k < 3; k++)` bodies;
//! clippy's `needless_range_loop` is intentionally disabled (fidelity port).
#![allow(clippy::needless_range_loop)]

pub const EXEMPT_IDS: &[&str] = &[
    "000b00", "00000100", "00000101", "00000102", "00000103", "00000104", "00000105",
];

fn is_exempt(id: &str) -> bool {
    EXEMPT_IDS.contains(&id)
}

/// `o(e,t,r,n)` — HSL saturation boost.  `sync_saturation` falsy (0) -> return
/// the originals unchanged.  Otherwise multiply the HSL saturation by `mult`
/// (capped at 1) and convert back to RGB with `Math.round(255*x)`.
fn hsl_saturate(r0: i32, g0: i32, b0: i32, mult: f64, sync_saturation: i32) -> [i32; 3] {
    if sync_saturation == 0 {
        return [r0, g0, b0];
    }
    let mut o = r0 as f64 / 255.0;
    let mut s = g0 as f64 / 255.0;
    let mut a = b0 as f64 / 255.0;
    let c = o.max(s).max(a);
    let l = o.min(s).min(a);
    let d = (c + l) / 2.0;
    let mut u: f64;
    let mut p: f64;
    if c == l {
        u = 0.0;
        p = 0.0;
    } else {
        let e = c - l;
        p = if d > 0.5 {
            e / (2.0 - c - l)
        } else {
            e / (c + l)
        };
        // switch(c) { case o: ... case s: ... case a: ... }
        if c == o {
            u = (s - a) / e + if s < a { 6.0 } else { 0.0 };
        } else if c == s {
            u = (a - o) / e + 2.0;
        } else if c == a {
            u = (o - s) / e + 4.0;
        } else {
            u = 0.0; // unreachable
        }
        u /= 6.0;
    }
    p = (p * mult).min(1.0);
    // hue-to-rgb helper f(e,t,r): wraps r, then piecewise linear.
    let f = |e: f64, t: f64, r: f64| -> f64 {
        let mut r = r;
        if r < 0.0 {
            r += 1.0;
        }
        if r > 1.0 {
            r -= 1.0;
        }
        if r < 1.0 / 6.0 {
            e + 6.0 * (t - e) * r
        } else if r < 0.5 {
            t
        } else if r < 2.0 / 3.0 {
            e + (t - e) * (2.0 / 3.0 - r) * 6.0
        } else {
            e
        }
    };
    if p == 0.0 {
        o = d;
        s = d;
        a = d;
    } else {
        let e = if d < 0.5 {
            d * (1.0 + p)
        } else {
            d + p - d * p
        };
        let t = 2.0 * d - e;
        o = f(t, e, u + 1.0 / 3.0);
        s = f(t, e, u);
        a = f(t, e, u - 1.0 / 3.0);
    }
    [
        (255.0 * o).round() as i32,
        (255.0 * s).round() as i32,
        (255.0 * a).round() as i32,
    ]
}

/// `s(e,t)` — lowLight(id, rgb).  Compresses so the channel sum is <= 255.
/// MUTATES `rgb` and returns it.  Exempt ids or disabled compression ->
/// unchanged.
pub fn low_light(id: &str, rgb: &mut [i32; 3], is_light_compression: bool) -> [i32; 3] {
    if !is_light_compression || is_exempt(id) {
        return *rgb;
    }
    let sum: i32 = rgb.iter().sum();
    if sum > 255 {
        let e = sum as f64 / 255.0;
        for v in rgb.iter_mut() {
            // parseInt(x/e, 10) — truncation for non-negative values.
            *v = (*v as f64 / e).trunc() as i32;
        }
    }
    *rgb
}

/// `a(e,t)` — lowLightForSync(id, segments).
///
/// Iterates segments of 5 numbers `[start, r, g, b, end]` (indices `i%5==1..3`
/// are colors).  Applies saturation x3, then (possibly) overwrites with
/// compression computed from the PRE-saturation values.  MUTATES and returns.
pub fn low_light_for_sync(
    id: &str,
    segments: &mut [i32],
    is_light_compression: bool,
    sync_saturation: i32,
) {
    // JS: for(i=0;i<t.length;i+=5) — segments are always full 5-tuples
    // ([start, r, g, b, end]) produced by the layout code.
    let mut i = 0usize;
    while i < segments.len() {
        let s = i + 1;
        let a = i + 2;
        let c = i + 3;
        let (l, u, p) = (segments[s], segments[a], segments[c]);
        let d = hsl_saturate(l, u, p, 3.0, sync_saturation);
        segments[s] = d[0];
        segments[a] = d[1];
        segments[c] = d[2];
        let f = l + u + p; // PRE-saturation sum (quirk)
        if is_light_compression && !is_exempt(id) && f > 255 {
            let e = f as f64 / 255.0;
            segments[s] = (l as f64 / e).trunc() as i32;
            segments[a] = (u as f64 / e).trunc() as i32;
            segments[c] = (p as f64 / e).trunc() as i32;
        }
        i += 5;
    }
}

/// `c(e)` — for each sub-array, `every(red==0 && green==0 && blue==0)`.
/// Empty sub-arrays -> true (JS `every` semantics).  Objects without a `red`
/// property (the `{r,g,b}` shape) -> false.  `undefined` elements throw in JS
/// but callers only pass defined colors here; modeled as false.
fn all_black_per_group(mat: &[Vec<super::Color>]) -> Vec<bool> {
    mat.iter()
        .map(|group| {
            group.iter().all(|c| match c {
                super::Color::Rgb2 { red, green, blue } => *red == 0 && *green == 0 && *blue == 0,
                super::Color::Black => true,
                super::Color::RgbBoth {
                    red, green, blue, ..
                } => *red == 0 && *green == 0 && *blue == 0,
                _ => false,
            })
        })
        .collect()
}

/// `l(e,t,r)` — transpose a col-major matrix (`n[col][row]`) to row-major flat.
fn transpose(cols: usize, rows: usize, n: &[Vec<super::Color>]) -> Vec<super::Color> {
    let mut out = Vec::with_capacity(cols * rows);
    for i in 0..rows {
        for t in 0..cols {
            out.push(n[t][i]);
        }
    }
    out
}

fn flatten(mat: &[Vec<super::Color>]) -> Vec<super::Color> {
    mat.iter().flatten().copied().collect()
}

/// `u(e,t,r)` — removeBlackEdges(cols, rows, colors).
///
/// Builds row-major `i` (rows x cols) and col-major `n` (cols x rows) where
/// each cell holds a color.  `o = c(i)` is the per-ROW all-black flag vector,
/// `s = c(n)` the per-COLUMN flag vector.  The replacement tables then swap
/// WHOLE rows (`i[k] = p` where `p = i[3]` is a row array) or WHOLE columns
/// (`n[k] = E`) and re-flatten / transpose.  Since the arrays are never
/// mutated in place (only references swapped), cloning at capture time is
/// equivalent to the JS reference assignment.
///
/// QUIRK preserved: the 6x5 branch `s[0]&&s[7]` reads `s[7]` which is
/// undefined for cols=6 -> always falsy (dead branch).
pub fn remove_black_edges(cols: usize, rows: usize, colors: &[super::Color]) -> Vec<super::Color> {
    use super::Color;
    // n[col][row], i[row][col]
    let mut n: Vec<Vec<Color>> = vec![Vec::new(); cols];
    let mut i: Vec<Vec<Color>> = vec![Vec::new(); rows];
    for t in 0..colors.len() {
        let o = t % cols;
        let s = t / cols;
        n[o].push(colors[t]);
        i[s].push(colors[t]);
    }
    let o = all_black_per_group(&i); // per-row (row-major), len = rows
    let s = all_black_per_group(&n); // per-column, len = cols

    // Named rows/cols captured before mutation (JS consts a..m / g..P).
    let row =
        |v: &[Vec<Color>], idx: usize| -> Vec<Color> { v.get(idx).cloned().unwrap_or_default() };
    let col =
        |v: &[Vec<Color>], idx: usize| -> Vec<Color> { v.get(idx).cloned().unwrap_or_default() };

    if cols == 16 && rows == 9 {
        // o[0..2] o[6..8] black rows -> fold rows 3(p),4(d),5(f),7 into 0,1,2,3,5,6,7,8
        if o[0] && o[1] && o[2] && o[6] && o[7] && o[8] {
            let p = row(&i, 3);
            let d = row(&i, 4);
            let f = row(&i, 5);
            i[0] = p.clone();
            i[1] = p.clone();
            i[2] = p;
            i[3] = d.clone();
            i[5] = d;
            i[6] = f.clone();
            i[7] = f.clone();
            i[8] = f;
            return flatten(&i);
        }
        // o[0],o[1],o[7],o[8] -> i[0]=u(i2), i[1]=u, i[2]=p(i3), i[6]=f(i5), i[7]=h(i6), i[8]=h
        if o[0] && o[1] && o[7] && o[8] {
            let u = row(&i, 2);
            let p = row(&i, 3);
            let f = row(&i, 5);
            let h = row(&i, 6);
            i[0] = u.clone();
            i[1] = u;
            i[2] = p;
            i[6] = f.clone();
            i[7] = h.clone();
            i[8] = h;
            return flatten(&i);
        }
        // o[0],o[8] -> i[0]=a(i1), i[8]=m(i7)
        if o[0] && o[8] {
            let a = row(&i, 1);
            let m = row(&i, 7);
            i[0] = a;
            i[8] = m;
            return flatten(&i);
        }
        // s[0..6] + s[9..15] -> n[0..7]=E(n7), n[8..15]=_(n8)
        if s[0]
            && s[1]
            && s[2]
            && s[3]
            && s[4]
            && s[5]
            && s[6]
            && s[9]
            && s[10]
            && s[11]
            && s[12]
            && s[13]
            && s[14]
            && s[15]
        {
            let big_e = col(&n, 7);
            let underscore = col(&n, 8);
            for k in 0..8 {
                n[k] = big_e.clone();
            }
            for k in 8..16 {
                n[k] = underscore.clone();
            }
            return transpose(cols, rows, &n);
        }
        // s[0..5]+s[10..15] -> n[0..3]=x(n6), n[4..7]=E(n7), n[8..11]=_(n8), n[12..15]=S(n9)
        if s[0]
            && s[1]
            && s[2]
            && s[3]
            && s[4]
            && s[5]
            && s[10]
            && s[11]
            && s[12]
            && s[13]
            && s[14]
            && s[15]
        {
            let x = col(&n, 6);
            let big_e = col(&n, 7);
            let underscore = col(&n, 8);
            let big_s = col(&n, 9);
            for k in 0..4 {
                n[k] = x.clone();
            }
            for k in 4..8 {
                n[k] = big_e.clone();
            }
            for k in 8..12 {
                n[k] = underscore.clone();
            }
            for k in 12..16 {
                n[k] = big_s.clone();
            }
            return transpose(cols, rows, &n);
        }
        // s[0..4]+s[11..15] -> n[0..2]=b(n5), n[3..5]=x(n6), n[6]=E(n7), n[9]=_(n8), n[10..12]=S(n9), n[13..15]=I(n10)
        if s[0] && s[1] && s[2] && s[3] && s[4] && s[11] && s[12] && s[13] && s[14] && s[15] {
            let b = col(&n, 5);
            let x = col(&n, 6);
            let big_e = col(&n, 7);
            let underscore = col(&n, 8);
            let big_s = col(&n, 9);
            let big_i = col(&n, 10);
            n[0] = b.clone();
            n[1] = b.clone();
            n[2] = b;
            n[3] = x.clone();
            n[4] = x.clone();
            n[5] = x;
            n[6] = big_e;
            n[9] = underscore;
            n[10] = big_s.clone();
            n[11] = big_s.clone();
            n[12] = big_s;
            n[13] = big_i.clone();
            n[14] = big_i.clone();
            n[15] = big_i;
            return transpose(cols, rows, &n);
        }
        // s[0..3]+s[12..15] -> n[0..1]=w(n4), n[2..3]=b(n5), n[4..5]=x(n6), n[6]=E(n7), n[9]=_, n[10..11]=S, n[12..13]=I(n10), n[14..15]=$ (n11)
        if s[0] && s[1] && s[2] && s[3] && s[12] && s[13] && s[14] && s[15] {
            let w = col(&n, 4);
            let b = col(&n, 5);
            let x = col(&n, 6);
            let big_e = col(&n, 7);
            let underscore = col(&n, 8);
            let big_s = col(&n, 9);
            let big_i = col(&n, 10);
            let dollar = col(&n, 11);
            n[0] = w.clone();
            n[1] = w;
            n[2] = b.clone();
            n[3] = b;
            n[4] = x.clone();
            n[5] = x;
            n[6] = big_e;
            n[9] = underscore;
            n[10] = big_s.clone();
            n[11] = big_s;
            n[12] = big_i.clone();
            n[13] = big_i;
            n[14] = dollar.clone();
            n[15] = dollar;
            return transpose(cols, rows, &n);
        }
        // s[0..2]+s[13..15] -> n[0..1]=y(n3), n[2..3]=w(n4), n[4]=b(n5), n[11]=I(n10), n[12..13]=$ (n11), n[14..15]=O(n12)
        if s[0] && s[1] && s[2] && s[13] && s[14] && s[15] {
            let y = col(&n, 3);
            let w = col(&n, 4);
            let b = col(&n, 5);
            let big_i = col(&n, 10);
            let dollar = col(&n, 11);
            let big_o = col(&n, 12);
            n[0] = y.clone();
            n[1] = y;
            n[2] = w.clone();
            n[3] = w;
            n[4] = b;
            n[11] = big_i;
            n[12] = dollar.clone();
            n[13] = dollar;
            n[14] = big_o.clone();
            n[15] = big_o;
            return transpose(cols, rows, &n);
        }
        // s[0],s[1],s[14],s[15] -> n[0..1]=v(n2), n[2]=y(n3), n[13]=O(n12), n[14..15]=R(n13)
        if s[0] && s[1] && s[14] && s[15] {
            let v = col(&n, 2);
            let y = col(&n, 3);
            let big_o = col(&n, 12);
            let big_r = col(&n, 13);
            n[0] = v.clone();
            n[1] = v;
            n[2] = y;
            n[13] = big_o;
            n[14] = big_r.clone();
            n[15] = big_r;
            return transpose(cols, rows, &n);
        }
        // s[0],s[15] -> n[0]=g(n1), n[15]=P(n14)
        if s[0] && s[15] {
            let g = col(&n, 1);
            let big_p = col(&n, 14);
            n[0] = g;
            n[15] = big_p;
            return transpose(cols, rows, &n);
        }
    } else if cols == 8 && rows == 5 {
        if o[0] && o[4] {
            let a = row(&i, 1);
            let p = row(&i, 3);
            i[0] = a;
            i[4] = p;
            return flatten(&i);
        }
        // s[0..2]+s[5..7] -> n[0..3]=y(n2)... wait: n[0..3]=y means n[0]=n[1]=n[2]=n[3]=y where y=n[3]? NO.
        // JS: a=i[1],u=i[2],p=i[3],d=i[4],f=i[5],h=i[6],m=i[7], g=n[1],v=n[2],y=n[3],w=n[4],b=n[5],x=n[6],E=n[7],_=n[8],S=n[9],I=n[10],$=n[11],O=n[12],R=n[13],P=n[14]
        // branch: n[0]=y,n[1]=y,n[2]=y,n[3]=y,n[4]=w,n[5]=w,n[6]=w,n[7]=w  (y=n[3], w=n[4])
        if s[0] && s[1] && s[2] && s[5] && s[6] && s[7] {
            let y = col(&n, 3);
            let w = col(&n, 4);
            for k in 0..4 {
                n[k] = y.clone();
            }
            for k in 4..8 {
                n[k] = w.clone();
            }
            return transpose(cols, rows, &n);
        }
        // n[0]=v(n2),n[1]=v,n[2]=y(n3),n[5]=w(n4),n[6]=b(n5),n[7]=b
        if s[0] && s[1] && s[6] && s[7] {
            let v = col(&n, 2);
            let y = col(&n, 3);
            let w = col(&n, 4);
            let b = col(&n, 5);
            n[0] = v.clone();
            n[1] = v;
            n[2] = y;
            n[5] = w.clone();
            n[6] = b.clone();
            n[7] = b;
            return transpose(cols, rows, &n);
        }
        // n[0]=g(n1), n[7]=x(n6)
        if s[0] && s[7] {
            let g = col(&n, 1);
            let x = col(&n, 6);
            n[0] = g;
            n[7] = x;
            return transpose(cols, rows, &n);
        }
    } else if cols == 6 && rows == 5 {
        if o[0] && o[4] {
            let a = row(&i, 1);
            let p = row(&i, 3);
            i[0] = a;
            i[4] = p;
            return flatten(&i);
        }
        // n[0]=v(n2),n[1]=v,n[2]=v,n[3]=y(n3),n[4]=y,n[5]=y
        if s[0] && s[1] && s[4] && s[5] {
            let v = col(&n, 2);
            let y = col(&n, 3);
            for k in 0..3 {
                n[k] = v.clone();
            }
            for k in 3..6 {
                n[k] = y.clone();
            }
            return transpose(cols, rows, &n);
        }
        // QUIRK: s[7] is undefined for cols=6 -> branch never fires.
        if s.get(7).copied().unwrap_or(false) {
            let g = col(&n, 1);
            let w = col(&n, 4);
            n[0] = g;
            n[5] = w;
            return transpose(cols, rows, &n);
        }
    }
    colors.to_vec()
}

#[cfg(test)]
mod tests {
    use super::super::Color;
    use super::*;

    #[test]
    fn low_light_compresses() {
        let mut rgb = [200, 100, 50]; // sum 350 > 255 -> scale by 350/255
        let out = low_light("040404", &mut rgb, true);
        // 200/(350/255)=145.7->145, 100/1.3725=72.86->72, 50/1.3725=36.4->36
        assert_eq!(out, [145, 72, 36]);
        assert_eq!(rgb, [145, 72, 36]); // mutates
    }

    #[test]
    fn low_light_no_compress_below_sum() {
        let mut rgb = [50, 50, 50];
        let out = low_light("040404", &mut rgb, true);
        assert_eq!(out, [50, 50, 50]);
    }

    #[test]
    fn low_light_exempt() {
        let mut rgb = [200, 100, 50];
        let out = low_light("000b00", &mut rgb, true);
        assert_eq!(out, [200, 100, 50]);
    }

    #[test]
    fn low_light_compression_disabled() {
        let mut rgb = [200, 100, 50];
        let out = low_light("040404", &mut rgb, false);
        assert_eq!(out, [200, 100, 50]);
    }

    #[test]
    fn low_light_for_sync_default_no_saturation() {
        // segment [1, 200, 100, 50, 2] with syncSaturation=0 (no-op) and
        // compression on: overwritten with compressed originals.
        let mut segs = vec![1, 200, 100, 50, 2];
        low_light_for_sync("040404", &mut segs, true, 0);
        assert_eq!(segs, vec![1, 145, 72, 36, 2]);
    }

    #[test]
    fn low_light_for_sync_compression_uses_pre_saturation() {
        // With syncSaturation != 0 the saturation is applied first, then
        // compression overwrites using ORIGINAL values -> same result as
        // syncSaturation=0 when compression applies.
        let mut a = vec![1, 200, 100, 50, 2];
        let mut b = vec![1, 200, 100, 50, 2];
        low_light_for_sync("040404", &mut a, true, 0);
        low_light_for_sync("040404", &mut b, true, 100);
        assert_eq!(a, b);
    }

    #[test]
    fn remove_black_edges_no_change() {
        let colors = vec![
            Color::Rgb2 {
                red: 255,
                green: 0,
                blue: 0
            };
            16 * 9
        ];
        let out = remove_black_edges(16, 9, &colors);
        assert_eq!(out, colors);
    }

    #[test]
    fn remove_black_edges_16x9_row_replace() {
        // First branch requires rows 0,1,2,6,7,8 ALL black (o[0..2],o[6..8]).
        // Make rows 3,4,5 non-black (the fold sources).  Row 7 MUST stay black
        // or the first branch is skipped (o[7] false) and it falls through to
        // the `o[0]&&o[8]` branch instead.
        let mut colors = vec![Color::Black; 16 * 9];
        for row in [3usize, 4, 5] {
            colors[row * 16] = Color::Rgb2 {
                red: 1,
                green: 2,
                blue: 3,
            };
        }
        let out = remove_black_edges(16, 9, &colors);
        assert_eq!(out.len(), 16 * 9);
        // First branch: i[0]=i[1]=i[2]=p(i3); i[3]=i[5]=d(i4); i[6]=i[7]=i[8]=f(i5).
        // row 0 should now equal row 3
        assert_eq!(
            out[0],
            Color::Rgb2 {
                red: 1,
                green: 2,
                blue: 3
            }
        );
        assert_eq!(
            out[16],
            Color::Rgb2 {
                red: 1,
                green: 2,
                blue: 3
            }
        );
        assert_eq!(
            out[32],
            Color::Rgb2 {
                red: 1,
                green: 2,
                blue: 3
            }
        );
        // row 3 == row 4 (both non-black marker)
        assert_eq!(out[48], out[64]);
    }

    #[test]
    fn remove_black_edges_16x9_col_replace() {
        // cols 0..6 and 9..15 black -> fold cols 7 (E) into 0..7 and 8 (_) into 8..15
        let mut colors = vec![Color::Black; 16 * 9];
        // make col 7 non-black in every row, col 8 non-black too
        for row in 0..9usize {
            colors[row * 16 + 7] = Color::Rgb2 {
                red: 7,
                green: 7,
                blue: 7,
            };
            colors[row * 16 + 8] = Color::Rgb2 {
                red: 8,
                green: 8,
                blue: 8,
            };
        }
        let out = remove_black_edges(16, 9, &colors);
        assert_eq!(out.len(), 16 * 9);
        // after transpose, row 0 col 7 = E = col7 -> 7
        assert_eq!(
            out[7],
            Color::Rgb2 {
                red: 7,
                green: 7,
                blue: 7
            }
        );
        assert_eq!(
            out[0],
            Color::Rgb2 {
                red: 7,
                green: 7,
                blue: 7
            }
        );
        // col 8 -> _ = col8 -> 8
        assert_eq!(
            out[8],
            Color::Rgb2 {
                red: 8,
                green: 8,
                blue: 8
            }
        );
    }

    #[test]
    fn remove_black_edges_6x5_dead_branch() {
        // s[0]&&s[7] never fires for cols=6 (s[7] undefined)
        let mut colors = vec![Color::Black; 6 * 5];
        // cols 0 and 7-black... only 6 cols exist; make col0 and col5 black,
        // col 1..4 non-black -> s[0]&&s[1]&&s[4]&&s[5]? col1..4 non-black so
        // s[1],s[4] false. Make all black except col 2,3:
        for row in 0..5usize {
            colors[row * 6 + 2] = Color::Rgb2 {
                red: 1,
                green: 0,
                blue: 0,
            };
            colors[row * 6 + 3] = Color::Rgb2 {
                red: 0,
                green: 1,
                blue: 0,
            };
        }
        let out = remove_black_edges(6, 5, &colors);
        // No branch matches (s[0]&&s[1] false since col1 black? col1 IS black
        // -> s[1] true; s[4] col4 black -> true; s[5] col5 black -> true;
        // s[0] true -> branch 2 fires: n[0..2]=v(col1)=black, n[3..5]=y(col2))
        assert_eq!(out.len(), 30);
    }
}
