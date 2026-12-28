//! Version system (v0.2.12, mission priority 7: automated updates).
//!
//! * [`current`] — the compiled-in version (`CARGO_PKG_VERSION`); also
//!   exposed by the CLI `--version` and displayed in the GUI window and
//!   the tray context menu ("Versão X").
//! * [`check_now`] — queries the GitHub releases API for the latest
//!   release tag and compares it with the installed version using the
//!   faithful semver port ([`crate::semver`]).  Implemented with `curl`
//!   (a subprocess, so NO new HTTP/TLS dependency is added; `curl` ships
//!   in Arch base and is declared in the PKGBUILD depends).  An optional
//!   `GITHUB_TOKEN` environment variable raises the API rate limit (and
//!   is required only if the repository is ever made private again).
//! * [`spawn_check`] — runs [`check_now`] on a dedicated OS thread and
//!   hands the result to a closure; used by the GUI (no tokio runtime
//!   handle is needed there) and by the supervisor via `spawn_blocking`.
//!
//! The check NEVER panics and never blocks the caller longer than
//! `--max-time 10`: any failure (no network, no curl, API down, private
//! repo without a token) becomes [`UpdateCheck::Unavailable`] with the
//! reason, which the GUI displays verbatim.

use tracing::{debug, info};

/// Repository queried for the latest release.
pub const REPO: &str = "Gemni715/ambilight-rs";

/// The compiled-in version (semver, e.g. `0.2.12`).
pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Result of an update check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    /// The installed version is the latest (or newer — e.g. a dev build).
    UpToDate { current: String },
    /// A strictly newer release exists on GitHub.
    Available { current: String, latest: String },
    /// The check could not be performed (offline, API error, no curl…).
    /// `reason` is shown verbatim in the GUI.
    Unavailable { reason: String },
}

/// Strip a leading `v`/`V` from a release tag: `"v0.2.12"` → `"0.2.12"`.
/// Anything else is returned unchanged (tags without the prefix are
/// accepted too).
pub fn strip_tag(tag: &str) -> &str {
    tag.strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag)
}

/// Pure classification (unit-tested): `latest` strictly newer than
/// `current`?  Uses the faithful semver port (`crate::semver::compare`,
/// the original app's `U(e, t, op)`), so prerelease/build semantics match
/// the original app's update checks.
pub fn classify(current: &str, latest: &str) -> UpdateCheck {
    match crate::semver::compare(latest, current, ">") {
        Ok(true) => UpdateCheck::Available {
            current: current.to_string(),
            latest: latest.to_string(),
        },
        Ok(false) => UpdateCheck::UpToDate {
            current: current.to_string(),
        },
        Err(e) => UpdateCheck::Unavailable { reason: e },
    }
}

/// Extract `tag_name` from a GitHub releases-API JSON body.
pub fn parse_latest_tag(json: &str) -> Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("JSON inválido: {e}"))?;
    v.get("tag_name")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .ok_or_else(|| "resposta sem tag_name".to_string())
}

/// Blocking update check — call from a worker thread (`spawn_check`) or
/// `tokio::task::spawn_blocking` (the supervisor's startup auto-check).
///
/// Runs `curl -fsS --max-time 10 <releases/latest>` (plus an optional
/// `Authorization: Bearer $GITHUB_TOKEN` header) and classifies the
/// result.  Never panics; every failure mode becomes
/// [`UpdateCheck::Unavailable`].
pub fn check_now() -> UpdateCheck {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "-fsS",
        "--max-time",
        "10",
        "-H",
        "Accept: application/vnd.github+json",
    ]);
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        if !token.is_empty() {
            cmd.arg("-H").arg(format!("Authorization: Bearer {token}"));
        }
    }
    cmd.arg(&url);

    let out = match cmd.output() {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            let code = o.status.code().unwrap_or(-1);
            return unavailable(format!("curl saiu com código {code}"));
        }
        Err(e) => return unavailable(format!("curl indisponível: {e}")),
    };

    let json = String::from_utf8_lossy(&out).into_owned();
    match parse_latest_tag(&json) {
        Ok(tag) => {
            let latest = strip_tag(&tag).to_string();
            let res = classify(current(), &latest);
            match &res {
                UpdateCheck::Available { latest, .. } => {
                    info!(latest = %latest, version = current(), "update check: nova versão disponível");
                }
                UpdateCheck::UpToDate { .. } => {
                    debug!(version = current(), "update check: versão atual");
                }
                UpdateCheck::Unavailable { reason } => {
                    debug!(reason = %reason, "update check: indisponível");
                }
            }
            res
        }
        Err(e) => unavailable(e),
    }
}

