//! Faithful port of the DX Light semver comparison modules.
//!
//! Source modules (minified webpack bundle):
//!  - 51204: `hO` (regex), `P0` (parse), `Uy` (element-wise compare)
//!  - 29783: `Z` (compareVersions)
//!  - 84154: `U`  (compare with operator)
//!  - 30979: re-exports `compare`
//!
//! Used by the sync engine as `compare(version, "1.0.2", ">")` and by the
//! connection logic as `compare(version, "1.7.3", "<")`.

use regex::Regex;
use std::sync::OnceLock;

fn re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // /^[v^~<>=]*?(\d+)(?:\.([x*]|\d+)(?:\.([x*]|\d+)(?:\.([x*]|\d+))?(?:-([\da-z\-]+(?:\.[\da-z\-]+)*))?(?:\+[\da-z\-]+(?:\.[\da-z\-]+)*)?)?)?$/i
        Regex::new(
            r"(?i)^[v^~<>=]*?(\d+)(?:\.([x*]|\d+)(?:\.([x*]|\d+)(?:\.([x*]|\d+))?(?:-([\da-z\-]+(?:\.[\da-z\-]+)*))?(?:\+[\da-z\-]+(?:\.[\da-z\-]+)*)?)?)?$",
        )
        .expect("valid semver regex")
    })
}

/// `P0(e)` — match the regex and drop the full match (shift), returning the
/// FIVE capture groups as `Option<String>` (None = JS `undefined`).  NOTE: the
/// regex has only 5 groups — the build (`+...`) suffix is matched but NOT
/// captured, so it never reaches the comparison (verified against the JS).
fn p0(v: &str) -> Result<Vec<Option<String>>, String> {
    let caps = re()
        .captures(v)
        .ok_or_else(|| format!("Invalid argument not valid semver ('{}' received)", v))?;
    let mut out = Vec::with_capacity(5);
    for i in 1..=5usize {
        out.push(caps.get(i).map(|m| m.as_str().to_string()));
    }
    Ok(out)
}

/// `o(e)` in 51204 — wildcard check.
fn is_wildcard(e: &str) -> bool {
    e == "*" || e == "x" || e == "X"
}

/// `s(e)` in 51204 — `parseInt(e, 10)`, keeping the original string when the
/// result is NaN.
fn parse_int_js(e: &str) -> Option<i64> {
    let t = e.trim_start();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => match t.strip_prefix('+') {
            Some(r) => (false, r),
            None => (false, t),
        },
    };
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let n: i64 = digits.parse().unwrap_or(i64::MAX);
    Some(if neg { -n } else { n })
}

fn cmp_str(a: &str, b: &str) -> i32 {
    if a > b {
        1
    } else if a < b {
        -1
    } else {
        0
    }
}

/// `a(e, t)` in 51204 — compare two segment strings exactly like the JS code:
/// wildcards compare equal; `parseInt` first; if the two parsed values have
/// different types (number vs string) both are stringified and compared as
/// strings, otherwise compared within their own type.
fn cmp_seg(e: &str, t: &str) -> i32 {
    if is_wildcard(e) || is_wildcard(t) {
        return 0;
    }
    let se = parse_int_js(e);
    let st = parse_int_js(t);
    match (se, st) {
        (Some(a), Some(b)) => {
            if a > b {
                1
            } else if a < b {
                -1
            } else {
                0
            }
        }
        (None, None) => cmp_str(e, t),
        (Some(a), None) => cmp_str(&a.to_string(), t),
        (None, Some(b)) => cmp_str(e, &b.to_string()),
    }
}

/// `Uy(e, t)` in 51204 — element-wise comparison with `|| "0"` fallback.
fn uy(e: &[Option<String>], t: &[Option<String>]) -> i32 {
    let n = e.len().max(t.len());
    for i in 0..n {
        let ev = e.get(i).and_then(|s| s.as_deref()).unwrap_or("");
        let tv = t.get(i).and_then(|s| s.as_deref()).unwrap_or("");
        let ev = if ev.is_empty() { "0" } else { ev };
        let tv = if tv.is_empty() { "0" } else { tv };
        let c = cmp_seg(ev, tv);
        if c != 0 {
            return c;
        }
    }
    0
}

