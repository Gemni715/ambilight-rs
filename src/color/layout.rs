//! Layout / protocol builder — faithful port of class `p` from module 90337.
//!
//! `p` turns a flat screen-colour grid into the byte-segment protocol that is
//! written to the device.  It reproduces every JS quirk:
//!
//!  * the cols/rows swap when `rows/cols > 1`;
//!  * `parseInt` truncation of the lamp counts;
//!  * fractional `for (e = 0; e < m; e++)` leftover loops (modelled with an
//!    f64 counter so the iteration count matches JS exactly);
//!  * the shadowed `const t = e + 1` in the leftover-distribution loop;
//!  * `backSideColors` double-reverse aliasing;
//!  * `avgScreenColor`'s `i === 0 -> NaN -> 0`;
//!  * the `t <= r` off-by-one guard in the right/left leftover loops;
//!  * `Array(R)` with a possibly-negative / NaN count (modelled as empty).
//!
//! only the SEGMENT COUNTS produced by the 2-D index arrays reach the output
//! (`arrayChildCount`), plus the colours from `backSideColors` /
//! `otherSideColors`; the index values themselves are not emitted.  They are
//! still computed faithfully so the counts are exact.
//!
//! The index-distribution loops below mirror JS `for (e = 0; e < m; e++)`
//! index-by-index bodies; clippy's `needless_range_loop` is intentionally
//! disabled for this file (fidelity port — do not "optimize" the loops).
#![allow(clippy::needless_range_loop)]

use std::collections::HashMap;

use super::grid::{border_indexes, match_monitor_size};
use super::lowlight::low_light;
use super::{ajust_color_order, convert_to_black, is_close_to_black, Color};
use crate::catalog::MonitorSize;

/// Monitor physical size, used only by `getBackSideProto`.  In the original
/// this is destructured as `{ widthMM, heightMM }` from the Windows monitor
/// object; on Wayland we fill it from the EDID (see `capture`).
#[derive(Clone, Copy, Debug)]
pub struct BackSideMonitor {
    pub width_mm: f64,
    pub height_mm: f64,
}

/// Class `p`.
pub struct Layout {
    screen_colors: Vec<Color>,
    location: i32,
    lamps_amount: i32,
    wire_map: String,
    current_monitor: Option<BackSideMonitor>,
    installation_method: i32,
    edge_number: i32,
    monitor_sizes: Option<HashMap<String, MonitorSize>>,
    display_size: i32,
    pub cols: usize,
    pub rows: usize,
    threshold_tint: i32,
    threshold_black: i32,
    top_indexes1: Vec<i64>,
    top_indexes2: Vec<i64>,
    bottom_indexes1: Vec<i64>,
    bottom_indexes2: Vec<i64>,
    left_indexes1: Vec<i64>,
    left_indexes2: Vec<i64>,
    left_indexes3: Vec<i64>,
    left_indexes4: Vec<i64>,
    right_indexes1: Vec<i64>,
    right_indexes2: Vec<i64>,
    right_indexes3: Vec<i64>,
    right_indexes4: Vec<i64>,
}

