//! Platform code: window, video decode, keyboard capture. Everything else in
//! the crate is portable.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "macos")]
pub use macos::run;

#[cfg(not(target_os = "macos"))]
pub fn run(_host: Option<String>) -> std::process::ExitCode {
    eprintln!("tailremote: only macOS is supported for now");
    std::process::ExitCode::FAILURE
}

/// Per user config directory.
pub fn config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    if cfg!(target_os = "macos") {
        Some(home.join("Library/Application Support"))
    } else {
        Some(
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config")),
        )
    }
}
