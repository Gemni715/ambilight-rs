//! Narrow-border sampling — NEW sampling path (mission "APRIMORAMENTO
//! ABSOLUTO", priorities 1/3/4: spatial precision + efficiency).
//!
//! # Why
//!
//! The original sampling (module 54790) computes a full `cols x rows` grid
//! from the downsampled frame: `getAroundAreaCenterColors` reads one pixel
//! per cell scattered across the WHOLE screen, `getAroundAreaAvgColors`
//! averages whole-screen blocks.  But the layout (module 90337 `p`) only
//! consumes the grid's **border cells** — `borderIndexes` yields the top row,
//! bottom row, left column and right column (`top/bottom_indexes1`,
//! `left/right_indexes1`); the interior cells are used only by
//! `avgScreenColor`, `avgScreenLeftRightColor` and `removeBlackEdges`.
//!
//! This sampler therefore reads only:
//!
//!   * **Border cells** -> a NARROW STRIP hugging the corresponding screen
//!     edge (top/bottom/left/right), averaged over the strip.  The strip is
//!     distributed along the edge according to the cell's physical position
//!     (cell `r` of the top row samples the horizontal span of its block),
//!     which matches the physical LED position.  Averaging the strip reduces
//!     sensor noise.
//!   * **Interior cells** -> the single block-centre pixel (same as the
//!     original `aroundCenter`), needed by the functions above.
//!
//! It reads the raw RGB-triple bytes (`&[u8]`) DIRECTLY — no full-frame
//! `Vec<Color>` conversion (the original `frame_to_colors` allocated ~500 KB
//! per frame for a 1080p downsampled frame).  Out-of-range reads yield
//! `Color::Undefined`, preserving the original throw/degrade semantics
//! (`batchColorCalibration` returns `Err` -> the frame is logged and skipped).
//!
//! # Geometry (documented deviation)
//!
//! Block geometry uses integer division of the DOWNSAMPLED frame
//! dimensions (`ow = width/divisor`, `oh = height/divisor`) instead of the
//! original f64 stride (`c = width/divisor` as f64, fractional indices ->
//! `undefined`).  For divisible resolutions (the common case: 1920x1080 /
//! 10) the results are identical; for odd sizes the border strips are
//! approximate by at most one downsampled pixel.  Portrait grids
//! (`rows > cols`) are rotated 270° exactly like the original sampling
//! functions (reuses [`super::sampling::rotate`]).
//!
//! The capture stage still delivers full frames (the XDG portal requires it);
//! the savings are entirely in post-processing, as the mission requires.

use super::sampling::rotate;
use super::Color;

/// Sample the border grid directly from a raw RGB-triple frame.
///
/// * `frame`   — flat RGB triples (`z[e], z[e+1], z[e+2]`), already
///   downsampled by the capture stage (stride = `divisor`).
/// * `width`, `height` — FULL-resolution monitor dimensions.  The downsampled
///   dimensions are `div_ceil(dim / divisor)` — identical to the capture
///   stage's downsampling (`ow = w.div_ceil(SAMPLING_RATE)`).  A malformed
///   frame (fewer pixels than declared) falls back to frame-derived
///   dimensions.
/// * `divisor` — the sampling rate (10).
/// * `cols`, `rows` — grid dimensions from `getColsAndRows`.
/// * `strip` — strip width in DOWNSAMPLED pixels (config `sampling.
///   border_strip`; default 2 -> full-resolution band of `strip * divisor`
///   pixels hugging the edge).
pub fn border_grid_colors(
    frame: &[u8],
    width: i32,
    height: i32,
    divisor: i32,
    cols: usize,
    rows: usize,
    strip: i32,
) -> Vec<Color> {
    let total = frame.len() / 3;
    let divisor = divisor.max(1) as usize;
    // div_ceil — matches the capture stage's downsampling exactly
    // (`ow = w.div_ceil(SAMPLING_RATE)` in `capture/mod.rs`).
    let mut ow = (width.max(1) as usize).div_ceil(divisor);
    let mut oh = (height.max(1) as usize).div_ceil(divisor);
    // Malformed-frame guard: if the declared dimensions need more pixels than
    // the frame actually contains, derive them from the byte count instead.
    if ow.saturating_mul(oh) > total {
        if oh > 0 && total / oh > 0 {
            ow = total / oh;
        } else {
            oh = 1;
            ow = total;
        }
    }
    if ow == 0 || oh == 0 || cols == 0 || rows == 0 {
        return vec![Color::Undefined; cols.saturating_mul(rows)];
    }

    // Integer block geometry (documented deviation; identical to the original
    // for divisible resolutions).
    let u = (ow / cols).max(1);
    let p = (oh / rows).max(1);
    let strip = (strip.max(1) as usize).min(ow.min(oh));

    let mut out: Vec<Color> = vec![
        Color::Rgb2 {
            red: 0,
            green: 0,
            blue: 0
        };
        cols * rows
    ];

    for t in 0..rows {
        for r in 0..cols {
            let top = t == 0;
            let bottom = t + 1 == rows;
            let left = r == 0;
            let right = r + 1 == cols;

            let cell = if top || bottom {
                // Top/bottom edge: horizontal span of the cell's block, narrow
                // vertical strip at the edge.
                let x0 = r * u;
                let x1 = ((r + 1) * u).min(ow);
                let y0 = if top { 0 } else { oh.saturating_sub(strip) };
                let y1 = y0 + strip;
                sample_avg(frame, ow, oh, x0, y0, x1, y1)
            } else if left || right {
                // Left/right edge: narrow horizontal strip, vertical span of
                // the cell's block.
                let y0 = t * p;
                let y1 = ((t + 1) * p).min(oh);
                let x0 = if left { 0 } else { ow.saturating_sub(strip) };
                let x1 = x0 + strip;
                sample_avg(frame, ow, oh, x0, y0, x1, y1)
            } else {
                // Interior: single block-centre pixel (original behaviour).
                let x = r * u + u / 2;
                let y = t * p + p / 2;
                read_triple(frame, ow, oh, x, y)
            };
            out[t * cols + r] = cell;
        }
    }

    // Portrait grids rotate 270° exactly like the original sampling functions.
    if (rows as f64) / (cols as f64) > 1.0 {
        rotate(&out, cols, rows, 270)
    } else {
        out
    }
}

