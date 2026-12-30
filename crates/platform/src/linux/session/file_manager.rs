//! Reveal a completed download through the user's file manager, without
//! executing a command line derived from its filename.
use std::{
    fs, io,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SERVICE: &str = "org.freedesktop.FileManager1";
const OBJECT: &str = "/org/freedesktop/FileManager1";
const TIMEOUT: Duration = Duration::from_secs(2);

/// What the system accepted, not proof that a window is visible.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    SelectionRequested,
    FolderRequested,
}

fn uri(path: &Path) -> String {
    let mut value = String::from("file://");
    use std::fmt::Write;
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            value.push(char::from(byte));
        } else {
            write!(&mut value, "%{byte:02X}").expect("String writes cannot fail");
        }
    }
    value
}

/// An already missing download can still reveal its containing directory.
/// Do not follow a replacement symlink or select a non-regular occupant.
fn plan(path: &Path) -> io::Result<(&Path, bool)> {
    if !path.is_absolute() || crate::fs::output_file_name(path).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid download path",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    if !fs::metadata(parent)?.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    let select = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.is_file(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    Ok((parent, select))
}

/// Call from a background worker; native service discovery and the fallback
/// launch may take time. Prefer ShowItems, then ShowFolders, then xdg-open
/// with the absolute *directory*, never the downloaded executable/URL.
pub fn reveal(path: &Path) -> io::Result<Delivery> {
    let (parent, select) = plan(path)?;
    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        let delivered = runtime.block_on(async {
            let connection = tokio::time::timeout(TIMEOUT, zbus::Connection::session())
                .await
                .ok()?
                .ok()?;
            if select && show(&connection, "ShowItems", &uri(path)).await {
                return Some(Delivery::SelectionRequested);
            }
            show(&connection, "ShowFolders", &uri(parent))
                .await
                .then_some(Delivery::FolderRequested)
        });
        if let Some(delivered) = delivered {
            return Ok(delivered);
        }
    }
    // Directory may have disappeared during D-Bus discovery.
    let (parent, _) = plan(path)?;
    open_directory(parent)?;
    Ok(Delivery::FolderRequested)
}

async fn show(connection: &zbus::Connection, method: &str, uri: &str) -> bool {
    tokio::time::timeout(
        TIMEOUT,
        connection.call_method(
            Some(SERVICE),
            OBJECT,
            Some(SERVICE),
            method,
            &(&[uri][..], ""),
        ),
    )
    .await
    .is_ok_and(|reply| reply.is_ok())
}

