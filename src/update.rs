//! Finding and installing new versions.
//!
//! Releases are published on GitHub. An AppImage can replace itself. Other
//! installations are updated the way they were installed.

use std::fs::{self, File, Permissions};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use anyhow::{Context as _, Result};
use semver::Version;
use serde::Deserialize;

use crate::fetch::{RemoteFile, fetch};

const LATEST_RELEASE: &str = "https://api.github.com/repos/renarin-kholin/tuuwa/releases/latest";
const APP_IMAGE: &str = "Tuuwa-x86_64.AppImage";

/// The version that is running.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A version that is newer than the one that is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: Version,
    /// The page that describes the release.
    pub page: String,
    app_image: Option<AppImage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AppImage {
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// The checksum that GitHub calculated.
    digest: Option<String>,
}

/// Asks GitHub for a newer version.
pub fn check() -> Result<Option<Update>> {
    let result = ureq::get(LATEST_RELEASE)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "tuuwa")
        .call();
    let mut response = match result {
        // Nothing was released yet.
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        result => result.context("could not check for updates")?,
    };
    let release: Release = response.body_mut().read_json()?;
    newer(release, &Version::parse(CURRENT_VERSION)?)
}

fn newer(release: Release, current: &Version) -> Result<Option<Update>> {
    let version = release.tag_name.trim_start_matches('v');
    let version = Version::parse(version).context("the latest version has an invalid number")?;
    if version <= *current {
        return Ok(None);
    }
    let app_image = release.assets.into_iter().find_map(|asset| {
        let sha256 = asset.digest?.strip_prefix("sha256:")?.to_owned();
        (asset.name == APP_IMAGE).then_some(AppImage {
            url: asset.browser_download_url,
            size: asset.size,
            sha256,
        })
    });
    Ok(Some(Update {
        version,
        page: release.html_url,
        app_image,
    }))
}

impl Update {
    /// Whether [`Self::install`] can replace the running program.
    pub fn is_installable(&self) -> bool {
        self.app_image.is_some() && running_app_image().is_some()
    }

    /// Replaces the running AppImage, and returns its path. The new version is used
    /// from the next start on.
    ///
    /// `progress` receives the share of the download that is complete.
    pub fn install(&self, mut progress: impl FnMut(f32)) -> Result<PathBuf> {
        let path = running_app_image().context("Tuuwa does not run as an AppImage")?;
        let app_image = self
            .app_image
            .as_ref()
            .context("the release has no AppImage")?;
        // In the same directory, as files can only be replaced within a file system.
        let download = path.with_added_extension("new");
        let remote = RemoteFile {
            url: &app_image.url,
            size: app_image.size,
            sha256: &app_image.sha256,
        };
        fetch(&download, remote, &AtomicBool::new(false), |bytes| {
            progress(bytes as f32 / app_image.size as f32);
        })?;
        fs::set_permissions(&download, Permissions::from_mode(0o755))?;
        File::open(&download)?.sync_all()?;
        fs::rename(&download, &path).context("could not replace the AppImage")?;
        Ok(path)
    }
}

/// The AppImage this program was started from, if any.
pub fn running_app_image() -> Option<PathBuf> {
    // Set by the AppImage runtime.
    let path = PathBuf::from(std::env::var_os("APPIMAGE")?);
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, digest: Option<&str>) -> Release {
        Release {
            tag_name: tag.into(),
            html_url: "https://example.com".into(),
            assets: vec![Asset {
                name: APP_IMAGE.into(),
                browser_download_url: "https://example.com/app".into(),
                size: 1,
                digest: digest.map(str::to_owned),
            }],
        }
    }

    #[test]
    fn only_newer_versions_are_updates() {
        let current = Version::new(0, 9, 0);
        let find = |tag| newer(release(tag, None), &current).unwrap();
        assert_eq!(find("v0.10.0").unwrap().version, Version::new(0, 10, 0));
        assert_eq!(find("v0.9.0"), None);
        assert_eq!(find("v0.8.7"), None);
        assert!(newer(release("nightly", None), &current).is_err());
    }

    #[test]
    fn app_images_need_a_checksum() {
        let current = Version::new(0, 1, 0);
        let find = |digest| {
            let update = newer(release("v1.0.0", digest), &current).unwrap();
            update.unwrap().app_image
        };
        assert_eq!(find(Some("sha256:abc")).unwrap().sha256, "abc");
        assert_eq!(find(Some("md5:abc")), None);
        assert_eq!(find(None), None);
    }

    #[test]
    fn the_own_version_is_valid() {
        assert!(Version::parse(CURRENT_VERSION).is_ok());
    }
}
