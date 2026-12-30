//! Named browser profiles, their catalog and storage.
mod catalog;
#[cfg(feature = "blocking")]
mod pinned;
mod publication;
mod store;
mod uploads;
#[cfg(all(feature = "webkit", target_os = "linux"))]
pub use uploads::UploadHistoryJob;
pub use uploads::UploadSelection;

pub use catalog::{Profile, ProfileCatalog, ProfileColor, ProfileDraft, ProfileMode};
pub use store::{ProfileStore, SessionProfile};

#[cfg(feature = "blocking")]
pub use pinned::{PIN_ICON_BYTES, PIN_ICON_SIZE, PinnedPage, PinnedStore, PinnedTab};

#[cfg(test)]
pub(crate) fn assert_isolated_keyring() {
    assert!(
        std::process::Command::new("/usr/bin/dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                "string:org.radiance.TestKeyring"
            ])
            .output()
            .is_ok_and(|output| output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("boolean true")),
        "Use tools/bash/verification/test-browser-vault.sh"
    );
}