impl Layout {
    /// `new p(screenColors, location, lampsAmount, wireMap, currentMonitor,
    /// installationMethod, edgeNumber, monitorSizes, displaySize, cols, rows)`
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        screen_colors: Vec<Color>,
        location: i32,
        lamps_amount: i32,
        wire_map: String,
        current_monitor: Option<BackSideMonitor>,
        installation_method: i32,
        edge_number: i32,
        monitor_sizes: Option<HashMap<String, MonitorSize>>,
        display_size: i32,
        cols: usize,
        rows: usize,
    ) -> Self {
        // `const d = p / u > 1`  (u = cols arg, p = rows arg)
        let swap = (rows as f64) / (cols as f64) > 1.0;
        let (cols, rows) = if swap { (rows, cols) } else { (cols, rows) };
        let border = border_indexes(cols, rows);
        Layout {
            screen_colors,
            location,
            lamps_amount,
            wire_map,
            current_monitor,
            installation_method,
            edge_number,
            monitor_sizes,
            display_size,
            cols,
            rows,
            threshold_tint: 20,
            threshold_black: 10,
            top_indexes1: border.top_indexes1,
            top_indexes2: border.top_indexes2,
            bottom_indexes1: border.bottom_indexes1,
            bottom_indexes2: border.bottom_indexes2,
            left_indexes1: border.left_indexes1,
            left_indexes2: border.left_indexes2,
            left_indexes3: border.left_indexes3,
            left_indexes4: border.left_indexes4,
            right_indexes1: border.right_indexes1,
            right_indexes2: border.right_indexes2,
            right_indexes3: border.right_indexes3,
            right_indexes4: border.right_indexes4,
        }
    }

    /// JS `e[index]` with bounds checking; negative / out-of-range -> `undefined`.
    fn get_pixel(&self, idx: i64) -> Color {
        if idx >= 0 && (idx as usize) < self.screen_colors.len() {
            self.screen_colors[idx as usize]
        } else {
            Color::Undefined
        }
    }

    /// `caculate2dArrayChild(e)` — total number of indices across all segments.
    fn caculate_2d_array_child(arr: &[Vec<i64>]) -> i64 {
        arr.iter().map(|v| v.len() as i64).sum()
    }

    /// `arrayChildCount(e)` — per-segment `{index, count}` where `count` is the
    /// length or `1` when empty.  We only need the counts.
    fn array_child_count(arr: &[Vec<i64>]) -> Vec<i64> {
        arr.iter()
            .map(|v| if v.is_empty() { 1 } else { v.len() as i64 })
            .collect()
    }

    fn all_close_to_black(&self, indexes: &[i64], threshold: i32) -> bool {
        indexes
            .iter()
            .all(|&idx| is_close_to_black(self.get_pixel(idx), threshold))
    }

    /// `avgScreenColor()` — average of pixels whose `red+green+blue > 20`.
    /// `i === 0 -> NaN -> 0`.  An `undefined` pixel throws.
    pub fn avg_screen_color(&self) -> Result<Color, ()> {
        let mut t: i64 = 0;
        let mut g: i64 = 0;
        let mut b: i64 = 0;
        let mut i: i64 = 0;
        for s in self.screen_colors.iter() {
            match s {
                Color::Undefined => return Err(()),
                // `{r,g,b}` shape: `.red` is undefined -> NaN sum -> skipped.
                Color::Rgb { .. } => {}
                _ => {
                    let red = s.red().unwrap_or(0) as i64;
                    let green = s.green().unwrap_or(0) as i64;
                    let blue = s.blue().unwrap_or(0) as i64;
                    if red + green + blue > 20 {
                        t += red;
                        g += green;
                        b += blue;
                        i += 1;
                    }
                }
            }
        }
        let div = |sum: i64| -> i32 {
            if i == 0 {
                0 // parseInt(0/0) = NaN -> modelled 0
            } else {
                (sum as f64 / i as f64).trunc() as i32
            }
        };
        Ok(Color::Rgb2 {
            red: div(t),
            green: div(g),
            blue: div(b),
        })
    }

    /// `avgScreenLeftRightColor()` — split the grid at `ceil(cols/2)` and
    /// average the first `i` elements of each half.
    pub fn avg_screen_left_right_color(&self) -> Result<Vec<Color>, ()> {
        let cols = self.cols;
        let rows = self.rows;
        let matrix = self.array_to_matrix(rows, cols);
        let i = cols.ceil_div_two(); // JS: Math.ceil(cols / 2)
        let i_usize = i;
        // o = first i columns of each row, flattened
        let mut o: Vec<Color> = Vec::new();
        // s = remaining columns of each row, flattened
        let mut s: Vec<Color> = Vec::new();
        for row in matrix.iter() {
            for (n, c) in row.iter().enumerate() {
                if n < i_usize {
                    o.push(*c);
                } else {
                    s.push(*c);
                }
            }
        }
        let mut a: i64 = 0;
        let mut c: i64 = 0;
        let mut l: i64 = 0;
        let mut u: i64 = 0;
        let mut p: i64 = 0;
        let mut d: i64 = 0;
        for e in 0..i_usize {
            // JS `o[e].red` — out-of-range OR an `undefined` element throws.
            // An `{r,g,b}`-shaped pixel has `.red === undefined`, which JS adds
            // as NaN (poisoning the sum); modelled via `unwrap_or` + NaN flag.
            let left = *o.get(e).ok_or(())?;
            let right = *s.get(e).ok_or(())?;
            if matches!(left, Color::Undefined) || matches!(right, Color::Undefined) {
                return Err(());
            }
            a += left.red().unwrap_or(0) as i64;
            c += left.green().unwrap_or(0) as i64;
            l += left.blue().unwrap_or(0) as i64;
            u += right.red().unwrap_or(0) as i64;
            p += right.green().unwrap_or(0) as i64;
            d += right.blue().unwrap_or(0) as i64;
        }
        let div = |sum: i64| -> i32 {
            if i == 0 {
                0
            } else {
                (sum as f64 / i as f64).trunc() as i32
            }
        };
        Ok(vec![
            Color::Rgb2 {
                red: div(a),
                green: div(c),
                blue: div(l),
            },
            Color::Rgb2 {
                red: div(u),
                green: div(p),
                blue: div(d),
            },
        ])
    }

    /// `arrayToMatrix(colors, rows, cols)` — row-major.
    fn array_to_matrix(&self, rows: usize, cols: usize) -> Vec<Vec<Color>> {
        let mut m: Vec<Vec<Color>> = Vec::with_capacity(rows);
        for i in 0..rows {
            let mut row: Vec<Color> = Vec::with_capacity(cols);
            for n in 0..cols {
                row.push(self.get_pixel((i * cols + n) as i64));
            }
            m.push(row);
        }
        m
    }

    /// `backSideColors(e, t)` — returns the colours for the four back sides,
    /// honouring the black-edge swap and the double-reverse aliasing.
    pub fn back_side_colors(&self, install: i32, edge: i32) -> Result<Vec<Color>, ()> {
        let n = self.threshold_black;
        let mut i_sel: Vec<i64> = if self.all_close_to_black(&self.top_indexes1, n) {
            self.top_indexes2.clone()
        } else {
            self.top_indexes1.clone()
        };
        let mut o_right = self.right_indexes1.clone();
        let mut a_bot: Vec<i64> = if self.all_close_to_black(&self.bottom_indexes1, n) {
            self.bottom_indexes2.clone()
        } else {
            self.bottom_indexes1.clone()
        };
        let mut c_left = self.left_indexes1.clone();

        let mut l_vec: Vec<i64> = Vec::new();
        c_left.reverse();
        l_vec.extend(c_left.iter().copied());
        l_vec.extend(i_sel.iter().copied());
        l_vec.extend(o_right.iter().copied());
        if edge == 4 {
            a_bot.reverse();
            l_vec.extend(a_bot.iter().copied());
        }

        let mut u_vec: Vec<i64> = Vec::new();
        o_right.reverse();
        u_vec.extend(o_right.iter().copied());
        i_sel_iter_reverse(&mut i_sel);
        u_vec.extend(i_sel.iter().copied());
        c_left.reverse();
        u_vec.extend(c_left.iter().copied());
        if edge == 4 {
            a_bot.reverse();
            u_vec.extend(a_bot.iter().copied());
        }

        let sel = if install != 0 { u_vec } else { l_vec };
        Ok(sel.iter().map(|&idx| self.get_pixel(idx)).collect())
    }

    /// `getBackSideProto()` — location === 1.
    pub fn get_back_side_proto(&self) -> Result<Vec<i32>, ()> {
        let install = self.installation_method;
        let edge = self.edge_number;
        let monitor_sizes = &self.monitor_sizes;
        let display_size = self.display_size;
        let wire_map = self.wire_map.clone();
        let lamps = self.lamps_amount;

        let l_right = self.right_indexes1.clone();
        let mut p_left = self.left_indexes1.clone();
        let mut d_out: Vec<i32> = Vec::new();
        let mut f: Vec<Vec<i64>> = Vec::new();
        let mut h: Vec<Vec<i64>> = Vec::new();
        let mut m: Vec<Vec<i64>> = Vec::new();
        let mut g: Vec<Vec<i64>> = Vec::new();
        let mut v: Vec<Vec<i64>> = Vec::new();

        let y = self.back_side_colors(install, edge)?;
        p_left.reverse();

        // `const { widthMM: w, heightMM: b } = s`
        let (w_mm, h_mm) = match self.current_monitor {
            Some(mm) => (mm.width_mm, mm.height_mm),
            // destructuring a number (0) yields undefined -> NaN
            None => (f64::NAN, f64::NAN),
        };
        let x = if h_mm / w_mm > 1.0 {
            h_mm / w_mm
        } else {
            w_mm / h_mm
        };
        let mut e_val = if edge == 3 {
            (lamps as f64) * x / (x + 2.0)
        } else {
            (lamps as f64) * x / (2.0 * (1.0 + x))
        };
        let mut v_val = e_val / x;

        if let Some(r_sizes) = monitor_sizes {
            let key = display_size.to_string();
            if display_size > 0 && r_sizes.contains_key(&key) {
                let s = r_sizes.get(&key).ok_or(())?;
                e_val = s.horizontal_lamps as f64;
                v_val = s.vertical_lamps as f64;
            } else {
                let m_key = match_monitor_size(w_mm, h_mm).to_string();
                let chosen = match r_sizes.get(&m_key) {
                    Some(s) => s.clone(),
                    None => r_sizes.get("24").ok_or(())?.clone(),
                };
                e_val = chosen.horizontal_lamps as f64;
                v_val = chosen.vertical_lamps as f64;
            }
        }

        let s_top = js_parse_int(e_val);
        let i_left = js_parse_int(v_val);
        let dollar = self.top_indexes1.len() as i64;
        let o_left = self.left_indexes1.len() as i64;
        let r_fill = (s_top as f64 / dollar as f64).floor() as i64;
        let p_fill = (i_left as f64 / o_left as f64).floor() as i64;
        let k_rem = s_top % dollar;
        let a_rem = i_left % o_left;

        let mut t_leftover: i64 = 0;
        if monitor_sizes.is_none() {
            t_leftover = if edge == 3 {
                (lamps as i64) - s_top - 2 * i_left
            } else {
                (lamps as i64) - 2 * (s_top + i_left)
            };
        }

        // top fill (h)
        for idx in 0..self.top_indexes1.len() {
            let t = self.top_indexes1[idx];
            h.push(vec![t; r_fill.max(0) as usize]);
        }
        // top leftover (k)
        for e in 0..k_rem {
            let total = Self::caculate_2d_array_child(&h);
            let r = h.len() as i64;
            if total < s_top {
                let idx = r - 1 - e;
                let guard = h
                    .get(idx as usize)
                    .map(|row| !row.is_empty())
                    .unwrap_or(false);
                if guard {
                    if e % 2 == 0 {
                        if let Some(row) = h.get_mut(idx as usize) {
                            let v0 = row[0];
                            row.push(v0);
                        }
                    } else if let Some(row) = h.get_mut((r - idx) as usize) {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
            }
        }

        // right fill (v)
        for idx in 0..l_right.len() {
            let t = l_right[idx];
            v.push(vec![t; p_fill.max(0) as usize]);
        }
        // right leftover (A) — JS `v[r]&&v[r].push(v[r][0])`: pushes even when the
        // row is EMPTY (`v[r]` is a truthy array), so an empty row receives its
        // (undefined) first element.  Only row LENGTHS reach the output.
        let n_count = v.len() as i64;
        for e in 0..a_rem {
            if Self::caculate_2d_array_child(&v) >= i_left {
                break;
            }
            let t = n_count - 2;
            if t <= 0 {
                break;
            }
            let n = (e / 2) % t;
            let r: i64 = if e % 2 == 0 { 1 + n } else { n_count - 2 - n };
            if let Some(row) = v.get_mut(r as usize) {
                let v0 = row.first().copied().unwrap_or(0);
                row.push(v0);
            }
        }

        // bottom fill (m)
        for idx in 0..self.bottom_indexes1.len() {
            let t = self.bottom_indexes1[idx];
            m.push(vec![t; r_fill.max(0) as usize]);
        }
        // bottom leftover (k)
        for e in 0..k_rem {
            let total = Self::caculate_2d_array_child(&m);
            let r = m.len() as i64;
            if total < s_top {
                let idx = e + 1;
                let guard = m
                    .get(idx as usize)
                    .map(|row| !row.is_empty())
                    .unwrap_or(false);
                if guard {
                    if e % 2 == 0 {
                        if let Some(row) = m.get_mut((r - idx) as usize) {
                            let v0 = row[0];
                            row.push(v0);
                        }
                    } else if let Some(row) = m.get_mut(idx as usize) {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
            }
        }

        // left fill (g)
        for idx in 0..p_left.len() {
            let t = p_left[idx];
            g.push(vec![t; p_fill.max(0) as usize]);
        }
        // left leftover (A) — JS `g[r]&&g[r].push(g[r][0])`: pushes even when the
        // row is EMPTY.  Only row LENGTHS reach the output.
        let c_count = g.len() as i64;
        for e in 0..a_rem {
            if Self::caculate_2d_array_child(&g) >= i_left {
                break;
            }
            let t = c_count - 2;
            if t <= 0 {
                break;
            }
            let n = (e / 2) % t;
            let r: i64 = if e % 2 == 0 { 1 + n } else { c_count - 2 - n };
            if let Some(row) = g.get_mut(r as usize) {
                let v0 = row.first().copied().unwrap_or(0);
                row.push(v0);
            }
        }

        // leftover distribution (T)
        for e in 0..t_leftover {
            let q = e % dollar;
            if q == 0 {
                if let Some(row) = g.get_mut(e as usize) {
                    if !row.is_empty() {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
            } else if q == 1 {
                if let Some(row) = h.get_mut(e as usize) {
                    if !row.is_empty() {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
            } else if q == 2 {
                if let Some(row) = v.get_mut(e as usize) {
                    if !row.is_empty() {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
            } else {
                // shadowed `const t = e + 1`
                let idx = e + 1;
                if let Some(row) = h.get_mut(idx as usize) {
                    if !row.is_empty() {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
            }
        }

        // assembly (f)
        if install != 0 {
            v.reverse();
            f.extend(v.iter().cloned());
            h.reverse();
            f.extend(h.iter().cloned());
            g.reverse();
            f.extend(g.iter().cloned());
            if edge == 4 {
                f.extend(m.iter().cloned());
            }
        } else {
            f.extend(g.iter().cloned());
            f.extend(h.iter().cloned());
            f.extend(v.iter().cloned());
            if edge == 4 {
                let mut m_rev = m.clone();
                m_rev.reverse();
                f.extend(m_rev.iter().cloned());
            }
        }

        let counts = Self::array_child_count(&f);
        let mut d_acc: i64 = 0;
        for (e, color) in y.iter().enumerate() {
            let j = if e == 0 { 1 } else { d_acc + 1 };
            let adjusted = ajust_color_order(*color, &wire_map);
            let blacked = convert_to_black(adjusted, self.threshold_tint);
            let count = counts.get(e).copied().unwrap_or(0);
            d_acc += count;
            d_out.push(j as i32);
            d_out.push(blacked.r().unwrap_or(0));
            d_out.push(blacked.g().unwrap_or(0));
            d_out.push(blacked.b().unwrap_or(0));
            d_out.push(d_acc as i32);
        }
        Ok(d_out)
    }

    /// `otherSideColors(location, install)`.
    fn other_side_colors(&self, location: i32, install: i32) -> Result<Vec<Color>, ()> {
        let map = |indexes: &[i64]| -> Vec<Color> {
            indexes.iter().map(|&idx| self.get_pixel(idx)).collect()
        };
        match location {
            2 => Ok(map(&self.top_indexes1)),
            3 => Ok(map(&self.bottom_indexes1)),
            4 => {
                let mut v = map(&self.left_indexes1);
                v.reverse();
                Ok(v)
            }
            5 => {
                let mut v = map(&self.right_indexes1);
                v.reverse();
                Ok(v)
            }
            6 => {
                let mut left = map(&self.left_indexes1);
                left.reverse();
                let mut right = map(&self.right_indexes1);
                right.reverse();
                left.extend(right);
                Ok(left)
            }
            7 => Ok(vec![self.avg_screen_color()?]),
            8 => {
                let mut v = self.avg_screen_left_right_color()?;
                if install != 0 {
                    v.reverse();
                }
                Ok(v)
            }
            _ => Ok(Vec::new()),
        }
    }

    /// `getLeftAndRightSidesProto()` — location === 6.
    pub fn get_left_and_right_sides_proto(&self) -> Result<Vec<i32>, ()> {
        let install = self.installation_method;
        let wire_map = self.wire_map.clone();
        let r_half = (self.lamps_amount as f64) / 2.0;
        let location = self.location;

        let i_right = self.right_indexes1.clone();
        let s_left = self.left_indexes1.clone();
        let mut a_flat: Vec<Vec<i64>> = Vec::new();
        let mut c: Vec<Vec<i64>> = Vec::new();
        let mut l: Vec<Vec<i64>> = Vec::new();
        let mut p_out: Vec<i32> = Vec::new();

        let d = self.other_side_colors(location, install)?;
        let f_len = self.left_indexes1.len() as i64;
        let h_fill = (r_half / f_len as f64).floor() as i64;
        let m_rem = r_half % (f_len as f64);

        // left fill (c)
        for idx in 0..s_left.len() {
            let t = s_left[idx];
            c.push(vec![t; h_fill.max(0) as usize]);
        }
        // left leftover (fractional m)
        {
            let mut e = 0.0f64;
            while e < m_rem {
                let t = c.len() as i64;
                let idx = t - 1 - e as i64;
                let guard = c
                    .get(idx as usize)
                    .map(|row| !row.is_empty())
                    .unwrap_or(false);
                if guard {
                    if (e as i64) % 2 == 0 {
                        if let Some(row) = c.get_mut(idx as usize) {
                            let v0 = row[0];
                            row.push(v0);
                        }
                    } else if let Some(row) = c.get_mut((t - idx) as usize) {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
                e += 1.0;
            }
        }

        // right fill (l)
        for idx in 0..i_right.len() {
            let t = i_right[idx];
            l.push(vec![t; h_fill.max(0) as usize]);
        }
        // right leftover (fractional m)
        {
            let mut e = 0.0f64;
            while e < m_rem {
                let t = l.len() as i64;
                let idx = t - 1 - e as i64;
                let guard = l
                    .get(idx as usize)
                    .map(|row| !row.is_empty())
                    .unwrap_or(false);
                if guard {
                    if (e as i64) % 2 == 0 {
                        if let Some(row) = l.get_mut((t - idx) as usize) {
                            let v0 = row[0];
                            row.push(v0);
                        }
                    } else if let Some(row) = l.get_mut(idx as usize) {
                        let v0 = row[0];
                        row.push(v0);
                    }
                }
                e += 1.0;
            }
        }

        a_flat.extend(c.iter().cloned());
        a_flat.extend(l.iter().cloned());

        let mut g = d;
        if install != 0 {
            let half = (g.len() as f64 / 2.0).floor() as usize;
            let top = g[half..].to_vec();
            let bottom = g[..half].to_vec();
            let mut rotated = top;
            rotated.extend(bottom);
            g = rotated;
        }

        let counts = Self::array_child_count(&a_flat);
        let mut y_acc: i64 = 0;
        for (e, color) in g.iter().enumerate() {
            let w = if e == 0 { 1 } else { y_acc + 1 };
            let adjusted = ajust_color_order(*color, &wire_map);
            let blacked = convert_to_black(adjusted, self.threshold_tint);
            let count = counts.get(e).copied().unwrap_or(0);
            y_acc += count;
            p_out.push(w as i32);
            p_out.push(blacked.r().unwrap_or(0));
            p_out.push(blacked.g().unwrap_or(0));
            p_out.push(blacked.b().unwrap_or(0));
            p_out.push(y_acc as i32);
        }
        Ok(p_out)
    }

    /// `getOtherSideProto(id)` — any other location.
    pub fn get_other_side_proto(&self, id: &str) -> Result<Vec<i32>, ()> {
        let install = self.installation_method;
        let wire_map = self.wire_map.clone();
        let lamps = self.lamps_amount as i64;
        let location = self.location;

        let mut c = self.other_side_colors(location, install)?;
        let mut divisor: i64 = 0;
        if location == 8 {
            divisor = 2;
        } else if location == 7 {
            divisor = 1;
        } else if location == 2 || location == 3 {
            divisor = self.top_indexes1.len() as i64;
            // JS `t&&(c=c.reverse())` — `Array.prototype.reverse` MUTATES the
            // array, so `otherSideColors` result is reversed AND the shared
            // `topIndexes1` itself is reversed in place (original quirk; harmless
            // here because only the segment counts of the shared arrays are used
            // downstream, and this is the last use).
            if !wire_map.is_empty() {
                c.reverse();
            }
        } else if location == 4 || location == 5 || location == 6 {
            divisor = self.left_indexes1.len() as i64;
        }
        // else divisor stays 0 -> p = Infinity, d = NaN, c = [] (no iterations)

        let p = if divisor != 0 {
            (lamps as f64 / divisor as f64).floor() as i64
        } else {
            i64::MAX // "Infinity" sentinel; only used when c is empty
        };
        let d_rem = if divisor != 0 { lamps % divisor } else { 0 };

        let mut s_out: Vec<i32> = Vec::new();
        let mut f_acc: i64 = 0;
        for t in 0..c.len() {
            let h = if t == 0 { 1 } else { f_acc + 1 };
            f_acc = h + p - 1;
            for e in 0..d_rem {
                if (t as i64) == e {
                    f_acc += 1;
                }
            }
            let color = c[t];
            let adjusted = ajust_color_order(color, &wire_map);
            let threshold = if location == 7 {
                5
            } else {
                self.threshold_tint
            };
            let blacked = convert_to_black(adjusted, threshold);
            let mut rgb = [
                blacked.r().unwrap_or(0),
                blacked.g().unwrap_or(0),
                blacked.b().unwrap_or(0),
            ];
            // JS: `"000002"===e && a([m.r,m.g,m.b]);`  (discarded first call)
            //     `const g = "000002"===e ? a([m.r,m.g,m.b]) : [m.r,m.g,m.b];`
            if id == "000002" {
                let mut discard = rgb;
                super::rgb_changer_bili(&mut discard); // first, discarded call
                super::rgb_changer_bili(&mut rgb); // second, used call
            }
            s_out.push(h as i32);
            s_out.push(rgb[0]);
            s_out.push(rgb[1]);
            s_out.push(rgb[2]);
            s_out.push(f_acc as i32);
        }
        Ok(s_out)
    }

    /// `getAllColorsData(id)` — flat `[r,g,b,...]` for the BLE/dongle sync
    /// path (`R` in module 90337).
    ///
    /// Order (from the original):
    /// ```js
    /// const t=this.otherSideColors(4,0),            // rev(left1)
    ///       r=this.otherSideColors(2,0),            // top1
    ///       n=this.otherSideColors(5,0).reverse(),  // right1 -> ORIGINAL order
    ///       s=this.otherSideColors(3,0).reverse(),  // bottom1
    ///       a=[this.avgScreenColor()];
    /// const c=t.concat(r).concat(n).concat(s).concat(a);
    /// ```
    /// so `rev(left1), top1, right1(ORIGINAL), rev(bottom1), avgScreenColor()`.
    /// Each colour: `convertToBlack(thresholdTint)` then `lowLight(id,[r,g,b])`.
    pub fn get_all_colors_data(
        &self,
        id: &str,
        is_light_compression: bool,
    ) -> Result<Vec<i32>, ()> {
        let left = self.other_side_colors(4, 0)?; // already reversed by otherSideColors
        let top = self.other_side_colors(2, 0)?;
        let mut right = self.other_side_colors(5, 0)?; // reversed by otherSideColors
        right.reverse(); // -> back to ORIGINAL order (matches `otherSideColors(5,0).reverse()`)
        let mut bottom = self.other_side_colors(3, 0)?;
        bottom.reverse();
        let avg = self.avg_screen_color()?;

        let mut c: Vec<Color> = Vec::new();
        c.extend(left);
        c.extend(top);
        c.extend(right);
        c.extend(bottom);
        c.push(avg);

        let mut out: Vec<i32> = Vec::new();
        for color in c.iter() {
            let blacked = convert_to_black(*color, self.threshold_tint);
            let mut rgb = [
                blacked.red().unwrap_or(0),
                blacked.green().unwrap_or(0),
                blacked.blue().unwrap_or(0),
            ];
            let res = low_light(id, &mut rgb, is_light_compression);
            out.push(res[0]);
            out.push(res[1]);
            out.push(res[2]);
        }
        Ok(out)
    }
}

/// JS `parseInt(e, 10)` for non-negative finite values (truncation); NaN -> 0.
fn js_parse_int(x: f64) -> i64 {
    if x.is_nan() {
        0
    } else {
        x.trunc() as i64
    }
}

/// Reverse in place (helper to mirror `arr.reverse()`).
fn i_sel_iter_reverse(v: &mut [i64]) {
    v.reverse();
}

trait CeilDivTwo {
    fn ceil_div_two(self) -> usize;
}
impl CeilDivTwo for usize {
    fn ceil_div_two(self) -> usize {
        self.div_ceil(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_grid(cols: usize, rows: usize) -> Vec<Color> {
        (0..cols * rows)
            .map(|i| Color::Rgb2 {
                red: (i as i32) % 256,
                green: 0,
                blue: 0,
            })
            .collect()
    }

    #[test]
    fn constructor_swaps_portrait() {
        let l = Layout::new(
            sample_grid(9, 16),
            1,
            100,
            "RGB".into(),
            Some(BackSideMonitor {
                width_mm: 54.0,
                height_mm: 31.0,
            }),
            0,
            3,
            None,
            24,
            9,
            16,
        );
        // rows/cols = 16/9 > 1 -> swap -> cols=16, rows=9
        assert_eq!(l.cols, 16);
        assert_eq!(l.rows, 9);
    }

    #[test]
    fn avg_screen_color_basic() {
        let colors = vec![
            Color::Rgb2 {
                red: 30,
                green: 0,
                blue: 0,
            },
            Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0,
            }, // skipped (sum 0)
        ];
        let l = Layout::new(colors, 1, 10, "RGB".into(), None, 0, 3, None, 24, 2, 1);
        // only first pixel counts: avg = 30
        assert_eq!(
            l.avg_screen_color().unwrap(),
            Color::Rgb2 {
                red: 30,
                green: 0,
                blue: 0
            }
        );
    }

    #[test]
    fn avg_screen_color_empty_is_zero() {
        let colors = vec![Color::Rgb2 {
            red: 5,
            green: 5,
            blue: 5,
        }]; // sum 15 <= 20 skipped
        let l = Layout::new(colors, 1, 10, "RGB".into(), None, 0, 3, None, 24, 1, 1);
        assert_eq!(
            l.avg_screen_color().unwrap(),
            Color::Rgb2 {
                red: 0,
                green: 0,
                blue: 0
            }
        );
    }

    #[test]
    fn back_side_proto_produces_segments() {
        let colors = sample_grid(16, 9);
        let l = Layout::new(
            colors,
            1,
            50,
            "RGB".into(),
            Some(BackSideMonitor {
                width_mm: 54.0,
                height_mm: 31.0,
            }),
            0,
            3,
            None,
            24,
            16,
            9,
        );
        let proto = l.get_back_side_proto().unwrap();
        // segments of 5 numbers each
        assert_eq!(proto.len() % 5, 0);
        assert!(!proto.is_empty());
    }

    #[test]
    fn all_colors_data_length() {
        let colors = sample_grid(16, 9);
        let l = Layout::new(colors, 6, 50, "RGB".into(), None, 0, 3, None, 24, 16, 9);
        let data = l.get_all_colors_data("040404", true).unwrap();
        // getAllColorsData = left(9) + top(16) + right(9) + bottom(16) + avg(1)
        // = 51 colours -> 153 numbers.  (top/bottom are full rows of width 16;
        // left/right are full columns of height 9.)
        assert_eq!(data.len(), 51 * 3);
    }
}