fn unavailable(reason: String) -> UpdateCheck {
    UpdateCheck::Unavailable { reason }
}

/// Run [`check_now`] on a dedicated OS thread and hand the result to
/// `store`.  Used by the GUI button / tray menu (the eframe thread has no
/// tokio runtime handle to `spawn` on, and the check must not block the
/// UI thread — `curl` waits up to 10 s).
pub fn spawn_check(store: impl FnOnce(UpdateCheck) + Send + 'static) {
    std::thread::spawn(move || store(check_now()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_is_the_crate_version() {
        assert!(!current().is_empty());
        // The compiled-in version must be the crate version.
        assert_eq!(current(), env!("CARGO_PKG_VERSION"));
        // And be a plain x.y.z semver (the release workflow tags `v*`).
        let v = current();
        assert!(
            v.chars().all(|c| c.is_ascii_digit() || c == '.'),
            "version must be digits+dots: {v}"
        );
    }

    #[test]
    fn strip_tag_handles_prefixes() {
        assert_eq!(strip_tag("v0.2.12"), "0.2.12");
        assert_eq!(strip_tag("V1.2.3"), "1.2.3");
        // No prefix -> unchanged.
        assert_eq!(strip_tag("0.2.12"), "0.2.12");
        // Degenerate inputs do not panic.
        assert_eq!(strip_tag(""), "");
        assert_eq!(strip_tag("v"), "");
    }

    #[test]
    fn classify_available_and_uptodate() {
        assert_eq!(
            classify("0.2.11", "0.2.12"),
            UpdateCheck::Available {
                current: "0.2.11".into(),
                latest: "0.2.12".into(),
            }
        );
        assert_eq!(
            classify("0.2.12", "0.2.12"),
            UpdateCheck::UpToDate {
                current: "0.2.12".into()
            }
        );
        // Installed NEWER than latest (dev build) -> not "available".
        assert_eq!(
            classify("0.3.0", "0.2.12"),
            UpdateCheck::UpToDate {
                current: "0.3.0".into()
            }
        );
        // Major/minor bumps.
        assert!(matches!(
            classify("1.9.9", "2.0.0"),
            UpdateCheck::Available { .. }
        ));
    }

    #[test]
    fn classify_bad_versions_are_unavailable() {
        assert!(matches!(
            classify("0.2.11", "not-a-version"),
            UpdateCheck::Unavailable { .. }
        ));
    }

    #[test]
    fn parse_latest_tag_extracts_tag_name() {
        let json = r#"{"tag_name":"v0.2.12","name":"v0.2.12","draft":false}"#;
        assert_eq!(parse_latest_tag(json).unwrap(), "v0.2.12");
        // Missing tag_name -> error, not panic.
        assert!(parse_latest_tag(r#"{"name":"x"}"#).is_err());
        // Garbage -> error.
        assert!(parse_latest_tag("not json").is_err());
        // Empty body -> error.
        assert!(parse_latest_tag("").is_err());
    }

    #[test]
    fn check_now_never_panics_and_always_classifies() {
        // Offline-safe: any outcome (network present or not) is one of the
        // three variants.  Takes up to the curl --max-time (10 s) worst case.
        let res = check_now();
        assert!(matches!(
            res,
            UpdateCheck::UpToDate { .. }
                | UpdateCheck::Available { .. }
                | UpdateCheck::Unavailable { .. }
        ));
    }
}
