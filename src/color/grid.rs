//! Grid geometry — faithful port of modules 2930 (aspect/border) and the
//! `getColsAndRows` part of 54790.
//!
//! ```js
//! // 2930
//! matchMonitorSize(e,t){const r=Math.sqrt(Math.pow(e,2)+Math.pow(t,2)),n=Math.floor(r/25.4);
//!   let i=24;return n>=23&&n<=25?i=24:n>=26&&n<=30?i=27:n>=31&&n<=32?i=32:n>=33?i=34:n>=42&&(i=42),i}
//! displaySize(e,t){const r=Math.sqrt(Math.pow(e,2)+Math.pow(t,2))/25.4;return Math.round(r)}
//! borderIndexes(e,t){ ... 12 index vectors ... }
//! getAspectRatio(e,t){switch(Math.floor(e/t*10)/10){ ... first match wins ... }}
//! // 54790
//! getColsAndRows(e,t,r,i){ ... }
//! ```
//!
//! Border indexes are stored as `i64` because the JS code can produce
//! negative indices (e.g. `bottomIndexes2` when rows < 2 starts at
//! `cols*(rows-2)`, and `rightIndexes4` row 0 is `e-4` which is negative for
//! cols < 4).  JS array access with a negative/out-of-range index yields
//! `undefined`; `crate::color::get_pixel`-style bounds-checked access models
//! that (see `layout.rs`).
//!
//! `getAspectRatio` NOTE: duplicate case values (`1.5` and `1.6` appear
//! twice) — the FIRST case wins in a JS switch, so `1.5 -> 8x5` and
//! `1.6 -> 8x5`; the later `6x4`/`10x6` arms are unreachable.

/// Monitor aspect ratio -> grid size (module 2930 `getAspectRatio`).
/// `w`/`h` are the aspect source dimensions (pixel width/height in this port;
/// the original uses `monitor.aspectRatio.aspectWidth/Height` from the Windows
/// native layer — documented deviation, same numeric result for real
/// monitors).
pub fn get_aspect_ratio(w: f64, h: f64) -> (usize, usize) {
    let x = (w / h * 10.0).floor() / 10.0;
    // Case values computed exactly like the JS `Math.floor(...)/10` literals:
    //   16/9*10 -> 1.7 ; 5.625 -> 0.5 ; 16 -> 1.6 ; 6.25 -> 0.6 ;
    //   1512/982*10 -> 1.5 ; 4/3*10 -> 1.3 ; 15 -> 1.5 (dup) ;
    //   12.5 -> 1.2 ; 5/3*10 -> 1.6 (dup) ; 21/9*10 -> 2.3 ; 32/9*10 -> 3.5
    match x {
        1.7 => (16, 9),
        0.5 => (9, 16),
        1.6 => (8, 5), // first 1.6 wins (8x5, realCols 16 realRows 10)
        0.6 => (5, 8),
        1.5 => (8, 5), // first 1.5 wins (1512x982 variant)
        1.3 => (4, 3),
        // 1.5 dup (6x4) unreachable
        1.2 => (10, 8),
        // 1.6 dup (10x6) unreachable
        2.3 => (16, 9),
        3.5 => (16, 9),
        _ => (6, 4),
    }
}

/// `matchMonitorSize(widthMM, heightMM)` (module 2930).
pub fn match_monitor_size(width_mm: f64, height_mm: f64) -> i32 {
    let r = (width_mm * width_mm + height_mm * height_mm).sqrt();
    let n = (r / 25.4).floor() as i64;
    if (23..=25).contains(&n) {
        return 24;
    }
    if (26..=30).contains(&n) {
        return 27;
    }
    if (31..=32).contains(&n) {
        return 32;
    }
    if n >= 33 {
        return 34;
    }
    24
}

/// `displaySize(width, height)` (module 2930) — inches, rounded.
pub fn display_size(w: f64, h: f64) -> i32 {
    let r = (w * w + h * h).sqrt() / 25.4;
    r.round() as i32
}

