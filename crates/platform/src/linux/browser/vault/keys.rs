//! Secret Service key custody. Lookup never creates a replacement credential.
use ring::rand::{SecureRandom, SystemRandom};
use std::{collections::HashMap, future::poll_fn, io, pin::Pin, time::Duration};
use zbus::export::futures_core::Stream;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Proxy, Variant};
use zeroize::Zeroizing;

pub(super) type Key = Zeroizing<[u8; 32]>;
pub(super) type KeyId = [u8; 16];
const BUS: &str = "org.freedesktop.secrets";
const SERVICE: &str = "/org/freedesktop/secrets";
const IFACE: &str = "org.freedesktop.Secret.Service";
const TIMEOUT: Duration = Duration::from_secs(8);
const PROMPT_TIMEOUT: Duration = Duration::from_secs(60);
const INTERACTIVE_TIMEOUT: Duration = Duration::from_secs(240);
const PROMPT: &str = "org.freedesktop.Secret.Prompt";
const ITEM: &str = "org.freedesktop.Secret.Item";
const LEGACY_LABEL: &str = "Radiance browser encryption key";
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// Redacted key custody failures, with no service-provided details or secrets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyringError {
    ServiceMissing,
    NoDefaultCollection,
    Locked,
    AuthorizationDenied,
    AuthorizationTimedOut,
    Unavailable,
    KeyMissing,
}

impl std::fmt::Display for KeyringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ServiceMissing => "No Secret Service keyring is available.",
            Self::NoDefaultCollection => "The system keyring has no default collection.",
            Self::Locked => "The system keyring is locked.",
            Self::AuthorizationDenied => "Keyring authorization was cancelled or denied.",
            Self::AuthorizationTimedOut => "Keyring authorization timed out.",
            Self::Unavailable => "The system keyring could not be accessed.",
            Self::KeyMissing => {
                "The browser encryption key is missing. Existing data has not been changed."
            }
        })
    }
}

impl std::error::Error for KeyringError {}

impl From<KeyringError> for io::Error {
    fn from(error: KeyringError) -> Self {
        let kind = if error == KeyringError::KeyMissing {
            io::ErrorKind::NotFound
        } else {
            io::ErrorKind::Other
        };
        io::Error::new(kind, error)
    }
}

fn unavailable() -> io::Error {
    KeyringError::Unavailable.into()
}

fn missing() -> io::Error {
    KeyringError::KeyMissing.into()
}

fn service_error(error: zbus::Error) -> io::Error {
    if let zbus::Error::FDO(e) = &error {
        match e.as_ref() {
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_) => {
                return KeyringError::ServiceMissing.into();
            }
            zbus::fdo::Error::AccessDenied(_) => return KeyringError::AuthorizationDenied.into(),
            _ => {}
        }
    }
    if let zbus::Error::MethodError(name, _, _) = &error {
        match name.as_str() {
            "org.freedesktop.Secret.Error.IsLocked" => return KeyringError::Locked.into(),
            "org.freedesktop.DBus.Error.AccessDenied" => {
                return KeyringError::AuthorizationDenied.into();
            }
            _ => {}
        }
    }
    unavailable()
}

