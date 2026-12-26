//! Resolve a real WebKit document from its host-owned GTK AccessibleId.
//! Source identities stay private. Never accept arbitrary destinations from AT.
use super::SourceBus;
use std::{
    collections::{HashSet, VecDeque},
    fs, io,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::Duration,
};
use zbus::{Connection, OwnedObjectPath, OwnedVariant, names::BusName};

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const WEB_ROOT: &str = "/org/a11y/webkit/accessible/";
const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 32;
const MAX_SOCKET_NODES: usize = 32;
type Reference = (String, OwnedObjectPath);

fn invalid() -> io::Error {
    io::Error::other("source anchor unavailable or unverified")
}

fn enqueue_bounded<T>(
    queue: &mut VecDeque<T>,
    visited: usize,
    item: T,
    limit: usize,
) -> io::Result<()> {
    // Count all discovered nodes, including those not yet visited. Checking
    // only when removing a node allows broad trees to overfill the queue.
    if visited.saturating_add(queue.len()) >= limit {
        return Err(invalid());
    }
    queue.push_back(item);
    Ok(())
}

#[derive(Clone)]
pub struct SourceEndpoint {
    address: String,
    guid: String,
    bus_id: String,
}

pub struct ResolvedSource {
    pub connection: Connection,
    pub unique_owner: String,
    pub root: OwnedObjectPath,
    pub peer_pid: u32,
    pub bus_id: String,
    pub auth_guid: String,
}

impl SourceBus {
    pub fn endpoint(&self) -> SourceEndpoint {
        SourceEndpoint {
            address: self.address().to_owned(),
            guid: self.auth_guid().to_owned(),
            bus_id: self.bus_id().to_owned(),
        }
    }
}

impl SourceEndpoint {
    pub async fn resolve(self, actual_host: u32, token: &str) -> io::Result<ResolvedSource> {
        tokio::time::timeout(
            Duration::from_secs(2),
            self.resolve_inner(actual_host, token),
        )
        .await
        .map_err(|_| invalid())?
    }