fn open_directory(parent: &Path) -> io::Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(parent.join(""))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let until = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other("file manager rejected directory"))
            };
        }
        if Instant::now() >= until {
            // Some file managers keep the launching process alive until their
            // window closes. Reap it off-thread rather than killing that window.
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{ffi::OsStringExt, fs::symlink};

    struct Manager {
        calls: tokio::sync::mpsc::UnboundedSender<(&'static str, Vec<String>)>,
        reject_selection: std::sync::Arc<std::sync::atomic::AtomicBool>,
        reject_folders: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    #[zbus::interface(name = "org.freedesktop.FileManager1")]
    impl Manager {
        fn show_items(&self, uris: Vec<String>, startup_id: &str) -> zbus::fdo::Result<()> {
            assert!(startup_id.is_empty());
            self.calls.send(("items", uris)).unwrap();
            if self
                .reject_selection
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                Err(zbus::fdo::Error::NotSupported("fixture".into()))
            } else {
                Ok(())
            }
        }

        fn show_folders(&self, uris: Vec<String>, startup_id: &str) -> zbus::fdo::Result<()> {
            assert!(startup_id.is_empty());
            self.calls.send(("folders", uris)).unwrap();
            if self
                .reject_folders
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                Err(zbus::fdo::Error::NotSupported("fixture".into()))
            } else {
                Ok(())
            }
        }
    }

    #[tokio::test]
    #[ignore = "launches an isolated synthetic D-Bus file manager and xdg-open"]
    async fn reveal_round_trips_with_private_file_manager_and_fallback() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        const FIXTURE: &str = "RADIANCE_TEST_FILE_MANAGER_FIXTURE";
        if std::env::var_os(FIXTURE).is_none() {
            let root = tempfile::tempdir().unwrap();
            let fallback = root.path().join("xdg-open");
            fs::write(
                &fallback,
                br#"#!/bin/sh
printf '%s' "$1" > "$RADIANCE_TEST_FILE_MANAGER_FIXTURE/opened"
"#,
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fallback, fs::Permissions::from_mode(0o700)).unwrap();
            let test = std::thread::current().name().unwrap().to_owned();
            let result = Command::new("dbus-run-session")
                .arg("--")
                .arg("/usr/bin/env")
                .arg(format!("PATH={}", root.path().display()))
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--ignored", "--nocapture"])
                .env(FIXTURE, root.path())
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .status()
                .unwrap();
            assert!(result.success());
            return;
        }
        let root = std::path::PathBuf::from(std::env::var_os(FIXTURE).unwrap());
        let target = root.join("fixture #.zip");
        fs::write(&target, b"fixture").unwrap();
        let guard_conn = zbus::Connection::session().await.unwrap();
        let guard = zbus::fdo::DBusProxy::new(&guard_conn).await.unwrap();
        assert!(
            !guard
                .name_has_owner(zbus::names::BusName::try_from(SERVICE).unwrap())
                .await
                .unwrap()
        );

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let selection = Arc::new(AtomicBool::new(false));
        let folders = Arc::new(AtomicBool::new(false));
        let _connection = zbus::connection::Builder::session()
            .serve_at(
                OBJECT,
                Manager {
                    calls: tx,
                    reject_selection: selection.clone(),
                    reject_folders: folders.clone(),
                },
            )
            .name(SERVICE)
            .build()
            .await
            .unwrap();
        let request = || {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let path = target.clone();
            thread::spawn(move || {
                let _ = tx.send(reveal(&path));
            });
            async move {
                tokio::time::timeout(Duration::from_secs(8), rx)
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap()
            }
        };
        assert_eq!(request().await, Delivery::SelectionRequested);
        assert_eq!(rx.try_recv().unwrap(), ("items", vec![uri(&target)]));
        selection.store(true, Ordering::Relaxed);
        assert_eq!(request().await, Delivery::FolderRequested);
        assert_eq!(rx.try_recv().unwrap(), ("items", vec![uri(&target)]));
        assert_eq!(rx.try_recv().unwrap(), ("folders", vec![uri(&root)]));
        fs::remove_file(&target).unwrap();
        folders.store(true, Ordering::Relaxed);
        assert_eq!(request().await, Delivery::FolderRequested);
        assert_eq!(rx.try_recv().unwrap(), ("folders", vec![uri(&root)]));
        assert_eq!(
            fs::read_to_string(root.join("opened")).unwrap(),
            root.join("").to_string_lossy()
        );
    }

    #[test]
    fn file_uri_escapes_special_and_non_utf8_bytes() {
        let path = std::ffi::OsString::from_vec(b"/tmp/space #?%\xff.zip".to_vec());
        assert_eq!(
            uri(Path::new(&path)),
            "file:///tmp/space%20%23%3F%25%FF.zip"
        );
    }

    #[test]
    fn plan_selects_regular_file_or_uses_parent_and_rejects_inaccessible_paths() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture #.zip");
        assert_eq!(plan(&path).unwrap(), (root.path(), false));
        fs::write(&path, b"test").unwrap();
        assert_eq!(plan(&path).unwrap(), (root.path(), true));
        fs::remove_file(&path).unwrap();
        symlink(root.path().join("missing"), &path).unwrap();
        assert_eq!(plan(&path).unwrap(), (root.path(), false));
        assert!(plan(&path.join("child")).is_err());
        assert!(plan(Path::new("relative.zip")).is_err());
        assert!(plan(&root.path().join("absent/child")).is_err());
    }
}