pub(super) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("System random source unavailable"))?;
    Ok(bytes)
}
fn id_string(id: KeyId) -> String {
    id.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An opaque identity distinguishes independent credentials without exposing
/// profile names, paths, URLs or any secret in the keyring's visible label.
fn key_label(id: KeyId, scoped: bool) -> String {
    let kind = if scoped {
        "Radiance native spool key"
    } else {
        LEGACY_LABEL
    };
    format!("{kind} [{}]", id_string(id))
}

/// Queue reservations are persistent record keys, not disposable spool keys.
fn scoped_label(id: KeyId, scope: Option<&str>) -> String {
    if scope.is_some_and(|scope| scope.starts_with("scheduled-queue-v1:")) {
        format!("Radiance scheduled queue key [{}]", id_string(id))
    } else {
        key_label(id, scope.is_some())
    }
}

fn attributes(id: KeyId) -> HashMap<&'static str, String> {
    let id = id_string(id);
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
    interactive: bool,
    operation: impl AsyncFnOnce(Connection) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let limit = if interactive {
                INTERACTIVE_TIMEOUT
            } else {
                TIMEOUT
            };
            tokio::time::timeout(limit, async {
                let connection = tokio::time::timeout(
                    TIMEOUT,
                    zbus::connection::Builder::session()
                        .method_timeout(TIMEOUT)
                        .build(),
                )
                .await
                .map_err(|_| unavailable())?
                .map_err(service_error)?;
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
        .map_err(service_error)?;
    if path.as_str() == "/" {
        return Err(unavailable());
    }
    Ok(path)
}
/// Bind the operation to one provider owner, including its prompts and results.
async fn service(connection: &Connection) -> io::Result<Proxy<'_>> {
    let bus = zbus::fdo::DBusProxy::new(connection)
        .await
        .map_err(service_error)?;
    let name = zbus::names::WellKnownName::try_from(BUS).map_err(service_error)?;
    let owner = match bus.get_name_owner(name.clone().into()).await {
        Ok(owner) => owner,
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => {
            bus.start_service_by_name(name.clone(), 0)
                .await
                .map_err(|error| service_error(error.into()))?;
            bus.get_name_owner(name.into())
                .await
                .map_err(|error| service_error(error.into()))?
        }
        Err(error) => return Err(service_error(error.into())),
    };
    Proxy::new(connection, owner, SERVICE, IFACE)
        .await
        .map_err(service_error)
}

/// Subscribe before Prompt so an immediate Completed signal cannot be lost.
/// The result is untrusted until the caller checks its expected type and identity.
async fn complete_prompt(service: &Proxy<'_>, path: OwnedObjectPath) -> io::Result<OwnedVariant> {
    if path.as_str() == "/" {
        return Err(unavailable());
    }
    let prompt = Proxy::new(
        service.connection(),
        service.destination().clone(),
        path,
        PROMPT,
    )
    .await
    .map_err(service_error)?;
    let mut completed = prompt
        .receive_signal("Completed")
        .await
        .map_err(service_error)?;
    let result = tokio::time::timeout(PROMPT_TIMEOUT, async {
        prompt
            .call::<_, _, ()>("Prompt", &("",))
            .await
            .map_err(service_error)?;
        let message = poll_fn(|cx| Pin::new(&mut completed).poll_next(cx))
            .await
            .ok_or_else(unavailable)?;
        let (dismissed, result): (bool, OwnedVariant) =
            message.body().deserialize().map_err(service_error)?;
        if dismissed {
            return Err(io::Error::from(KeyringError::AuthorizationDenied));
        }
        Ok(result)
    })
    .await;
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error))
            if error
                .get_ref()
                .and_then(|source| source.downcast_ref::<KeyringError>())
                == Some(&KeyringError::AuthorizationDenied) =>
        {
            Err(error)
        }
        result => {
            // Cancel only this operation's outstanding prompt. Never replay it.
            let _ = tokio::time::timeout(TIMEOUT, prompt.call::<_, _, ()>("Dismiss", &())).await;
            match result {
                Ok(Err(error)) => Err(error),
                Err(_) => Err(KeyringError::AuthorizationTimedOut.into()),
                Ok(Ok(_)) => unreachable!("matched successful prompt"),
            }
        }
    }
}

struct FoundItem {
    path: OwnedObjectPath,
    locked: bool,
}

