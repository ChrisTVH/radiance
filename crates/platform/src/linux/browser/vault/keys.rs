//! Secret Service key custody. Lookup never creates a replacement credential.
use ring::rand::{SecureRandom, SystemRandom};
use std::{collections::HashMap, io, time::Duration};
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Proxy, Variant};
use zeroize::Zeroizing;

pub(super) type Key = Zeroizing<[u8; 32]>;
pub(super) type KeyId = [u8; 16];
const BUS: &str = "org.freedesktop.secrets";
const SERVICE: &str = "/org/freedesktop/secrets";
const IFACE: &str = "org.freedesktop.Secret.Service";
const TIMEOUT: Duration = Duration::from_secs(8);
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

fn unavailable() -> io::Error {
    io::Error::other(
        "Browser keyring is unavailable or locked. Unlock the system keyring and try again.",
    )
}
fn missing() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "Browser encryption key is missing. Restore the matching key from backup; existing data has not been changed.",
    )
}
pub(super) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("System random source unavailable"))?;
    Ok(bytes)
}
fn attributes(id: KeyId) -> HashMap<&'static str, String> {
    let id = id.iter().map(|byte| format!("{byte:02x}")).collect();
    HashMap::from([
        ("application", "radiance".to_owned()),
        ("kind", "browser-vault-v1".to_owned()),
        ("id", id),
    ])
}

/// Run on a dedicated worker so callers can use this from either GTK or Tokio.
/// D-Bus plain transport is scoped to the user's local session bus; the keyring
/// provides at-rest custody, not isolation from processes of the same user.
fn service_call<T: Send + 'static>(
    operation: impl AsyncFnOnce(Connection) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, async {
                let connection = Connection::session().await.map_err(|_| unavailable())?;
                operation(connection).await
            })
            .await
            .map_err(|_| unavailable())?
        })
    })
    .join()
    .map_err(|_| unavailable())?
}

async fn session(service: &Proxy<'_>) -> io::Result<OwnedObjectPath> {
    let (_, path): (OwnedVariant, OwnedObjectPath) = service
        .call("OpenSession", &("plain", Variant::from("")))
        .await
        .map_err(|_| unavailable())?;
    if path.as_str() == "/" {
        return Err(unavailable());
    }
    Ok(path)
}
async fn search(service: &Proxy<'_>, id: KeyId) -> io::Result<Option<OwnedObjectPath>> {
    let (mut unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = service
        .call("SearchItems", &(attributes(id),))
        .await
        .map_err(|_| unavailable())?;
    if !locked.is_empty() || unlocked.len() > 1 {
        return Err(unavailable());
    }
    Ok(unlocked.pop())
}

pub(super) fn lookup(id: KeyId) -> io::Result<Key> {
    service_call(async move |connection| {
        let service = Proxy::new(&connection, BUS, SERVICE, IFACE)
            .await
            .map_err(|_| unavailable())?;
        let item_path = search(&service, id).await?.ok_or_else(missing)?;
        let session_path = session(&service).await?;
        let item = Proxy::new(&connection, BUS, item_path, "org.freedesktop.Secret.Item")
            .await
            .map_err(|_| unavailable())?;
        let (returned, parameters, bytes, _): Secret = item
            .call("GetSecret", &(&session_path,))
            .await
            .map_err(|_| unavailable())?;
        let bytes = Zeroizing::new(bytes);
        if returned != session_path || !parameters.is_empty() || bytes.len() != 32 {
            return Err(unavailable());
        }
        let mut key = Key::new([0; 32]);
        key.copy_from_slice(&bytes);
        Ok(key)
    })
}

/// A new opaque credential may only be created before publishing a new record.
pub(super) fn create() -> io::Result<(KeyId, Key)> {
    let id = random()?;
    Ok((id, create_for_id(id, None)?))
}

/// An owner may durably reserve this ID before creating its credential.
/// Additional scope identifies disposable native spools without changing
/// the lookup contract for existing encrypted records.
pub(super) fn create_for_id(id: KeyId, scope: Option<String>) -> io::Result<Key> {
    let key = Key::new(random()?);
    let to_store = key.clone();
    service_call(async move |connection| {
        let service = Proxy::new(&connection, BUS, SERVICE, IFACE)
            .await
            .map_err(|_| unavailable())?;
        if search(&service, id).await?.is_some() {
            return Err(unavailable());
        }
        let collection_path: OwnedObjectPath = service
            .call("ReadAlias", &("default",))
            .await
            .map_err(|_| unavailable())?;
        if collection_path.as_str() == "/" {
            return Err(unavailable());
        }
        let collection = Proxy::new(
            &connection,
            BUS,
            collection_path,
            "org.freedesktop.Secret.Collection",
        )
        .await
        .map_err(|_| unavailable())?;
        let locked: bool = collection
            .get_property("Locked")
            .await
            .map_err(|_| unavailable())?;
        if locked {
            return Err(unavailable());
        }
        let session_path = session(&service).await?;
        let mut attrs = attributes(id);
        if let Some(scope) = scope {
            attrs.insert("scope", scope);
        }
        let props = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label",
                Variant::from("Radiance browser encryption key"),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Variant::from(attrs),
            ),
        ]);
        let secret = (
            &session_path,
            Vec::<u8>::new(),
            to_store.as_slice(),
            "application/octet-stream",
        );
        let (item, prompt): (OwnedObjectPath, OwnedObjectPath) = collection
            .call("CreateItem", &(props, secret, false))
            .await
            .map_err(|_| unavailable())?;
        if item.as_str() == "/" || prompt.as_str() != "/" {
            return Err(unavailable());
        }
        Ok(())
    })?;
    // Confirm the credential is available before publishing ciphertext.
    if lookup(id)?.as_slice() != key.as_slice() {
        return Err(unavailable());
    }
    Ok(key)
}