    async fn resolve_inner(self, host: u32, token: &str) -> io::Result<ResolvedSource> {
        let _suffix = token
            .strip_prefix("radiance-web-source-")
            .filter(|suffix| suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(invalid)?;
        let host_before = proc_identity(host)?;
        let bus = zbus::connection::Builder::address(
            format!("{},guid={}", self.address, self.guid).as_str(),
        )
        .build()
        .await
        .map_err(|_| invalid())?;
        let dbus = zbus::fdo::DBusProxy::new(&bus)
            .await
            .map_err(|_| invalid())?;
        if dbus.get_id().await.map_err(|_| invalid())?.as_str() != self.bus_id {
            return Err(invalid());
        }
        let registry = unique(&dbus, "org.a11y.atspi.Registry").await?;
        let desktop = (
            registry,
            OwnedObjectPath::try_from(ROOT).map_err(|_| invalid())?,
        );
        let mut apps = Vec::new();
        for child in children(&bus, &dbus, &desktop).await? {
            if peer(&dbus, &child.0).await? == host {
                apps.push(child);
            }
        }
        if apps.len() != 1 {
            return Err(invalid());
        }
        let app = apps.pop().ok_or_else(invalid)?;
        let gtk_owner = app.0.clone();
        let mut queue = VecDeque::from([(app, 0usize)]);
        let mut seen = HashSet::new();
        let mut matched = None;
        while let Some((node, depth)) = queue.pop_front() {
            if depth > MAX_DEPTH || seen.len() >= MAX_NODES || !seen.insert(node.clone()) {
                return Err(invalid());
            }
            if let Ok(id) = property::<String>(&bus, &node, "AccessibleId").await
                && id == token
            {
                if matched.is_some() {
                    return Err(invalid());
                }
                matched = Some(node.clone());
            }
            for child in children(&bus, &dbus, &node).await? {
                if child.0 != gtk_owner {
                    continue;
                }
                if parent(&bus, &dbus, &child).await? != node {
                    return Err(invalid());
                }
                enqueue_bounded(&mut queue, seen.len(), (child, depth + 1), MAX_NODES)?;
            }
        }
        let view = matched.ok_or_else(invalid)?;
        // In GTK4 WebKitWebViewBase exposes its native GtkAtSpiSocket, which
        // can resolve directly to a remote root in another source connection.
        let mut queue = VecDeque::from([(view.clone(), 0usize)]);
        let mut seen = HashSet::new();
        let mut root = None;
        while let Some((node, depth)) = queue.pop_front() {
            if depth > 4 || seen.len() >= MAX_SOCKET_NODES || !seen.insert(node.clone()) {
                return Err(invalid());
            }
            for child in children(&bus, &dbus, &node).await? {
                if parent(&bus, &dbus, &child).await? != node {
                    return Err(invalid());
                }
                if child.0 == gtk_owner {
                    enqueue_bounded(&mut queue, seen.len(), (child, depth + 1), MAX_SOCKET_NODES)?;
                } else if child.1.as_str().starts_with(WEB_ROOT) {
                    if root.is_some() {
                        return Err(invalid());
                    }
                    root = Some(child);
                }
            }
        }
        let root = root.ok_or_else(invalid)?;
        let pid = peer(&dbus, &root.0).await?;
        if !is_admitted_peer(pid, host, host_before)? {
            return Err(invalid());
        }
        // Re-read the exact opaque GTK identity after traversal. A navigation
        // may have reused this widget but must not authorize the old token.
        if property::<String>(&bus, &view, "AccessibleId").await? != token
            || dbus.get_id().await.map_err(|_| invalid())?.as_str() != self.bus_id
            || proc_identity(host)? != host_before
            || peer(&dbus, &root.0).await? != pid
        {
            return Err(invalid());
        }
        Ok(ResolvedSource {
            connection: bus,
            unique_owner: root.0,
            root: root.1,
            peer_pid: pid,
            bus_id: self.bus_id,
            auth_guid: self.guid,
        })
    }
}

async fn unique(dbus: &zbus::fdo::DBusProxy<'_>, raw: &str) -> io::Result<String> {
    let name = BusName::try_from(raw).map_err(|_| invalid())?;
    Ok(dbus
        .get_name_owner(name)
        .await
        .map_err(|_| invalid())?
        .as_str()
        .to_owned())
}
async fn peer(dbus: &zbus::fdo::DBusProxy<'_>, owner: &str) -> io::Result<u32> {
    let name = BusName::try_from(owner).map_err(|_| invalid())?;
    if dbus
        .get_connection_unix_user(name.clone())
        .await
        .map_err(|_| invalid())?
        != rustix::process::geteuid().as_raw()
    {
        return Err(invalid());
    }
    dbus.get_connection_unix_process_id(name)
        .await
        .map_err(|_| invalid())
}
async fn property<T>(bus: &Connection, node: &Reference, name: &str) -> io::Result<T>
where
    T: TryFrom<OwnedVariant>,
{
    let message = bus
        .call_method(
            Some(node.0.as_str()),
            &node.1,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(ACCESSIBLE, name),
        )
        .await
        .map_err(|_| invalid())?;
    let value: OwnedVariant = message.body().deserialize().map_err(|_| invalid())?;
    value.try_into().map_err(|_| invalid())
}
async fn children(
    bus: &Connection,
    dbus: &zbus::fdo::DBusProxy<'_>,
    node: &Reference,
) -> io::Result<Vec<Reference>> {
    let message = bus
        .call_method(
            Some(node.0.as_str()),
            &node.1,
            Some(ACCESSIBLE),
            "GetChildren",
            &(),
        )
        .await
        .map_err(|_| invalid())?;
    let raw: Vec<Reference> = message.body().deserialize().map_err(|_| invalid())?;
    if raw.len() > MAX_NODES {
        return Err(invalid());
    }
    let mut result = Vec::with_capacity(raw.len());
    for (owner, path) in raw {
        if owner.is_empty() || path.as_str() == "/org/a11y/atspi/null" {
            return Err(invalid());
        }
        result.push((unique(dbus, &owner).await?, path));
    }
    Ok(result)
}
async fn parent(
    bus: &Connection,
    dbus: &zbus::fdo::DBusProxy<'_>,
    node: &Reference,
) -> io::Result<Reference> {
    let (owner, path): Reference = property(bus, node, "Parent").await?;
    Ok((unique(dbus, &owner).await?, path))
}

/// PID identity verified only within our own process tree; use procfs to
/// distinguish real descendant proxy from unrelated same-UID processes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Proc {
    parent: u32,
    start: u64,
}
fn proc_identity(pid: u32) -> io::Result<Proc> {
    let path = PathBuf::from(format!("/proc/{pid}"));
    if fs::metadata(&path)?.uid() != rustix::process::geteuid().as_raw() {
        return Err(invalid());
    }
    let line = fs::read_to_string(path.join("stat"))?;
    let (_, rest) = line.rsplit_once(')').ok_or_else(invalid)?;
    let mut fields = rest.split_whitespace();
    let parent = fields
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)?;
    let start = fields
        .nth(17)
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)?;
    Ok(Proc { parent, start })
}
fn is_admitted_peer(pid: u32, host: u32, identity: Proc) -> io::Result<bool> {
    let exe = fs::read_link(format!("/proc/{pid}/exe"))?;
    let basename = exe.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if !matches!(basename, "xdg-dbus-proxy" | "WebKitWebProcess") {
        return Ok(false);
    }
    let meta = fs::metadata(&exe)?;
    if meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Ok(false);
    }
    let before = proc_identity(pid)?;
    let mut cursor = pid;
    for _ in 0..32 {
        if cursor == host {
            return Ok(proc_identity(host)? == identity && proc_identity(pid)? == before);
        }
        let next = proc_identity(cursor)?.parent;
        if next == cursor || next < 2 {
            return Ok(false);
        }
        cursor = next;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovered_nodes_include_pending_queue_before_enqueue() {
        let mut queue = VecDeque::from([3]);
        assert!(enqueue_bounded(&mut queue, 2, 4, 4).is_ok());
        assert!(enqueue_bounded(&mut queue, 2, 5, 4).is_err());
        assert_eq!(queue, VecDeque::from([3, 4]));
        assert_eq!(queue.pop_front(), Some(3));
        assert!(enqueue_bounded(&mut queue, 3, 5, 4).is_err());
        assert!(enqueue_bounded(&mut queue, usize::MAX, 5, 4).is_err());
        assert_eq!(queue, VecDeque::from([4]));
    }
}
