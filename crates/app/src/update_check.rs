//! The "new version available" notice: at most one GitHub request a day, and a small pill in
//! the top bar that opens the release page. Nothing is downloaded or installed.
//!
//! The settings table keeps the time of the last successful check, the newest version seen
//! and the version whose notice was dismissed, so restarts neither recheck nor nag again.

use std::time::Duration;

use juttusihti_core::store::Store;
use juttusihti_fetch::update::{self, Version};

use crate::db::Db;

/// "0" turns the check off; anything else (or nothing) leaves it on.
pub const KEY_ENABLED: &str = "update_check";
const KEY_LAST_CHECK: &str = "update_last_check";
const KEY_LATEST: &str = "update_latest";
const KEY_DISMISSED: &str = "update_dismissed";

/// The first check waits until startup work (feed refresh, list loading) has settled.
pub const FIRST_CHECK_DELAY: Duration = Duration::from_secs(30);
/// How often a running app asks whether a check is due; the request itself is daily.
pub const POLL_INTERVAL: Duration = Duration::from_secs(3600);
const CHECK_EVERY_SECS: i64 = 24 * 3600;

/// The version of this build. Debug builds can pretend to be older with
/// `JUTTUSIHTI_FAKE_VERSION=0.1.0`, to see the notice.
pub fn current_version() -> Version {
    #[cfg(debug_assertions)]
    if let Some(v) = std::env::var("JUTTUSIHTI_FAKE_VERSION").ok().and_then(|v| update::parse_tag(&v)) {
        return v;
    }
    update::parse_tag(env!("CARGO_PKG_VERSION")).expect("the crate version is valid semver")
}

/// A notice to show: the newer version and its release page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub version: Version,
    pub url: String,
}

/// Whether a check is due: never checked, a day has passed, or the clock went backwards.
fn due(last_check: Option<i64>, now: i64) -> bool {
    last_check.is_none_or(|last| now - last >= CHECK_EVERY_SECS || now < last)
}

/// The notice for `latest`, unless it is not newer than this build or was dismissed.
fn notice(current: &Version, latest: Option<&Version>, dismissed: Option<&Version>) -> Option<Notice> {
    let latest = latest.filter(|l| *l > current && Some(*l) != dismissed)?;
    Some(Notice { version: latest.clone(), url: update::release_url(latest) })
}

fn stored_version(store: &Store, key: &str) -> juttusihti_core::Result<Option<Version>> {
    Ok(store.setting(key)?.as_deref().and_then(update::parse_tag))
}

pub fn enabled(store: &Store) -> juttusihti_core::Result<bool> {
    Ok(store.setting(KEY_ENABLED)?.is_none_or(|v| v != "0"))
}

/// Checks for a newer version if the check is on and due, else uses the last result.
/// Network failures are logged and keep the last known result; they are never shown.
pub async fn run(db: Db, api_url: &'static str) -> Option<Notice> {
    let now = jiff::Timestamp::now().as_second();
    let state = db
        .call(move |s| -> juttusihti_core::Result<_> {
            if !enabled(s)? {
                return Ok(None);
            }
            let last = s.setting(KEY_LAST_CHECK)?.and_then(|v| v.parse::<i64>().ok());
            Ok(Some((due(last, now), stored_version(s, KEY_LATEST)?)))
        })
        .await
        .inspect_err(|e| tracing::debug!("update check: reading settings failed: {e}"))
        .ok()??;
    let (is_due, mut latest) = state;
    if is_due {
        match update::latest_release(api_url).await {
            Ok(release) => {
                let v = release.version.to_string();
                latest = Some(release.version);
                let saved = db
                    .call(move |s| -> juttusihti_core::Result<()> {
                        s.set_setting(KEY_LAST_CHECK, &now.to_string())?;
                        s.set_setting(KEY_LATEST, &v)
                    })
                    .await;
                if let Err(e) = saved {
                    tracing::debug!("update check: saving the result failed: {e}");
                }
            }
            Err(e) => tracing::debug!("update check failed: {e}"),
        }
    }
    let dismissed = db.call(|s| stored_version(s, KEY_DISMISSED)).await.ok().flatten();
    notice(&current_version(), latest.as_ref(), dismissed.as_ref())
}