/// The 12 border index vectors (module 2930 `borderIndexes`).
#[derive(Clone, Debug, Default)]
pub struct BorderIndexes {
    pub top_indexes1: Vec<i64>,
    pub top_indexes2: Vec<i64>,
    pub bottom_indexes1: Vec<i64>,
    pub bottom_indexes2: Vec<i64>,
    pub left_indexes1: Vec<i64>,
    pub left_indexes2: Vec<i64>,
    pub left_indexes3: Vec<i64>,
    pub left_indexes4: Vec<i64>,
    pub right_indexes1: Vec<i64>,
    pub right_indexes2: Vec<i64>,
    pub right_indexes3: Vec<i64>,
    pub right_indexes4: Vec<i64>,
}

/// `borderIndexes(cols, rows)` — exact index arithmetic of the original:
///
/// ```js
/// for(let t=0;t<e;t++)r.push(t);                                  // top1
/// for(let r=e*(t-(t-1));r<e*(t-(t-2));r++)n.push(r);              // top2
/// for(let r=e*(t-1);r<e*t;r++)i.push(r);                          // bottom1
/// for(let r=e*(t-2);r<e*(t-1);r++)o.push(r);                      // bottom2
/// for(let r=0;r<t;r++)s.push(r*e),a.push(r*e+1),c.push(r*e+2),l.push(r*e+3);       // left1..4
/// for(let r=0;r<t;r++)u.push(r*e+(e-1)),p.push(r*e+(e-2)),d.push(r*e+(e-3)),f.push(r*e+(e-4)); // right1..4
/// ```
pub fn border_indexes(cols: usize, rows: usize) -> BorderIndexes {
    let e = cols as i64;
    let t = rows as i64;
    let mut top1 = Vec::new();
    for x in 0..cols {
        top1.push(x as i64);
    }
    let mut top2 = Vec::new();
    let mut r = e * (t - (t - 1));
    let end = e * (t - (t - 2));
    while r < end {
        top2.push(r);
        r += 1;
    }
    let mut bottom1 = Vec::new();
    let mut r = e * (t - 1);
    let end = e * t;
    while r < end {
        bottom1.push(r);
        r += 1;
    }
    let mut bottom2 = Vec::new();
    let mut r = e * (t - 2);
    let end = e * (t - 1);
    while r < end {
        bottom2.push(r);
        r += 1;
    }
    let mut left1 = Vec::new();
    let mut left2 = Vec::new();
    let mut left3 = Vec::new();
    let mut left4 = Vec::new();
    let mut right1 = Vec::new();
    let mut right2 = Vec::new();
    let mut right3 = Vec::new();
    let mut right4 = Vec::new();
    for x in 0..rows {
        let base = x as i64 * e;
        left1.push(base);
        left2.push(base + 1);
        left3.push(base + 2);
        left4.push(base + 3);
        right1.push(base + (e - 1));
        right2.push(base + (e - 2));
        right3.push(base + (e - 3));
        right4.push(base + (e - 4));
    }
    BorderIndexes {
        top_indexes1: top1,
        top_indexes2: top2,
        bottom_indexes1: bottom1,
        bottom_indexes2: bottom2,
        left_indexes1: left1,
        left_indexes2: left2,
        left_indexes3: left3,
        left_indexes4: left4,
        right_indexes1: right1,
        right_indexes2: right2,
        right_indexes3: right3,
        right_indexes4: right4,
    }
}

/// Result of `getColsAndRows`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColsRows {
    pub cols: usize,
    pub rows: usize,
}

/// Minimal monitor info needed by the grid logic.
#[derive(Debug, Clone, Copy)]
pub struct MonitorAspect {
    /// Aspect source width (`monitor.aspectRatio.aspectWidth` in the original;
    /// pixel width in this port — documented deviation).
    pub aspect_width: f64,
    /// Aspect source height.
    pub aspect_height: f64,
}

