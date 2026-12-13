//! Output isolation for the native desktop verification session.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static TEST_PROFILE: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn configure_output_profile() -> io::Result<()> {
    let Some(path) = std::env::var_os("RUNESHOT_VERIFICATION_PROFILE") else {
        return Ok(());
    };
    let path = PathBuf::from(path);
    if !path.is_absolute() || !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The verification profile must be an existing absolute directory",
        ));
    }
    // The runner waits for this marker before issuing any command that writes a file.
    let mut marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path.join(format!(
            "rune-shot-verification-{}.ready",
            std::process::id()
        )))?;
    TEST_PROFILE.set(path).map_err(|_| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The verification profile is already initialized",
        )
    })?;
    marker.write_all(b"1\n")
}

pub(crate) fn settings_path() -> Option<PathBuf> {
    test_profile().map(|profile| profile.join("settings.json"))
}

pub(crate) fn test_profile() -> Option<&'static Path> {
    TEST_PROFILE.get().map(PathBuf::as_path)
}

pub(crate) fn output_profile() -> Option<PathBuf> {
    TEST_PROFILE.get().cloned().or_else(|| {
        std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    })
}