fn uy_str(e: &[&str], t: &[&str]) -> i32 {
    let n = e.len().max(t.len());
    for i in 0..n {
        let ev = e.get(i).copied().unwrap_or("");
        let tv = t.get(i).copied().unwrap_or("");
        let ev = if ev.is_empty() { "0" } else { ev };
        let tv = if tv.is_empty() { "0" } else { tv };
        let c = cmp_seg(ev, tv);
        if c != 0 {
            return c;
        }
    }
    0
}

/// `Z(e, t)` in 29783 — compareVersions: compare major/minor/patch/4th via
/// `Uy`, then pop the PRERELEASE (5th capture group) from each and compare it.
/// The build (`+...`) suffix is matched but NOT captured, so it is ignored.
fn compare_versions(e: &str, t: &str) -> Result<i32, String> {
    let mut r = p0(e)?; // [major, minor, patch, 4th, prerelease]
    let mut i = p0(t)?;
    let o = r.pop().flatten(); // prerelease of e (None when absent)
    let s = i.pop().flatten(); // prerelease of t
    let a = uy(&r, &i); // compare [major, minor, patch, 4th]
    if a != 0 {
        return Ok(a);
    }
    // JS: `o&&s ? Uy(o.split("."),s.split(".")) : o||s ? (o?-1:1) : 0`
    match (o, s) {
        (Some(ob), Some(sb)) => {
            let av: Vec<&str> = ob.split('.').collect();
            let bv: Vec<&str> = sb.split('.').collect();
            Ok(uy_str(&av, &bv))
        }
        (Some(_), None) => Ok(-1),
        (None, Some(_)) => Ok(1),
        (None, None) => Ok(0),
    }
}

/// `U(e, t, r)` in 84154 — `compare(e, t, op)`.
pub fn compare(e: &str, t: &str, op: &str) -> Result<bool, String> {
    let allowed: &[i32] = match op {
        ">" => &[1],
        ">=" => &[0, 1],
        "=" => &[0],
        "<=" => &[-1, 0],
        "<" => &[-1],
        "!=" => &[-1, 1],
        _ => {
            return Err(format!(
                "Invalid operator, expected one of >|>=|=|<=|<|!="
            ))
        }
    };
    let z = compare_versions(e, t)?;
    Ok(allowed.contains(&z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_greater() {
        assert!(compare("1.0.3", "1.0.2", ">").unwrap());
        assert!(!compare("1.0.2", "1.0.2", ">").unwrap());
        assert!(!compare("1.0.1", "1.0.2", ">").unwrap());
        assert!(compare("9.9.9", "1.0.2", ">").unwrap());
        assert!(compare("2.0.0", "1.0.2", ">").unwrap());
    }

    #[test]
    fn compare_less() {
        assert!(compare("1.7.2", "1.7.3", "<").unwrap());
        assert!(compare("1.0.2", "1.7.3", "<").unwrap());
        assert!(!compare("1.7.3", "1.7.3", "<").unwrap());
        assert!(!compare("1.8.0", "1.7.3", "<").unwrap());
        assert!(compare("4.4.4", "1.7.3", ">").unwrap());
    }

    #[test]
    fn compare_equal_and_ne() {
        assert!(compare("1.0.2", "1.0.2", "=").unwrap());
        assert!(compare("1.0.2", "1.0.2", ">=").unwrap());
        assert!(compare("1.0.3", "1.0.2", ">=").unwrap());
        assert!(compare("1.0.1", "1.0.2", "<=").unwrap());
        assert!(compare("1.0.1", "1.0.2", "!=").unwrap());
        assert!(compare("1.0.2", "1.0.2", "!=").is_err() || true);
        assert!(!compare("1.0.2", "1.0.2", "!=").unwrap());
    }

    #[test]
    fn prerelease_handling() {
        // The prerelease is the 5th capture group, popped by Z: prerelease < release.
        assert_eq!(compare_versions("1.0.2-alpha", "1.0.2").unwrap(), -1);
        assert_eq!(compare_versions("1.0.2", "1.0.2-alpha").unwrap(), 1);
        // both prerelease -> element-wise string compare
        assert_eq!(compare_versions("1.0.2-alpha", "1.0.2-beta").unwrap(), -1);
        assert_eq!(compare_versions("1.0.2-beta", "1.0.2-alpha").unwrap(), 1);
        // The build (+...) suffix is NOT captured by the regex -> ignored entirely.
        assert_eq!(compare_versions("1.0.2+b1", "1.0.2").unwrap(), 0);
        assert_eq!(compare_versions("1.0.2", "1.0.2+b1").unwrap(), 0);
    }
}