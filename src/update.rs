//! Finding and installing new versions.
//!
//! Releases are published on GitHub. An AppImage replaces itself, and on Windows the
//! installer of the new version does. Other installations are updated the way they
//! were installed.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::{Context as _, Result};
use gpui_kit::App;
use semver::Version;
use serde::Deserialize;

use crate::fetch::{RemoteFile, fetch};

const LATEST_RELEASE: &str = "https://api.github.com/repos/renarin-kholin/tuuwa/releases/latest";
/// The file of a release that is for this system.
const PACKAGE: &str = if cfg!(target_os = "windows") {
    "Tuuwa-x86_64-setup.exe"
} else if cfg!(target_os = "macos") {
    "Tuuwa-arm64.dmg"
} else {
    "Tuuwa-x86_64.AppImage"
};

/// The version that is running.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A version that is newer than the one that is running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: Version,
    /// The page that describes the release.
    pub page: String,
    package: Option<Package>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Package {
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
    let package = release.assets.into_iter().find_map(|asset| {
        let sha256 = asset.digest?.strip_prefix("sha256:")?.to_owned();
        (asset.name == PACKAGE).then_some(Package {
            url: asset.browser_download_url,
            size: asset.size,
            sha256,
        })
    });
    Ok(Some(Update {
        version,
        page: release.html_url,
        package,
    }))
}

impl Update {
    /// Whether [`Self::install`] can replace the running program.
    pub fn is_installable(&self) -> bool {
        self.package.is_some() && platform::installation().is_some()
    }

    /// Downloads and prepares the new version, which [`restart`] then switches to.
    ///
    /// `progress` receives the share of the download that is complete.
    pub fn install(&self, mut progress: impl FnMut(f32)) -> Result<PathBuf> {
        let installation =
            platform::installation().context("Tuuwa cannot update this installation")?;
        let package = self
            .package
            .as_ref()
            .context("the release has nothing for this system")?;
        let download = platform::download_path(&installation);
        let remote = RemoteFile {
            url: &package.url,
            size: package.size,
            sha256: &package.sha256,
        };
        fetch(&download, remote, &AtomicBool::new(false), |bytes| {
            progress(bytes as f32 / package.size as f32);
        })?;
        platform::prepare(&download, installation)
    }
}

/// Starts the new version, given what [`Update::install`] returned.
pub fn restart(installed: &Path, cx: &mut App) -> Result<()> {
    platform::restart(installed, cx)
}

#[cfg(target_os = "linux")]
pub use platform::installation as running_app_image;

#[cfg(target_os = "linux")]
mod platform {
    use std::fs::{self, File, Permissions};
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    /// The AppImage this program was started from, if any.
    pub fn installation() -> Option<PathBuf> {
        // Set by the AppImage runtime.
        let path = PathBuf::from(std::env::var_os("APPIMAGE")?);
        path.is_file().then_some(path)
    }

    pub fn download_path(installation: &Path) -> PathBuf {
        // In the same directory, as files can only be replaced within a file system.
        installation.with_added_extension("new")
    }

    pub fn prepare(download: &Path, installation: PathBuf) -> Result<PathBuf> {
        fs::set_permissions(download, Permissions::from_mode(0o755))?;
        File::open(download)?.sync_all()?;
        fs::rename(download, &installation).context("could not replace the AppImage")?;
        Ok(installation)
    }

    pub fn restart(installed: &Path, cx: &mut App) -> Result<()> {
        cx.set_restart_path(installed.to_owned());
        cx.restart();
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::process::Command;

    use super::*;

    /// The directory the installer put this program in, if it did.
    pub fn installation() -> Option<PathBuf> {
        let directory = std::env::current_exe().ok()?.parent()?.to_owned();
        directory
            .join("unins000.exe")
            .is_file()
            .then_some(directory)
    }

    pub fn download_path(_: &Path) -> PathBuf {
        std::env::temp_dir().join(PACKAGE)
    }

    pub fn prepare(download: &Path, _: PathBuf) -> Result<PathBuf> {
        Ok(download.to_owned())
    }

    /// Programs cannot be replaced while they run, so the installer has to do it.
    /// It starts Tuuwa again when it is done.
    pub fn restart(installer: &Path, cx: &mut App) -> Result<()> {
        Command::new(installer)
            .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
            .spawn()
            .context("could not start the installer")?;
        cx.quit();
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    /// Not supported yet. New versions have to be downloaded by hand.
    pub fn installation() -> Option<PathBuf> {
        None
    }

    pub fn download_path(installation: &Path) -> PathBuf {
        installation.with_added_extension("new")
    }

    pub fn prepare(_: &Path, installation: PathBuf) -> Result<PathBuf> {
        Ok(installation)
    }

    pub fn restart(_: &Path, cx: &mut App) -> Result<()> {
        cx.restart();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, digest: Option<&str>) -> Release {
        Release {
            tag_name: tag.into(),
            html_url: "https://example.com".into(),
            assets: vec![Asset {
                name: PACKAGE.into(),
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
    fn packages_need_a_checksum() {
        let current = Version::new(0, 1, 0);
        let find = |digest| {
            let update = newer(release("v1.0.0", digest), &current).unwrap();
            update.unwrap().package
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