async fn search(service: &Proxy<'_>, id: KeyId) -> io::Result<Option<FoundItem>> {
    let (mut unlocked, mut locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = service
        .call("SearchItems", &(attributes(id),))
        .await
        .map_err(service_error)?;
    if unlocked.len().saturating_add(locked.len()) > 1 {
        return Err(unavailable());
    }
    let item = if let Some(path) = unlocked.pop() {
        Some(FoundItem {
            path,
            locked: false,
        })
    } else {
        locked.pop().map(|path| FoundItem { path, locked: true })
    };
    if item.as_ref().is_some_and(|item| item.path.as_str() == "/") {
        return Err(unavailable());
    }
    Ok(item)
}

async fn authorize_item(service: &Proxy<'_>, item: FoundItem) -> io::Result<OwnedObjectPath> {
    if item.locked {
        let (mut unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = service
            .call("Unlock", &(vec![item.path.clone()],))
            .await
            .map_err(service_error)?;
        if prompt.as_str() != "/" {
            let result = complete_prompt(service, prompt).await?;
            unlocked.extend(Vec::<OwnedObjectPath>::try_from(result).map_err(service_error)?);
        }
        // Consent for another object cannot authorize this key. A one-shot
        // grant must be consumed on this same connection without re-prompting.
        if unlocked.iter().filter(|path| **path == item.path).count() != 1 {
            return Err(KeyringError::AuthorizationDenied.into());
        }
    }
    Ok(item.path)
}

async fn read_key(
    service: &Proxy<'_>,
    item: FoundItem,
    session_path: &OwnedObjectPath,
) -> io::Result<Key> {
    let item_path = authorize_item(service, item).await?;
    let item = Proxy::new(
        service.connection(),
        service.destination().clone(),
        item_path,
        ITEM,
    )
    .await
    .map_err(service_error)?;
    let (returned, parameters, bytes, _): Secret = item
        .call("GetSecret", &(session_path,))
        .await
        .map_err(service_error)?;
    let bytes = Zeroizing::new(bytes);
    if returned != *session_path || !parameters.is_empty() || bytes.len() != 32 {
        return Err(unavailable());
    }
    let mut key = Key::new([0; 32]);
    key.copy_from_slice(&bytes);
    Ok(key)
}

// An omitted entry is conclusive only if the provider can search every
// advertised collection. Check this rare path, not every successful lookup.
async fn find_key(service: &Proxy<'_>, id: KeyId) -> io::Result<FoundItem> {
    if let Some(found) = search(service, id).await? {
        return Ok(found);
    }
    confirm_search_authority(service).await?;
    Err(missing())
}

#[cfg(feature = "desktop")]
pub(super) fn check_present(id: KeyId) -> io::Result<()> {
    service_call(false, async move |connection| {
        let service = service(&connection).await?;
        find_key(&service, id).await.map(|_| ())
    })
}

pub(super) fn lookup(id: KeyId) -> io::Result<Key> {
    service_call(true, async move |connection| {
        let service = service(&connection).await?;
        let item = find_key(&service, id).await?;
        let session_path = session(&service).await?;
        read_key(&service, item, &session_path).await
    })
}

/// Recover only a credential matching a durable, purpose-scoped reservation.
/// No generic key enumeration, deletion, or replacement is authorized here.
#[cfg(feature = "desktop")]
pub(super) fn recover_reserved_queue(id: KeyId, scope: String) -> io::Result<Key> {
    let lookup_scope = scope.clone();
    let result = service_call(true, async move |connection| {
        let service = service(&connection).await?;
        let found = find_key(&service, id).await?;
        let mut expected: HashMap<String, String> = attributes(id)
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        expected.insert("scope".into(), lookup_scope);
        let properties = Proxy::new(
            &connection,
            service.destination().clone(),
            found.path.clone(),
            "org.freedesktop.DBus.Properties",
        )
        .await
        .map_err(service_error)?;
        async fn verify(
            properties: &Proxy<'_>,
            expected: &HashMap<String, String>,
            id: KeyId,
        ) -> io::Result<()> {
            let actual: OwnedVariant = properties
                .call("Get", &(ITEM, "Attributes"))
                .await
                .map_err(service_error)?;
            let actual: HashMap<String, String> = actual.try_into().map_err(service_error)?;
            if !scoped_attributes_match(actual, expected, id) {
                return Err(unavailable());
            }
            Ok(())
        }
        // Check scope before requesting consent and again afterwards on the
        // same authorized connection; never trust cached pre-prompt metadata.
        verify(&properties, &expected, id).await?;
        let session_path = session(&service).await?;
        let path = authorize_item(&service, found).await?;
        verify(&properties, &expected, id).await?;
        read_key(
            &service,
            FoundItem {
                path,
                locked: false,
            },
            &session_path,
        )
        .await
    });
    match result {
        Err(error)
            if error
                .get_ref()
                .and_then(|e| e.downcast_ref::<KeyringError>())
                == Some(&KeyringError::KeyMissing) =>
        {
            // find_key established absence across all available collections;
            // create_for_id rechecks authority and never replaces a match.
            create_for_id(id, Some(scope))
        }
        result => result,
    }
}

async fn default_collection<'a>(
    connection: &'a Connection,
    service: &Proxy<'a>,
) -> io::Result<Proxy<'a>> {
    let path: OwnedObjectPath = service
        .call("ReadAlias", &("default",))
        .await
        .map_err(service_error)?;
    if path.as_str() == "/" {
        return Err(KeyringError::NoDefaultCollection.into());
    }
    let collection = Proxy::new(
        connection,
        service.destination().clone(),
        path,
        "org.freedesktop.Secret.Collection",
    )
    .await
    .map_err(service_error)?;
    let locked: bool = collection
        .get_property("Locked")
        .await
        .map_err(service_error)?;
    if locked {
        return Err(KeyringError::Locked.into());
    }
    Ok(collection)
}

