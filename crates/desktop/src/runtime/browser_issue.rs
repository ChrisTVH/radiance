//! Redacted browser prerequisite and protected-storage diagnostics.
use radiance_desktop::i18n::Catalog;
use radiance_platform::browser_storage::KeyringError;
use std::io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserIssue {
    Keyring(KeyringError),
    Storage,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Helper,
    #[cfg(all(feature = "browser", target_os = "linux"))]
    Sandbox,
}

impl BrowserIssue {
    pub(crate) fn storage(error: &io::Error) -> Self {
        error
            .get_ref()
            .and_then(|source| source.downcast_ref::<KeyringError>())
            .copied()
            .map_or(Self::Storage, Self::Keyring)
    }

    pub(crate) fn label(self, catalog: &Catalog) -> &str {
        match self {
            Self::Keyring(KeyringError::ServiceMissing) => catalog.browser_keyring_missing.as_ref(),
            Self::Keyring(KeyringError::NoDefaultCollection) => {
                catalog.browser_keyring_setup.as_ref()
            }
            Self::Keyring(KeyringError::Locked) => catalog.browser_keyring_locked.as_ref(),
            Self::Keyring(KeyringError::AuthorizationDenied) => {
                catalog.browser_keyring_denied.as_ref()
            }
            Self::Keyring(KeyringError::AuthorizationTimedOut) => {
                catalog.browser_keyring_timeout.as_ref()
            }
            Self::Keyring(KeyringError::Unavailable) => {
                catalog.browser_keyring_unavailable.as_ref()
            }
            Self::Keyring(KeyringError::KeyMissing) => catalog.browser_key_missing.as_ref(),
            Self::Storage => catalog.browser_protected_storage_error.as_ref(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::Helper => catalog.browser_helper_unavailable.as_ref(),
            #[cfg(all(feature = "browser", target_os = "linux"))]
            Self::Sandbox => catalog.browser_sandbox_unavailable.as_ref(),
        }
    }

    pub(crate) fn keyring() -> Result<(), Self> {
        radiance_platform::browser_storage::check_keyring().map_err(|error| {
            match Self::storage(&error) {
                Self::Storage => Self::Keyring(KeyringError::Unavailable),
                issue => issue,
            }
        })
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn sandbox() -> Result<(), Self> {
        use std::os::unix::fs::PermissionsExt;
        for path in [
            "/usr/bin/bwrap",
            "/usr/bin/xdg-dbus-proxy",
            "/usr/bin/dbus-daemon",
        ] {
            if !std::fs::metadata(path)
                .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
            {
                return Err(Self::Sandbox);
            }
        }
        Ok(())
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn prerequisites() -> Result<(), Self> {
        Self::keyring()?;
        Self::sandbox()
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn helper() -> Result<std::path::PathBuf, Self> {
        radiance_platform::fs::trusted_sibling_executable("radiance-browser-host")
            .map_err(|_| Self::Helper)
    }
}