/// `getColsAndRows(id, lampsAmount, monitor, productType)` — module 54790.
///
/// ```js
/// l=(e,t,r,i)=>{
///   const o="000100"===e||"000101"===e||"000102"===e||"000103"===e||"001c00"===e,
///   {cols:s,rows:a}=n(r.aspectRatio.aspectWidth,r.aspectRatio.aspectHeight);
///   return 8===e.length||"888888"===e||"000608"===e?{cols:s,rows:a}
///     :"001102"===e?{cols:16,rows:9}
///     :o?{cols:6,rows:5}
///     :t>=2*(s+a)?{cols:s,rows:a}
///     :t<2*(s+a)&&t>=22?{cols:6,rows:5}
///     :"keyboard"===i?{cols:21,rows:6}
///     :{cols:3,rows:2}
/// }
/// ```
/// The aspect ratio is ALWAYS computed first (side effect order preserved:
/// the destructuring runs before any branch).
pub fn get_cols_and_rows(
    id: &str,
    lamps_amount: i32,
    monitor: &MonitorAspect,
    product_type: &str,
) -> ColsRows {
    let special =
        id == "000100" || id == "000101" || id == "000102" || id == "000103" || id == "001c00";
    let (cols, rows) = get_aspect_ratio(monitor.aspect_width, monitor.aspect_height);
    // `8===e.length` uses UTF-16 length in JS; ids are ASCII hex here.
    if id.len() == 8 || id == "888888" || id == "000608" {
        ColsRows { cols, rows }
    } else if id == "001102" {
        ColsRows { cols: 16, rows: 9 }
    } else if special {
        ColsRows { cols: 6, rows: 5 }
    } else if (lamps_amount as f64) >= 2.0 * (cols as f64 + rows as f64) {
        ColsRows { cols, rows }
    } else if (lamps_amount as f64) < 2.0 * (cols as f64 + rows as f64) && lamps_amount >= 22 {
        ColsRows { cols: 6, rows: 5 }
    } else if product_type == "keyboard" {
        ColsRows { cols: 21, rows: 6 }
    } else {
        ColsRows { cols: 3, rows: 2 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_ratio_16_9() {
        // 1920x1080 -> floor(1920/1080*10)/10 = 1.7 -> 16x9
        assert_eq!(get_aspect_ratio(1920.0, 1080.0), (16, 9));
        assert_eq!(get_aspect_ratio(16.0, 9.0), (16, 9));
    }

    #[test]
    fn aspect_ratio_first_match_wins() {
        // 1.5 -> first case (1512/982) wins: 8x5, NOT 6x4
        assert_eq!(get_aspect_ratio(15.0, 10.0), (8, 5));
        // 1.6 -> first case wins: 8x5, NOT 10x6
        assert_eq!(get_aspect_ratio(16.0, 10.0), (8, 5));
        // portrait
        assert_eq!(get_aspect_ratio(9.0, 16.0), (9, 16));
        assert_eq!(get_aspect_ratio(5.0, 8.0), (5, 8));
        assert_eq!(get_aspect_ratio(4.0, 3.0), (4, 3));
        assert_eq!(get_aspect_ratio(10.0, 8.0), (10, 8));
        assert_eq!(get_aspect_ratio(21.0, 9.0), (16, 9));
        assert_eq!(get_aspect_ratio(32.0, 9.0), (16, 9));
        // default
        assert_eq!(get_aspect_ratio(1.0, 1.0), (6, 4));
    }

    #[test]
    fn monitor_size_matching() {
        // 54x31cm -> sqrt(54^2+31^2)=62.2 -> /25.4 = 2.45 -> floor 2 -> default 24
        assert_eq!(match_monitor_size(54.0, 31.0), 24);
        // 24 inch: 53x30 -> sqrt=60.8/25.4=2.39 floor 2 -> 24
        assert_eq!(match_monitor_size(53.0, 30.0), 24);
        // ~27 inch: 60x34 -> sqrt=68.9/25.4=2.71 floor 2 -> 24
        // Use direct inch values to hit each branch: n=floor(inches)
        // 24": 24 inches diagonal -> w=21.2", h=11.9"? simpler: pass mm of a 24" 16:9
        // sqrt(w^2+h^2)/25.4 in [23,25] -> e.g. w=420,h=240 (diagonal 483mm=19") no.
        // 500mm x 300mm: sqrt=583 -> /25.4=22.9 floor 22 -> default 24
        assert_eq!(match_monitor_size(500.0, 300.0), 24);
        // 600x400: sqrt=721 -> 28.4 -> 27
        assert_eq!(match_monitor_size(600.0, 400.0), 27);
        // 700x450: sqrt=833 -> 32.8 -> 32
        assert_eq!(match_monitor_size(700.0, 450.0), 32);
        // 900x550: sqrt=1054 -> 41.5 -> 34
        assert_eq!(match_monitor_size(900.0, 550.0), 34);
    }

    #[test]
    fn display_size_rounds() {
        // 54x31 cm -> 62.24mm / 25.4 = 2.45 -> round 2
        assert_eq!(display_size(54.0, 31.0), 2);
        // 1920x1080 px -> 2202.9/25.4 = 86.7 -> 87
        assert_eq!(display_size(1920.0, 1080.0), 87);
    }

    #[test]
    fn border_indexes_16x9() {
        let b = border_indexes(16, 9);
        assert_eq!(b.top_indexes1, (0..16).collect::<Vec<i64>>());
        assert_eq!(b.top_indexes2, (16..32).collect::<Vec<i64>>());
        assert_eq!(b.bottom_indexes1, (128..144).collect::<Vec<i64>>());
        assert_eq!(b.bottom_indexes2, (112..128).collect::<Vec<i64>>());
        assert_eq!(
            b.left_indexes1,
            (0..9).map(|r| r * 16).collect::<Vec<i64>>()
        );
        assert_eq!(
            b.right_indexes1,
            (0..9).map(|r| r * 16 + 15).collect::<Vec<i64>>()
        );
    }

    #[test]
    fn cols_and_rows_rules() {
        let m = MonitorAspect {
            aspect_width: 1920.0,
            aspect_height: 1080.0,
        };
        // 8-char id -> aspect
        assert_eq!(
            get_cols_and_rows("00000100", 0, &m, "light"),
            ColsRows { cols: 16, rows: 9 }
        );
        // 888888 -> aspect
        assert_eq!(
            get_cols_and_rows("888888", 0, &m, "light"),
            ColsRows { cols: 16, rows: 9 }
        );
        // 001102 -> fixed 16x9
        assert_eq!(
            get_cols_and_rows("001102", 0, &m, "light"),
            ColsRows { cols: 16, rows: 9 }
        );
        // 000100..000103, 001c00 -> 6x5
        assert_eq!(
            get_cols_and_rows("000101", 0, &m, "light"),
            ColsRows { cols: 6, rows: 5 }
        );
        assert_eq!(
            get_cols_and_rows("001c00", 0, &m, "light"),
            ColsRows { cols: 6, rows: 5 }
        );
        // lamps >= 2*(cols+rows) -> aspect (2*(16+9)=50)
        assert_eq!(
            get_cols_and_rows("040404", 50, &m, "light"),
            ColsRows { cols: 16, rows: 9 }
        );
        // lamps in [22, 50) -> 6x5
        assert_eq!(
            get_cols_and_rows("040404", 22, &m, "light"),
            ColsRows { cols: 6, rows: 5 }
        );
        // lamps < 22 + keyboard -> 21x6
        assert_eq!(
            get_cols_and_rows("040404", 10, &m, "keyboard"),
            ColsRows { cols: 21, rows: 6 }
        );
        // default -> 3x2
        assert_eq!(
            get_cols_and_rows("040404", 10, &m, "light"),
            ColsRows { cols: 3, rows: 2 }
        );
    }
}