/// Check the required keyring session and default collection without creating
/// a credential or reading any existing secret.
pub fn check_keyring() -> io::Result<()> {
    service_call(false, async move |connection| {
        let service = service(&connection).await?;
        default_collection(&connection, &service).await?;
        session(&service).await?;
        Ok(())
    })
}

/// A new opaque credential may only be created before publishing a new record.
pub(super) fn create() -> io::Result<(KeyId, Key)> {
    let id = random()?;
    Ok((id, create_inner(id, None, false)?))
}

/// An owner may durably reserve this ID before creating its credential.
/// Additional scope identifies disposable native spools without changing
/// the lookup contract for existing encrypted records.
pub(super) fn create_for_id(id: KeyId, scope: Option<String>) -> io::Result<Key> {
    create_inner(id, scope, true)
}

fn create_inner(id: KeyId, scope: Option<String>, reserved: bool) -> io::Result<Key> {
    let key = Key::new(random()?);
    service_call(true, async move |connection| {
        let service = service(&connection).await?;
        let collection = default_collection(&connection, &service).await?;
        // A locked match is still an existing credential. Never replace it.
        if search(&service, id).await?.is_some() {
            return Err(unavailable());
        }
        // Reserved IDs can be retried after an interrupted operation. An
        // omitted search match is not evidence of absence in a locked
        // collection. Fresh random identities cannot be retries.
        if reserved {
            confirm_search_authority(&service).await?;
        }
        let session_path = session(&service).await?;
        let label = scoped_label(id, scope.as_deref());
        let mut attrs = attributes(id);
        if let Some(scope) = scope {
            attrs.insert("scope", scope);
        }
        #[cfg(feature = "desktop")]
        let queue_attributes = attrs
            .get("scope")
            .is_some_and(|scope| scope.starts_with("scheduled-queue-v1:"))
            .then(|| {
                attrs
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect::<HashMap<String, String>>()
            });
        let props = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label",
                Variant::from(label.as_str()),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Variant::from(attrs),
            ),
        ]);
        let secret = (
            &session_path,
            Vec::<u8>::new(),
            key.as_slice(),
            "application/octet-stream",
        );
        let (mut item, prompt): (OwnedObjectPath, OwnedObjectPath) = collection
            .call("CreateItem", &(props, secret, false))
            .await
            .map_err(service_error)?;
        if prompt.as_str() != "/" {
            if item.as_str() != "/" {
                return Err(unavailable());
            }
            item = OwnedObjectPath::try_from(complete_prompt(&service, prompt).await?)
                .map_err(service_error)?;
        }
        if item.as_str() == "/" {
            return Err(unavailable());
        }
        // Confirm the exact published item and its bytes before creating any
        // ciphertext. Retain the original connection's authorization.
        let found = search(&service, id).await?.ok_or_else(unavailable)?;
        if found.path != item
            || read_key(&service, found, &session_path).await?.as_slice() != key.as_slice()
        {
            return Err(unavailable());
        }
        // Confirm a persistent queue reservation's scope as well as its
        // secret value before allowing first ciphertext publication.
        #[cfg(feature = "desktop")]
        if let Some(expected) = queue_attributes {
            let properties = Proxy::new(
                &connection,
                service.destination().clone(),
                item,
                "org.freedesktop.DBus.Properties",
            )
            .await
            .map_err(service_error)?;
            let actual: OwnedVariant = properties
                .call("Get", &(ITEM, "Attributes"))
                .await
                .map_err(service_error)?;
            let actual: HashMap<String, String> = actual.try_into().map_err(service_error)?;
            if !scoped_attributes_match(actual, &expected, id) {
                return Err(unavailable());
            }
        }
        Ok(key)
    })
}