/// Retire only the explicitly scoped key of a verified disposable spool.
/// The generic key API cannot establish this authority for legacy vaults.
#[cfg(feature = "desktop")]
pub(in super::super) fn delete_scoped(id: KeyId, scope: String) -> io::Result<()> {
    service_call(async move |connection| {
        let service = Proxy::new(&connection, BUS, SERVICE, IFACE)
            .await
            .map_err(|_| unavailable())?;
        let Some(item_path) = search(&service, id).await? else {
            return Ok(());
        };
        let item = Proxy::new(&connection, BUS, item_path, "org.freedesktop.Secret.Item")
            .await
            .map_err(|_| unavailable())?;
        let actual: HashMap<String, String> = item
            .get_property("Attributes")
            .await
            .map_err(|_| unavailable())?;
        let mut expected: HashMap<String, String> = attributes(id)
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        expected.insert("scope".into(), scope);
        if actual != expected {
            return Err(unavailable());
        }
        let prompt: OwnedObjectPath = item.call("Delete", &()).await.map_err(|_| unavailable())?;
        if prompt.as_str() != "/" || search(&service, id).await?.is_some() {
            return Err(unavailable());
        }
        Ok(())
    })
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
    fn scoped_native_keys_are_retired_exactly_without_deleting_legacy_credentials() {
        crate::linux::browser::storage::assert_isolated_keyring();
        let scope = "native-spool-v1:fixture:11".to_owned();
        let id = random().unwrap();
        create_for_id(id, Some(scope.clone())).unwrap();
        let (legacy, _) = create().unwrap();
        let other_id = random().unwrap();
        create_for_id(other_id, Some("native-spool-v1:fixture:12".to_owned())).unwrap();
        assert!(delete_scoped(legacy, scope.clone()).is_err());
        assert!(delete_scoped(other_id, scope.clone()).is_err());
        assert!(lookup(legacy).is_ok());
        assert!(lookup(other_id).is_ok());
        delete_scoped(id, scope.clone()).unwrap();
        assert_eq!(lookup(id).unwrap_err().kind(), io::ErrorKind::NotFound);
        delete_scoped(id, scope).unwrap();
        assert!(lookup(legacy).is_ok());
        assert!(lookup(other_id).is_ok());
    }
}
