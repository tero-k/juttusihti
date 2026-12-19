//! Looks up the newest published release on GitHub, for the "new version available" notice.
//!
//! One unauthenticated GET of the `releases/latest` endpoint, which skips drafts and
//! pre-releases. Only the tag is read; the release page link is built from it, so nothing
//! from the response is handed to the browser as is.

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::ACCEPT;
pub use semver::Version;

use crate::USER_AGENT;

pub const LATEST_RELEASE_API: &str = "https://api.github.com/repos/tero-k/juttusihti/releases/latest";
pub const REPOSITORY_URL: &str = env!("CARGO_PKG_REPOSITORY");
pub const RELEASES_URL: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases");
/// The release JSON is a few KB; anything far bigger is not what we asked for.
const MAX_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The release page on GitHub.
    pub url: String,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("server returned {0}")]
    Status(StatusCode),
    #[error("response is larger than {0} bytes")]
    TooLarge(usize),
    #[error("unexpected response: {0}")]
    Format(String),
}

/// The version of a release tag such as `v0.9.0` or `0.9.0`; `None` for anything else.
pub fn parse_tag(tag: &str) -> Option<Version> {
    let mut v = Version::parse(tag.trim().strip_prefix('v').unwrap_or(tag.trim())).ok()?;
    v.build = semver::BuildMetadata::EMPTY;
    Some(v)
}

/// The release page for a version.
pub fn release_url(version: &Version) -> String {
    format!("{RELEASES_URL}/tag/v{version}")
}

/// Fetches the latest published release from `api_url` (normally [`LATEST_RELEASE_API`]).
pub async fn latest_release(api_url: &str) -> Result<Release, UpdateError> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let mut resp = client.get(api_url).header(ACCEPT, "application/vnd.github+json").send().await?;
    if !resp.status().is_success() {
        return Err(UpdateError::Status(resp.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err(UpdateError::TooLarge(MAX_BYTES));
        }
        body.extend_from_slice(&chunk);
    }
    parse_release(&body)
}

fn parse_release(body: &[u8]) -> Result<Release, UpdateError> {
    let json: serde_json::Value = serde_json::from_slice(body).map_err(|e| UpdateError::Format(e.to_string()))?;
    let tag = json.get("tag_name").and_then(|t| t.as_str()).ok_or_else(|| UpdateError::Format("no tag_name".into()))?;
    let version = parse_tag(tag).ok_or_else(|| UpdateError::Format(format!("tag {tag:?} is not a version")))?;
    Ok(Release { url: release_url(&version), version })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tags() {
        assert_eq!(parse_tag("v0.9.0"), Some(Version::new(0, 9, 0)));
        assert_eq!(parse_tag("1.2.3"), Some(Version::new(1, 2, 3)));
        assert_eq!(parse_tag("v1.0.0-rc.1").unwrap().to_string(), "1.0.0-rc.1");
        assert_eq!(parse_tag("v1.0.0+build.5"), Some(Version::new(1, 0, 0)));
        for junk in ["", "v", "latest", "v1.0", "nightly-2026", "v1.0.0 extra"] {
            assert_eq!(parse_tag(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn builds_release_url_from_the_tag() {
        let r = parse_release(br#"{"tag_name":"v0.9.0","html_url":"https://evil.example/"}"#).unwrap();
        assert_eq!(r.version, Version::new(0, 9, 0));
        assert_eq!(r.url, format!("{RELEASES_URL}/tag/v0.9.0"));
        assert!(r.url.starts_with("https://github.com/"));
    }

    #[test]
    fn rejects_bad_bodies() {
        for body in [&b"not json"[..], br#"{}"#, br#"{"tag_name":5}"#, br#"{"tag_name":"vnext"}"#] {
            assert!(matches!(parse_release(body), Err(UpdateError::Format(_))));
        }
    }
}