/// Secret Service providers may add readonly metadata. Recognize only the
/// exact, otherwise empty entry shape produced by KeePassXC for our binary key.
/// Never ignore arbitrary additional attributes, user data or another scope.
#[cfg(feature = "desktop")]
fn scoped_attributes_match(
    mut actual: HashMap<String, String>,
    expected: &HashMap<String, String>,
    id: KeyId,
) -> bool {
    if &actual == expected {
        return true;
    }
    let label = scoped_label(id, expected.get("scope").map(String::as_str));
    let Some(actual_label) = actual.remove("Title") else {
        return false;
    };
    if actual_label != LEGACY_LABEL && actual_label != label {
        return false;
    }
    for (name, value) in [
        ("UserName", ""),
        ("URL", ""),
        ("Notes", ""),
        ("FDO_SECRETS_CONTENT_TYPE", "application/octet-stream"),
    ] {
        if actual.remove(name).as_deref() != Some(value) {
            return false;
        }
    }
    if !actual
        .remove("Uuid")
        .is_some_and(|uuid| uuid.len() == 32 && uuid.bytes().all(|byte| byte.is_ascii_hexdigit()))
        || !actual.remove("Path").is_some_and(|path| {
            path.strip_suffix(&actual_label)
                .is_some_and(|prefix| prefix.ends_with('/'))
        })
    {
        return false;
    }
    &actual == expected
}

/// A provider may omit entries from locked collections. An absent search
/// result does not establish absence while a collection is unavailable.
async fn confirm_search_authority(service: &Proxy<'_>) -> io::Result<()> {
    let collections: Vec<OwnedObjectPath> = service
        .get_property("Collections")
        .await
        .map_err(service_error)?;
    if collections.is_empty() || collections.len() > 256 {
        return Err(unavailable());
    }
    for path in collections {
        if path.as_str() == "/" {
            return Err(unavailable());
        }
        let collection = Proxy::new(
            service.connection(),
            service.destination().clone(),
            path,
            "org.freedesktop.Secret.Collection",
        )
        .await
        .map_err(service_error)?;
        if collection
            .get_property::<bool>("Locked")
            .await
            .map_err(service_error)?
        {
            return Err(KeyringError::Locked.into());
        }
    }
    Ok(())
}

