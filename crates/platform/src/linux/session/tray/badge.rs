//! Unity LauncherEntry badge updates.
use std::collections::HashMap;
use zbus::{Connection, Variant};

pub(super) async fn publish(connection: &Connection, count: u16) -> zbus::Result<()> {
    let properties = HashMap::from([
        ("count", Variant::from(i64::from(count))),
        ("count-visible", Variant::from(count != 0)),
    ]);
    connection
        .emit_signal(
            None::<&str>,
            "/com/canonical/Unity/LauncherEntry",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &("application://radiance.desktop", properties),
        )
        .await
}
