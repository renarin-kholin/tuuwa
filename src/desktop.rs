//! The entry in the application menu.
//!
//! Desktops also take the icon of a window from it. On Wayland, there is no other
//! way for a program to have an icon.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

use crate::update::running_app_image;

const ENTRY: &str = include_str!("../assets/tuuwa.desktop");
const ICON: &str = include_str!("../assets/icon.svg");

/// Adds Tuuwa to the user's application menu, or updates the entry.
///
/// Does nothing if a package manager installed Tuuwa, as that includes an entry.
pub fn add_to_menu() -> Result<()> {
    let program = match running_app_image() {
        Some(path) => path,
        None => std::env::current_exe()?,
    };
    if program.starts_with("/usr") || program.starts_with("/opt") {
        return Ok(());
    }
    let paths = Paths::find()?;
    write_if_changed(&paths.icon, ICON)?;
    write_if_changed(&paths.entry, &entry(&program))
}

pub fn remove_from_menu() -> Result<()> {
    let paths = Paths::find()?;
    for path in [paths.entry, paths.icon] {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

struct Paths {
    entry: PathBuf,
    icon: PathBuf,
}

impl Paths {
    fn find() -> Result<Self> {
        let data = dirs::data_dir().context("could not find the user's data directory")?;
        Ok(Self {
            entry: data.join("applications/tuuwa.desktop"),
            icon: data.join("icons/hicolor/scalable/apps/tuuwa.svg"),
        })
    }
}

/// Describes how to start `program`.
fn entry(program: &Path) -> String {
    let mut quoted = String::from("\"");
    for char in program.to_string_lossy().chars() {
        match char {
            // These are special in quotes, and backslashes in the file as well.
            '"' | '`' | '$' => quoted.extend(['\\', '\\', char]),
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            char => quoted.push(char),
        }
    }
    quoted.push('"');
    ENTRY.replace("Exec=tuuwa", &format!("Exec={quoted}"))
}

fn write_if_changed(path: &Path, content: &str) -> Result<()> {
    if fs::read_to_string(path).is_ok_and(|current| current == content) {
        return Ok(());
    }
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    fs::write(path, content).with_context(|| format!("could not write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_start_the_right_program() {
        let entry = entry(Path::new("/home/a b/100%/Tuuwa.AppImage"));
        assert!(entry.contains("\nExec=\"/home/a b/100%%/Tuuwa.AppImage\"\n"));
        assert!(entry.contains("\nIcon=tuuwa\n"));
    }
}