/// Retire only the explicitly scoped key of a verified disposable spool.
/// The generic key API cannot establish this authority for legacy vaults.
/// A live retirement may request provider authorization; opportunistic retry
/// is noninteractive and leaves any unconfirmed intent for another opportunity.
#[cfg(feature = "desktop")]
pub(in super::super) fn delete_scoped(
    id: KeyId,
    scope: String,
    interactive: bool,
) -> io::Result<()> {
    // Retirement is a native-spool-only operation. Persistent queue
    // reservations are never deletion authority, even with a matching ID.
    if !scope.starts_with("native-spool-v1:") {
        return Err(unavailable());
    }
    service_call(interactive, async move |connection| {
        let service = service(&connection).await?;
        let Some(found) = search(&service, id).await? else {
            return confirm_search_authority(&service).await;
        };
        if found.locked && !interactive {
            return Err(KeyringError::Locked.into());
        }
        let item = Proxy::new(
            &connection,
            service.destination().clone(),
            found.path.clone(),
            ITEM,
        )
        .await
        .map_err(service_error)?;
        let mut expected: HashMap<String, String> = attributes(id)
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        expected.insert("scope".into(), scope);
        let actual: HashMap<String, String> = item
            .get_property("Attributes")
            .await
            .map_err(service_error)?;
        if !scoped_attributes_match(actual, &expected, id) {
            return Err(unavailable());
        }
        if found.locked {
            // The scope is verified before any unlock prompt.
            authorize_item(&service, found).await?;
            // Re-query rather than reuse the pre-prompt property cache.
            let properties = Proxy::new(
                &connection,
                service.destination().clone(),
                item.path().clone(),
                "org.freedesktop.DBus.Properties",
            )
            .await
            .map_err(service_error)?;
            let actual: OwnedVariant = properties
                .call("Get", &(ITEM, "Attributes"))
                .await
                .map_err(service_error)?;
            let actual: HashMap<String, String> = actual.try_into().map_err(service_error)?;
            if !scoped_attributes_match(actual, &expected, id) {
                return Err(unavailable());
            }
        }
        let prompt: OwnedObjectPath = item.call("Delete", &()).await.map_err(service_error)?;
        if prompt.as_str() != "/" {
            if !interactive {
                // Revoke the uninvoked prompt; background cleanup never asks
                // the user to authorize a deletion.
                if let Ok(proxy) =
                    Proxy::new(&connection, service.destination().clone(), prompt, PROMPT).await
                {
                    let _ = proxy.call::<_, _, ()>("Dismiss", &()).await;
                }
                return Err(unavailable());
            }
            complete_prompt(&service, prompt).await?;
        }
        if search(&service, id).await?.is_some() {
            return Err(unavailable());
        }
        Ok(())
    })
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn distinct_key_labels_and_legacy_scoped_metadata() {
        let id = [7; 16];
        assert_ne!(key_label(id, false), key_label([8; 16], false));
        assert_ne!(key_label(id, false), key_label(id, true));
        let mut expected: HashMap<String, String> = attributes(id)
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        expected.insert("scope".into(), "native-spool-v1:fixture:11".into());
        assert!(scoped_attributes_match(expected.clone(), &expected, id));
        for label in [LEGACY_LABEL.to_owned(), key_label(id, true)] {
            let mut actual = expected.clone();
            for (key, value) in [
                ("Title", label.clone()),
                ("Path", format!("/test/{label}")),
                ("Uuid", "a".repeat(32)),
                ("UserName", String::new()),
                ("URL", String::new()),
                ("Notes", String::new()),
                (
                    "FDO_SECRETS_CONTENT_TYPE",
                    "application/octet-stream".into(),
                ),
            ] {
                actual.insert(key.into(), value);
            }
            assert!(scoped_attributes_match(actual.clone(), &expected, id));
            actual.insert("Title".into(), key_label([8; 16], true));
            assert!(!scoped_attributes_match(actual, &expected, id));
        }
    }

    #[test]
    #[ignore = "requires isolated Secret Service with an auxiliary locked collection"]
    fn hidden_collection_does_not_authorize_missing_key_recovery() {
        crate::linux::browser::storage::assert_isolated_keyring();
        assert_eq!(
            std::env::var("RADIANCE_TEST_KEYRING_FAILURE").as_deref(),
            Ok("aux-locked")
        );
        check_keyring().unwrap(); // the default collection is open
        let id = random().unwrap();
        for err in [
            check_present(id).unwrap_err(),
            lookup(id).unwrap_err(),
            create_for_id(id, Some("native-spool-v1:fixture:reserved".into())).unwrap_err(),
        ] {
            assert_eq!(
                err.get_ref()
                    .and_then(|error| error.downcast_ref::<KeyringError>()),
                Some(&KeyringError::Locked)
            );
        }
    }

    #[test]
    #[ignore = "requires isolated Secret Service with explicit fixture marker"]
    fn interactive_keyring_roundtrip_and_denial() {
        crate::linux::browser::storage::assert_isolated_keyring();
        check_keyring().unwrap();
        let mode = std::env::var("RADIANCE_TEST_KEYRING_PROMPT").unwrap_or_default();
        let id = random().unwrap();
        let error = |err: io::Error| {
            err.get_ref()
                .and_then(|source| source.downcast_ref::<KeyringError>())
                .copied()
        };
        match mode.as_str() {
            "deny-create" => {
                assert_eq!(
                    error(create_for_id(id, None).unwrap_err()),
                    Some(KeyringError::AuthorizationDenied)
                );
                assert_eq!(
                    error(lookup(id).unwrap_err()),
                    Some(KeyringError::KeyMissing)
                );
                assert!(super::super::seal_record("fixture", None, b"synthetic").is_err());
            }
            "wrong-item" => {
                assert_eq!(
                    error(create_for_id(id, None).unwrap_err()),
                    Some(KeyringError::Unavailable)
                );
            }
            "deny-unlock" | "wrong-unlock" => {
                create_for_id(id, None).unwrap();
                assert_eq!(
                    error(lookup(id).unwrap_err()),
                    Some(KeyringError::AuthorizationDenied)
                );
                assert_eq!(
                    error(create_for_id(id, None).unwrap_err()),
                    Some(KeyringError::Unavailable)
                );
            }
            "" | "allow" => {
                let secret = create_for_id(id, None).unwrap();
                assert_eq!(lookup(id).unwrap().as_slice(), secret.as_slice());
                assert_eq!(
                    error(create_for_id(id, None).unwrap_err()),
                    Some(KeyringError::Unavailable)
                );
                let payload = b"synthetic encrypted browser record";
                let encoded = super::super::seal_record("fixture", None, payload).unwrap();
                assert!(!encoded.windows(payload.len()).any(|part| part == payload));
                assert_eq!(
                    super::super::open_record("fixture", &encoded)
                        .unwrap()
                        .as_slice(),
                    payload
                );
                let updated =
                    super::super::seal_record("fixture", Some(&encoded), b"updated").unwrap();
                assert_eq!(&encoded[..24], &updated[..24]);
                assert_eq!(
                    super::super::open_record("fixture", &updated)
                        .unwrap()
                        .as_slice(),
                    b"updated"
                );
            }
            _ => panic!("unexpected fixture mode"),
        }
    }

    #[test]
    #[ignore = "requires isolated synthetic Secret Service (tools/bash/verification/test-browser-vault.sh)"]
    fn scoped_native_keys_are_retired_exactly_without_deleting_legacy_credentials() {
        crate::linux::browser::storage::assert_isolated_keyring();
        let scope = "native-spool-v1:fixture:11".to_owned();
        let id = random().unwrap();
        let key = create_for_id(id, Some(scope.clone())).unwrap();
        if std::env::var("RADIANCE_TEST_KEYRING_PROMPT").as_deref() == Ok("scoped-delete-denied") {
            let error = delete_scoped(id, scope, true).unwrap_err();
            assert_eq!(
                error
                    .get_ref()
                    .and_then(|source| source.downcast_ref::<KeyringError>()),
                Some(&KeyringError::AuthorizationDenied)
            );
            assert_eq!(lookup(id).unwrap().as_slice(), key.as_slice());
            return;
        }
        let (legacy, _) = create().unwrap();
        let other_id = random().unwrap();
        create_for_id(other_id, Some("native-spool-v1:fixture:12".to_owned())).unwrap();
        assert!(delete_scoped(legacy, scope.clone(), true).is_err());
        assert!(delete_scoped(other_id, scope.clone(), true).is_err());
        assert!(lookup(legacy).is_ok());
        assert!(lookup(other_id).is_ok());
        if std::env::var("RADIANCE_TEST_KEYRING_PROMPT").as_deref() == Ok("scoped-delete") {
            assert!(delete_scoped(id, scope.clone(), false).is_err());
            assert!(lookup(id).is_ok());
        }
        delete_scoped(id, scope.clone(), true).unwrap();
        assert_eq!(lookup(id).unwrap_err().kind(), io::ErrorKind::NotFound);
        delete_scoped(id, scope, true).unwrap();
        assert!(lookup(legacy).is_ok());
        assert!(lookup(other_id).is_ok());
    }
}