/// Hides the notice for `version`; a newer release shows it again.
pub async fn dismiss(db: Db, version: Version) -> Result<(), String> {
    db.call(move |s| s.set_setting(KEY_DISMISSED, &version.to_string())).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        update::parse_tag(s).unwrap()
    }

    #[test]
    fn current_version_matches_the_crate() {
        // Debug test runs could set the fake version; only compare when they do not.
        if std::env::var_os("JUTTUSIHTI_FAKE_VERSION").is_none() {
            assert_eq!(current_version().to_string(), env!("CARGO_PKG_VERSION"));
        }
    }

    #[test]
    fn checks_at_most_once_a_day() {
        let day = CHECK_EVERY_SECS;
        assert!(due(None, 1_000));
        assert!(!due(Some(1_000), 1_000));
        assert!(!due(Some(1_000), 1_000 + day - 1));
        assert!(due(Some(1_000), 1_000 + day));
        assert!(due(Some(1_000), 999), "clock moved backwards");
    }

    #[test]
    fn notices_only_newer_undismissed_versions() {
        let cur = v("0.8.1");
        let n = notice(&cur, Some(&v("0.9.0")), None).unwrap();
        assert_eq!(n.version, v("0.9.0"));
        assert!(n.url.ends_with("/releases/tag/v0.9.0"));
        assert_eq!(notice(&cur, Some(&v("0.8.1")), None), None, "same version");
        assert_eq!(notice(&cur, Some(&v("0.8.0")), None), None, "older version");
        assert_eq!(notice(&cur, None, None), None, "never checked");
        assert_eq!(notice(&cur, Some(&v("0.9.0")), Some(&v("0.9.0"))), None, "dismissed");
        assert!(notice(&cur, Some(&v("0.9.1")), Some(&v("0.9.0"))).is_some(), "newer than dismissed");
        // A release candidate build is told when the final release is out.
        assert!(notice(&v("0.9.0-rc.1"), Some(&v("0.9.0")), None).is_some());
    }

    #[tokio::test]
    async fn off_means_no_request_and_no_notice() {
        let db = Db::new(Store::open_in_memory().unwrap());
        db.call(|s| s.set_setting(KEY_ENABLED, "0")).await.unwrap();
        // With the check off, `run` must return before any connection attempt.
        let started = std::time::Instant::now();
        assert_eq!(run(db.clone(), "http://127.0.0.1:9/").await, None);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(db.call(|s| s.setting(KEY_LAST_CHECK)).await.unwrap(), None);
    }

    #[tokio::test]
    async fn not_due_uses_the_stored_result_and_dismissal_sticks() {
        let db = Db::new(Store::open_in_memory().unwrap());
        let now = jiff::Timestamp::now().as_second();
        db.call(move |s| -> juttusihti_core::Result<()> {
            s.set_setting(KEY_LAST_CHECK, &now.to_string())?;
            s.set_setting(KEY_LATEST, "99.0.0")
        })
        .await
        .unwrap();
        let n = run(db.clone(), "http://127.0.0.1:9/").await.unwrap();
        assert_eq!(n.version, v("99.0.0"));
        dismiss(db.clone(), n.version).await.unwrap();
        assert_eq!(run(db.clone(), "http://127.0.0.1:9/").await, None);
    }

    #[tokio::test]
    async fn failed_check_keeps_the_last_result_and_retries_later() {
        let db = Db::new(Store::open_in_memory().unwrap());
        db.call(|s| s.set_setting(KEY_LATEST, "99.0.0")).await.unwrap();
        // Nothing listens on loopback port 9, so the request fails.
        let n = run(db.clone(), "http://127.0.0.1:9/").await;
        assert_eq!(n.map(|n| n.version), Some(v("99.0.0")));
        assert_eq!(db.call(|s| s.setting(KEY_LAST_CHECK)).await.unwrap(), None, "still due");
    }
}
