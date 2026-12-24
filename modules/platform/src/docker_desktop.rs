//! Where Docker Desktop keeps what a person sets in its settings window.

use std::path::PathBuf;

/// `None` on systems where the server does not change it. The place is not
/// part of Docker's documentation, so nothing may rely on the file being
/// there or on what it holds.
pub fn docker_desktop_settings_file() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        crate::user_home_directory().map(|home| {
            home.join("Library/Group Containers/group.com.docker")
                .join("settings-store.json")
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}