/// Average the RGB triples in the rectangle `[x0,x1) x [y0,y1)` (clamped to
/// the frame).  No in-range pixel -> `Color::Undefined` (original throw
/// semantics).
fn sample_avg(
    frame: &[u8],
    ow: usize,
    oh: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> Color {
    let x0 = x0.min(ow);
    let x1 = x1.min(ow).max(x0);
    let y0 = y0.min(oh);
    let y1 = y1.min(oh).max(y0);
    let mut sr = 0i64;
    let mut sg = 0i64;
    let mut sb = 0i64;
    let mut n = 0i64;
    for y in y0..y1 {
        for x in x0..x1 {
            let b = (y * ow + x) * 3;
            if b + 2 < frame.len() {
                sr += frame[b] as i64;
                sg += frame[b + 1] as i64;
                sb += frame[b + 2] as i64;
                n += 1;
            }
        }
    }
    if n == 0 {
        return Color::Undefined;
    }
    Color::Rgb2 {
        red: (sr as f64 / n as f64).round() as i32,
        green: (sg as f64 / n as f64).round() as i32,
        blue: (sb as f64 / n as f64).round() as i32,
    }
}

/// Read one RGB triple; out-of-range -> `Color::Undefined`.
fn read_triple(frame: &[u8], ow: usize, oh: usize, x: usize, y: usize) -> Color {
    if x >= ow || y >= oh {
        return Color::Undefined;
    }
    let b = (y * ow + x) * 3;
    if b + 2 >= frame.len() {
        return Color::Undefined;
    }
    Color::Rgb2 {
        red: frame[b] as i32,
        green: frame[b + 1] as i32,
        blue: frame[b + 2] as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a `ow x oh` frame of RGB triples, all black unless `paint` says
    /// otherwise.
    fn frame(
        ow: usize,
        oh: usize,
        paint: impl Fn(usize, usize) -> Option<(u8, u8, u8)>,
    ) -> Vec<u8> {
        let mut v = vec![0u8; ow * oh * 3];
        for y in 0..oh {
            for x in 0..ow {
                if let Some((r, g, b)) = paint(x, y) {
                    let i = (y * ow + x) * 3;
                    v[i] = r;
                    v[i + 1] = g;
                    v[i + 2] = b;
                }
            }
        }
        v
    }

    #[test]
    fn top_border_uses_top_strip() {
        // 6x6 frame, divisor 1, 3x2 grid: every cell is on the top or bottom
        // row.  Top strip (row 0) is red, bottom strip (row 5) is blue.
        let f = frame(6, 6, |_x, y| {
            if y == 0 {
                Some((200, 0, 0))
            } else if y == 5 {
                Some((0, 0, 200))
            } else {
                None
            }
        });
        // width=6 height=6 divisor=1 -> ow=6 oh=6; u=2 p=3; strip=1.
        let out = border_grid_colors(&f, 6, 6, 1, 3, 2, 1);
        assert_eq!(out.len(), 6);
        // Top row cells (t=0): red strip.
        for (r, c) in out.iter().enumerate().take(3) {
            match c {
                Color::Rgb2 { red, .. } => assert_eq!(*red, 200, "top cell {r}"),
                _ => panic!("top cell {r} not Rgb2"),
            }
        }
        // Bottom row cells (t=1): blue strip.
        for (r, c) in out.iter().enumerate().skip(3) {
            match c {
                Color::Rgb2 { blue, .. } => assert_eq!(*blue, 200, "bottom cell {r}"),
                _ => panic!("bottom cell {r} not Rgb2"),
            }
        }
    }

    #[test]
    fn left_right_borders_use_side_strips() {
        // 6x6 frame, 3x3 grid: middle row cells are on the left/right column.
        // Left strip (col 0) green, right strip (col 5) magenta.
        let f = frame(6, 6, |x, y| {
            if x == 0 && (2..=3).contains(&y) {
                Some((0, 200, 0))
            } else if x == 5 && (2..=3).contains(&y) {
                Some((200, 0, 200))
            } else {
                None
            }
        });
        let out = border_grid_colors(&f, 6, 6, 1, 3, 3, 1);
        assert_eq!(out.len(), 9);
        // Cell (r=0, t=1) -> left strip -> green.
        match out[3] {
            Color::Rgb2 { green, .. } => assert_eq!(green, 200),
            _ => panic!("left cell"),
        }
        // Cell (r=2, t=1) -> right strip -> magenta.
        match out[5] {
            Color::Rgb2 { red, blue, .. } => {
                assert_eq!(red, 200);
                assert_eq!(blue, 200);
            }
            _ => panic!("right cell"),
        }
        // Interior cell (r=1, t=1) -> block centre (3,3) -> black (unpainted).
        match out[4] {
            Color::Rgb2 { red, green, blue } => {
                assert_eq!((red, green, blue), (0, 0, 0));
            }
            _ => panic!("interior cell"),
        }
    }

    #[test]
    fn strip_averages_reduces_noise() {
        // strip=1 over the 2-pixel top span: (200,0,0) and (100,0,0) -> (150,0,0).
        let f = frame(6, 6, |x, y| {
            if y == 0 && x == 0 {
                Some((200, 0, 0))
            } else if y == 0 && x == 1 {
                Some((100, 0, 0))
            } else {
                None
            }
        });
        let out = border_grid_colors(&f, 6, 6, 1, 3, 2, 1);
        match out[0] {
            Color::Rgb2 { red, .. } => assert_eq!(red, 150),
            _ => panic!("expected Rgb2"),
        }
    }

    #[test]
    fn out_of_range_is_undefined() {
        // Empty frame -> all cells Undefined.
        let f: Vec<u8> = vec![];
        let out = border_grid_colors(&f, 6, 6, 1, 2, 2, 1);
        assert_eq!(out.len(), 4);
        assert!(out.iter().all(|c| *c == Color::Undefined));
    }

    #[test]
    fn portrait_rotation_applied() {
        // 4x6 frame (portrait), divisor 1, cols=2 rows=3 -> rows/cols > 1 ->
        // rotate 270.  Verify against a manual rotation of the unrotated grid.
        let f = frame(4, 6, |_x, y| {
            // Top row red, bottom row blue, everything else black.
            if y == 0 {
                Some((255, 0, 0))
            } else if y == 5 {
                Some((0, 0, 255))
            } else {
                None
            }
        });
        let out = border_grid_colors(&f, 4, 6, 1, 2, 3, 1);
        assert_eq!(out.len(), 6);
        // Unrotated grid (cols=2, rows=3), row-major index t*2+r:
        //   t=0 (top):    r=0,1 -> red strip
        //   t=1 (middle): r=0 -> left strip (black), r=1 -> right strip (black)
        //   t=2 (bottom): r=0,1 -> blue strip
        // After rotate 270: out[(cols-1-o)*rows + n] = in[n*cols + o], s=rows=3
        //   out[(1-o)*3 + n] = in[n*2 + o]
        // in[0]=red, in[1]=red, in[4]=blue, in[5]=blue.
        // out[1*3+0]=out[3]=in[0]=red; out[1*3+1]=out[4]=in[1]=red;
        // out[0*3+2]=out[2]=in[2*2+0]=in[4]=blue; out[1*3+2]=out[5]=in[5]=blue.
        match out[3] {
            Color::Rgb2 { red, .. } => assert_eq!(red, 255),
            _ => panic!(),
        }
        match out[2] {
            Color::Rgb2 { blue, .. } => assert_eq!(blue, 255),
            _ => panic!(),
        }
        match out[5] {
            Color::Rgb2 { blue, .. } => assert_eq!(blue, 255),
            _ => panic!(),
        }
    }
}
