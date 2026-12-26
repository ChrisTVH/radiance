//! Guard tests that create keys against touching the user's real wallet.
pub(crate) fn assert_isolated() {
    assert!(
        std::process::Command::new("/usr/bin/dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                "string:org.radiance.TestKeyring",
            ])
            .output()
            .is_ok_and(|output| output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("boolean true")),
        "Use tools/bash/verification/test-browser-vault.sh",
    );
}
