//! Bounded broker spike. No ambient bus selection and no public control API.
//! The private host controller must supply validated, current anchor identity.
//! Incomplete: see README for unsupported semantics and integration barriers.
#![forbid(unsafe_code)]

mod cache;
mod collection;
mod delta;
mod document;
mod focus_probe;
pub mod model;
pub mod production_policy;
mod text;
mod watch;
use self::model::{Authority, Gate, Geometry, Rect, Stamp};
pub use self::watch::SourceWatch;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};
use zbus::{
    Connection, DynamicType, Message, OwnedObjectPath, OwnedVariant, Variant, export::serde, fdo,
    interface,
};

const A: &str = "org.a11y.atspi.Accessible";
const C: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const PREFIX: &str = "/org/a11y/radiance/bridge";
const NULL: &str = "/org/a11y/atspi/null";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 64;
const MAX_BODY: usize = 128 * 1024;
const RPC: Duration = Duration::from_millis(700);
// Bound a complete ordinary public read, not only each native RPC.
const PUBLIC_READ: Duration = Duration::from_secs(3);
const BUILD: Duration = Duration::from_secs(15);

// AT-SPI enum indices, not bit masks; verified against atspi-common 0.13.0.
const STATE_DEFUNCT: usize = 6;
const STATE_EDITABLE: usize = 7;
const STATE_ENABLED: usize = 8;
const STATE_FOCUSABLE: usize = 11;
const STATE_FOCUSED: usize = 12;
const STATE_SENSITIVE: usize = 24;
const STATE_SHOWING: usize = 25;
const STATE_VISIBLE: usize = 30;

pub type PublicRef = (String, OwnedObjectPath);
type RawRef = (String, OwnedObjectPath);
type Result<T> = std::result::Result<T, fdo::Error>;
fn unavailable() -> fdo::Error {
    fdo::Error::UnknownObject("Unavailable accessibility object".into())
}
fn unsupported() -> fdo::Error {
    fdo::Error::NotSupported("Not supported by this accessibility broker".into())
}
fn invalid() -> fdo::Error {
    fdo::Error::InvalidArgs("Invalid accessibility request".into())
}
fn fixed_path(s: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(s).expect("constant path")
}
fn null() -> PublicRef {
    (String::new(), fixed_path(NULL))
}
fn structural_focus_wrapper(role: u32) -> bool {
    matches!(role, 20 | 49 | 82 | 95)
}
fn bit(state: &[u32], index: usize) -> bool {
    state
        .get(index / 32)
        .is_some_and(|n| n & (1 << (index % 32)) != 0)
}
fn clear(state: &mut [u32], index: usize) {
    if let Some(w) = state.get_mut(index / 32) {
        *w &= !(1 << (index % 32));
    }
}

/// This is a record of already authenticated host-control metadata, never
/// accepted from public D-Bus. Authoritative PID lineage and tab/root choice
/// are responsibilities of the private host protocol.
pub struct VerifiedAnchor {
    host: u64,
    owner: String,
    root: OwnedObjectPath,
    peer_pid: u32,
    bus_guid: String,
    bus_id: String,
}
impl VerifiedAnchor {
    /// Read the actual native WINDOW anchor from this authenticated private
    /// owner. Caller must pair with same SourceQuery geometry generation and
    /// actual Iced painted web viewport; never use estimated GTK dimensions.
    pub async fn root_window_bounds(&self, source: &Connection) -> Result<Rect> {
        if source.server_guid().as_str() != self.bus_guid {
            return Err(unavailable());
        }
        let id: String = decode(
            &bounded(source.call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetId",
                &(),
            ))
            .await?,
        )?;
        let pid: u32 = decode(
            &bounded(source.call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetConnectionUnixProcessID",
                &(self.owner.as_str(),),
            ))
            .await?,
        )?;
        if id != self.bus_id || pid != self.peer_pid {
            return Err(unavailable());
        }
        let (bounds,): ((i32, i32, i32, i32),) = decode(
            &bounded(source.call_method(
                Some(self.owner.as_str()),
                self.root.as_str(),
                Some(C),
                "GetExtents",
                &(1_u32,),
            ))
            .await?,
        )?;
        let bounds = Rect::from_tuple(bounds);
        bounds.visible().then_some(bounds).ok_or_else(unavailable)
    }

    pub async fn authenticate(
        source: &Connection,
        host: u64,
        expected_bus_guid: &str,
        expected_bus_id: &str,
        owner: String,
        root: OwnedObjectPath,
        expected_peer_pid: u32,
    ) -> Result<Self> {
        if host == 0
            || expected_peer_pid == 0
            || zbus::names::OwnedUniqueName::try_from(owner.clone()).is_err()
            || !owner.starts_with(':')
            || owner.len() > 128
            || root.as_str().len() > 512
            || !root.as_str().starts_with("/org/a11y/webkit/accessible/")
            || source.server_guid().as_str() != expected_bus_guid
        {
            return Err(invalid());
        }
        let reply = bounded(source.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetConnectionUnixProcessID",
            &(owner.as_str(),),
        ))
        .await?;
        let pid: u32 = decode(&reply)?;
        let bus_id: String = decode(
            &bounded(source.call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetId",
                &(),
            ))
            .await?,
        )?;
        if pid != expected_peer_pid || bus_id != expected_bus_id {
            return Err(unavailable());
        }
        Ok(Self {
            host,
            owner,
            root,
            peer_pid: pid,
            bus_guid: expected_bus_guid.into(),
            bus_id,
        })
    }
}

async fn bounded<F, T>(future: F) -> Result<T>
where
    F: std::future::Future<Output = zbus::Result<T>>,
{
    tokio::time::timeout(RPC, future)
        .await
        .map_err(|_| unavailable())?
        .map_err(|error| match error {
            zbus::Error::FDO(e) if matches!(*e, fdo::Error::NotSupported(_)) => unsupported(),
            zbus::Error::MethodError(name, _, _)
                if name.as_str() == "org.freedesktop.DBus.Error.NotSupported" =>
            {
                unsupported()
            }
            _ => unavailable(),
        })
}
fn decode<T>(message: &Message) -> Result<T>
where
    T: for<'de> serde::Deserialize<'de> + zbus::zvariant::Type,
{
    if message.body().len() > MAX_BODY {
        return Err(unavailable());
    }
    message.body().deserialize().map_err(|_| unavailable())
}

/// Connect the exact transport attested by the native AccessKit anchor.
pub async fn connect_attested_public(
    address: &str,
    server_guid: &str,
    bus_id: &str,
    owner: &str,
    pid: u32,
    uid: u32,
) -> Result<Connection> {
    if !address.starts_with("unix:")
        || address.contains(';')
        || address.len() > 4096
        || pid == 0
        || zbus::names::OwnedUniqueName::try_from(owner.to_owned()).is_err()
    {
        return Err(invalid());
    }
    let connection = bounded(zbus::connection::Builder::address(address).build()).await?;
    if connection.server_guid().as_str() != server_guid {
        return Err(unavailable());
    }
    let id: String = decode(
        &bounded(connection.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetId",
            &(),
        ))
        .await?,
    )?;
    if id != bus_id {
        return Err(unavailable());
    }
    let credential: zbus::fdo::ConnectionCredentials = decode(
        &bounded(connection.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetConnectionCredentials",
            &(owner,),
        ))
        .await?,
    )?;
    if credential.process_id() != Some(pid) || credential.unix_user_id() != Some(uid) {
        return Err(unavailable());
    }
    Ok(connection)
}
pub fn public_reference(owner: &str, path: &str) -> Result<PublicRef> {
    if zbus::names::OwnedUniqueName::try_from(owner.to_owned()).is_err()
        || !path.starts_with("/org/a11y/atspi/accessible/")
        || path.len() > 512
    {
        return Err(invalid());
    }
    Ok((
        owner.to_owned(),
        OwnedObjectPath::try_from(path).map_err(|_| invalid())?,
    ))
}
/// Deliberately conservative spike policy. A real web accessibility policy
/// needs explicit review before authorizing arbitrary page-provided labels.
#[derive(Default, Clone)]
pub struct LabelPolicy {
    allowed: BTreeSet<String>,
}
impl LabelPolicy {
    pub fn known(values: impl IntoIterator<Item = String>) -> Self {
        Self {
            allowed: values
                .into_iter()
                .take(MAX_NODES)
                .filter(|s| s.len() <= 1024 && !s.chars().any(char::is_control))
                .collect(),
        }
    }
    fn label(&self, name: String, role: u32) -> String {
        if role != 40 && name.len() <= 1024 && self.allowed.contains(&name) {
            name
        } else {
            String::new()
        }
    }
}

#[derive(Clone)]
struct Click {
    index: i32,
    source_name: String,
}
#[derive(Clone)]
struct Node {
    source: OwnedObjectPath,
    parent: Option<u32>,
    children: Vec<u32>,
    expanded: bool,
    role: u32,
    state: Vec<u32>,
    rect: Option<Rect>,
    click: Option<Click>,
    text: Option<text::TextGrant>,
    native_text: bool,
    document: bool,
    collection: bool,
    locale: Option<String>,
    native_hypertext: bool,
    native_hyperlink: bool,
    hypertext: Option<Vec<u32>>,
    link: Option<(u32, i32, i32, i16)>,
}
#[derive(Default)]
struct State {
    gate: Gate,
    ready: bool,
    monitor_serial: u64,
    monitor_armed: bool,
    monitor_busy: bool,
    announced_focus: Option<u32>,
    witness: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    nodes: BTreeMap<u32, Node>,
    policy: Option<OwnedContentPolicy>,
    next_id: u32,
    dirty: HashSet<u32>,
    geometry: Option<Geometry>,
    parent: Option<PublicRef>,
    application: Option<PublicRef>,
}
impl State {
    fn stamp(&self, action: bool) -> Option<Stamp> {
        self.witness
            .as_ref()
            .filter(|w| w())
            .and_then(|_| self.gate.stamp(action))
    }
    fn current(&self, stamp: Stamp, action: bool) -> bool {
        self.witness.as_ref().is_some_and(|w| w()) && self.gate.current(stamp, action)
    }
    fn watch_armed(&self, serial: u64) -> bool {
        self.monitor_armed && self.monitor_serial == serial
    }

    /// A live publication that fails independently must retire its watch so
    /// the controller removes the native graft. The initial publish calls
    /// revoke before installing a new gate: do not disarm that empty monitor.
    fn invalidate_publication(&mut self) -> bool {
        let wake = self.ready && self.monitor_armed;
        if wake {
            self.monitor_armed = false;
        }
        self.gate.revoke();
        self.witness = None;
        self.ready = false;
        self.nodes.clear();
        self.announced_focus = None;
        self.policy = None;
        self.next_id = 0;
        self.dirty.clear();
        self.geometry = None;
        self.parent = None;
        self.application = None;
        wake
    }
}
struct Core {
    source: Connection,
    public: Connection,
    anchor: VerifiedAnchor,
    state: Mutex<State>,
    // Bounded RPC admission; source sends are serialized so revoke ACK is a
    // definitive boundary, even if the authorized source action was delayed.
    dispatch: AsyncMutex<()>,
    read_dispatch: AsyncMutex<()>,
    ingress: Semaphore,
    focus_wakeup: tokio::sync::Notify,
    focus_probe_pending: std::sync::atomic::AtomicBool,
    refresh_dispatch: AsyncMutex<()>,
    lifecycle: AsyncMutex<Vec<(OwnedObjectPath, bool, bool, u8)>>,
}

fn public_path(epoch: u64, id: u32) -> OwnedObjectPath {
    OwnedObjectPath::try_from(format!("{PREFIX}/e{epoch}/n{id}")).expect("generated path")
}
fn local_ref(core: &Core, epoch: u64, id: u32) -> PublicRef {
    (
        core.public
            .unique_name()
            .expect("public message bus")
            .as_str()
            .into(),
        public_path(epoch, id),
    )
}
impl Core {
    async fn register(
        self: &Arc<Self>,
        epoch: u64,
        id: u32,
        node: &Node,
        objects: &mut Vec<(OwnedObjectPath, bool, bool, u8)>,
    ) -> Result<()> {
        let path = public_path(epoch, id);
        let obj = Object {
            core: self.clone(),
            epoch,
            id,
        };
        let server = self.public.object_server();
        // Register each interface separately, recording every successful
        // registration so revoke can remove partial publications.
        server
            .at(path.as_str(), Accessible(obj.clone()))
            .await
            .map_err(|_| unavailable())?;
        objects.push((path.clone(), false, false, 0));
        if node.rect.is_some() {
            server
                .at(path.as_str(), Component(obj.clone()))
                .await
                .map_err(|_| unavailable())?;
            objects.last_mut().expect("registered").1 = true;
        }
        if node.click.is_some() {
            server
                .at(path.as_str(), Actions(obj.clone()))
                .await
                .map_err(|_| unavailable())?;
            objects.last_mut().expect("registered").2 = true;
        }
        if node.text.is_some() {
            server
                .at(path.as_str(), text::ReadText(obj.clone()))
                .await
                .map_err(|_| unavailable())?;
            objects.last_mut().expect("registered").3 |= 1;
        }
        if node.document {
            server
                .at(path.as_str(), document::ReadDocument(obj.clone()))
                .await
                .map_err(|_| unavailable())?;
            objects.last_mut().expect("registered").3 |= 2;
        }
        if node.collection {
            server
                .at(path.as_str(), collection::Collection(obj.clone()))
                .await
                .map_err(|_| unavailable())?;
            objects.last_mut().expect("registered").3 |= 16;
        }
        if node.hypertext.is_some() {
            server
                .at(path.as_str(), document::ReadHypertext(obj.clone()))
                .await
                .map_err(|_| unavailable())?;
            objects.last_mut().expect("registered").3 |= 4;
        }
        if node.link.is_some() {
            server
                .at(path.as_str(), document::ReadHyperlink(obj))
                .await
                .map_err(|_| unavailable())?;
            objects.last_mut().expect("registered").3 |= 8;
        }
        Ok(())
    }
}
impl Core {
    async fn rpc<F, T>(&self, stamp: Stamp, action: bool, future: F) -> Result<T>
    where
        F: std::future::Future<Output = zbus::Result<T>>,
    {
        let _read = if action {
            None
        } else {
            Some(
                tokio::time::timeout(RPC, self.read_dispatch.lock())
                    .await
                    .map_err(|_| unavailable())?,
            )
        };
        {
            let state = self.state.lock().expect("broker state");
            if !state.current(stamp, action) || action && !state.ready {
                return Err(unavailable());
            }
        }
        let result = bounded(future).await;
        {
            let state = self.state.lock().expect("broker state");
            if !state.current(stamp, action) || action && !state.ready {
                return Err(unavailable());
            }
        }
        result
    }
    async fn call<B: serde::Serialize + DynamicType>(
        &self,
        stamp: Stamp,
        action: bool,
        path: &OwnedObjectPath,
        iface: &str,
        method: &str,
        body: &B,
    ) -> Result<Message> {
        if path.as_str().len() > 512 {
            return Err(unavailable());
        }
        // Unique owner only. Never use a destination or method from public
        // arguments, introspection or the returned source object.
        self.rpc(
            stamp,
            action,
            self.source.call_method(
                Some(self.anchor.owner.as_str()),
                path.as_str(),
                Some(iface),
                method,
                body,
            ),
        )
        .await
    }
    async fn source_ref(&self, stamp: Stamp, action: bool, raw: RawRef) -> Result<OwnedObjectPath> {
        let (owner, path) = raw;
        if owner.len() > 128 || path.as_str().len() > 512 {
            return Err(unavailable());
        }
        let owner = if owner.starts_with(':') {
            owner
        } else {
            let msg = self
                .rpc(
                    stamp,
                    action,
                    self.source.call_method(
                        Some("org.freedesktop.DBus"),
                        "/org/freedesktop/DBus",
                        Some("org.freedesktop.DBus"),
                        "GetNameOwner",
                        &(owner.as_str(),),
                    ),
                )
                .await?;
            decode::<String>(&msg)?
        };
        if owner != self.anchor.owner
            || path.as_str() == NULL
            || !path.as_str().starts_with("/org/a11y/atspi/accessible/")
                && !path.as_str().starts_with("/org/a11y/webkit/accessible/")
        {
            return Err(unavailable());
        }
        Ok(path)
    }
    async fn property(
        &self,
        stamp: Stamp,
        action: bool,
        path: &OwnedObjectPath,
        iface: &str,
        property: &str,
    ) -> Result<OwnedVariant> {
        decode(
            &self
                .call(stamp, action, path, PROPS, "Get", &(iface, property))
                .await?,
        )
    }
    async fn parent_path(
        &self,
        stamp: Stamp,
        action: bool,
        path: &OwnedObjectPath,
    ) -> Result<OwnedObjectPath> {
        let variant = self.property(stamp, action, path, A, "Parent").await?;
        // Round-trip only this exact (so) type, never generic nested data.
        let raw: RawRef = variant.try_into().map_err(|_| unavailable())?;
        self.source_ref(stamp, action, raw).await
    }
    async fn rect(&self, stamp: Stamp, action: bool, path: &OwnedObjectPath) -> Result<Rect> {
        let tuple: ((i32, i32, i32, i32),) = decode(
            &self
                .call(stamp, action, path, C, "GetExtents", &(1_u32,))
                .await?,
        )?;
        let r = Rect::from_tuple(tuple.0);
        if !r.valid() {
            return Err(unavailable());
        }
        Ok(r)
    }
    async fn read_state(
        &self,
        stamp: Stamp,
        action: bool,
        path: &OwnedObjectPath,
    ) -> Result<Vec<u32>> {
        let s: Vec<u32> = decode(&self.call(stamp, action, path, A, "GetState", &()).await?)?;
        if s.len() != 2 || bit(&s, STATE_DEFUNCT) {
            return Err(unavailable());
        }
        Ok(s)
    }
    fn invalidate(&self) {
        let wake = self
            .state
            .lock()
            .expect("broker state")
            .invalidate_publication();
        if wake {
            self.focus_wakeup.notify_one();
        }
    }
    fn get(&self, epoch: u64, id: u32, action: bool) -> Result<(Stamp, Node, Geometry)> {
        let s = self.state.lock().expect("broker state");
        let stamp = s
            .stamp(action)
            .filter(|st| st.epoch == epoch)
            .ok_or_else(unavailable)?;
        if !s.ready {
            return Err(unavailable());
        }
        let mut parent = s.nodes.get(&id).ok_or_else(unavailable)?.parent;
        for _ in 0..=32 {
            if let Some(p) = parent {
                if s.dirty.contains(&p) {
                    return Err(unavailable());
                }
                parent = s.nodes.get(&p).ok_or_else(unavailable)?.parent;
            } else {
                break;
            }
        }
        if parent.is_some() {
            return Err(unavailable());
        }
        Ok((
            stamp,
            s.nodes.get(&id).ok_or_else(unavailable)?.clone(),
            s.geometry.ok_or_else(unavailable)?,
        ))
    }
    fn current(&self, stamp: Stamp, action: bool) -> bool {
        let s = self.state.lock().expect("broker state");
        s.ready && s.current(stamp, action)
    }
    fn available(&self, epoch: u64, id: u32) -> Result<bool> {
        let (stamp, node, geom) = self.get(epoch, id, false)?;
        Ok(node.click.is_some()
            && node
                .rect
                .and_then(|r| geom.painted(r))
                .is_some_and(Rect::visible)
            && bit(&node.state, STATE_ENABLED)
            && bit(&node.state, STATE_SENSITIVE)
            && self
                .state
                .lock()
                .expect("broker state")
                .current(stamp, true))
    }
    // Revalidate the node's full admitted parent chain after any await. A
    // topology change fails closed and requires a fresh publication.
    async fn check_ancestry(&self, stamp: Stamp, id: u32, action: bool) -> Result<()> {
        let chain = {
            let s = self.state.lock().expect("broker state");
            if !s.current(stamp, action) || !s.ready {
                return Err(unavailable());
            }
            let mut chain = Vec::new();
            let mut current = Some(id);
            while let Some(n) = current {
                let record = s.nodes.get(&n).ok_or_else(unavailable)?;
                if chain.len() >= 32 {
                    return Err(unavailable());
                }
                current = record.parent;
                chain.push(record.clone());
            }
            if chain.last().is_none_or(|r| r.source != self.anchor.root) {
                return Err(unavailable());
            }
            chain
        };
        for (i, record) in chain.iter().enumerate() {
            let state = self.read_state(stamp, action, &record.source).await?;
            let role: u32 = decode(
                &self
                    .call(stamp, action, &record.source, A, "GetRole", &())
                    .await?,
            )?;
            if role != record.role
                || bit(&state, STATE_EDITABLE) != bit(&record.state, STATE_EDITABLE)
            {
                return Err(unavailable());
            }
            if let Some(parent) = chain.get(i + 1)
                && (self.parent_path(stamp, action, &record.source).await? != parent.source
                    || !self
                        .native_children(stamp, action, &parent.source)
                        .await?
                        .contains(&record.source))
            {
                return Err(unavailable());
            }
        }
        self.current(stamp, action)
            .then_some(())
            .ok_or_else(unavailable)
    }
    async fn visible_ancestors(&self, stamp: Stamp, id: u32, action: bool) -> Result<()> {
        let (chain, mut above_document) = {
            let s = self.state.lock().expect("broker state");
            if !s.current(stamp, action) || !s.ready {
                return Err(unavailable());
            }
            if !s
                .policy
                .as_ref()
                .is_some_and(|p| p.mode == ContentMode::ActiveVisibleDocument)
            {
                return Ok(());
            }
            let mut out = Vec::new();
            let target = s.nodes.get(&id).ok_or_else(unavailable)?;
            let above_document = matches!(target.role, 82 | 95);
            let mut p = target.parent;
            while let Some(n) = p {
                if out.len() >= 32 {
                    return Err(unavailable());
                }
                let n = s.nodes.get(&n).ok_or_else(unavailable)?;
                p = n.parent;
                out.push(n.clone());
            }
            (out, above_document)
        };
        for n in chain {
            let state = self.read_state(stamp, action, &n.source).await?;
            if production_policy::protected_role(n.role) || bit(&state, STATE_EDITABLE) {
                return Err(unavailable());
            }
            // WebKitGTK 2.54.5 private root is a native Filler(20) /
            // ScrollPane(49) above visible DocumentWeb(95); those wrappers
            // report neither Showing nor Visible even for actual painted
            // descendants. Only these authenticated structural ancestors
            // above a real document may lack flags. The target and actual
            // document/DOM ancestors still require visible state and clip.
            if !(above_document && matches!(n.role, 20 | 49))
                && (!bit(&state, STATE_SHOWING) || !bit(&state, STATE_VISIBLE))
            {
                return Err(unavailable());
            }
            if matches!(n.role, 82 | 95) {
                above_document = true;
            }
        }
        Ok(())
    }
    async fn check_visible_native_text_tree(
        &self,
        stamp: Stamp,
        root: &OwnedObjectPath,
        g: Geometry,
    ) -> Result<()> {
        let mut pending = vec![(root.clone(), None, 0_usize)];
        let mut seen = HashSet::new();
        while let Some((path, parent, depth)) = pending.pop() {
            if depth > 16 || seen.len() >= 64 || !seen.insert(path.clone()) {
                return Err(unavailable());
            }
            if let Some(p) = parent
                && self.parent_path(stamp, false, &path).await? != p
            {
                return Err(unavailable());
            }
            let state = self.read_state(stamp, false, &path).await?;
            let role: u32 = decode(&self.call(stamp, false, &path, A, "GetRole", &()).await?)?;
            if production_policy::protected_role(role)
                || bit(&state, STATE_EDITABLE)
                || !bit(&state, STATE_SHOWING)
                || !bit(&state, STATE_VISIBLE)
                || !text::fully_painted(g, self.rect(stamp, false, &path).await?)
            {
                return Err(unavailable());
            }
            let children = self.native_children(stamp, false, &path).await?;
            if children.len() + pending.len() + seen.len() > 64 {
                return Err(unavailable());
            }
            for c in children {
                pending.push((c, Some(path.clone()), depth + 1));
            }
        }
        Ok(())
    }
    async fn check_text_descendants(&self, stamp: Stamp, id: u32, g: Geometry) -> Result<()> {
        let path = {
            let s = self.state.lock().expect("broker state");
            if !s.current(stamp, false) || !s.ready || s.dirty.contains(&id) {
                return Err(unavailable());
            }
            s.nodes.get(&id).ok_or_else(unavailable)?.source.clone()
        };
        self.check_visible_native_text_tree(stamp, &path, g).await
    }
    async fn native_children(
        &self,
        stamp: Stamp,
        action: bool,
        path: &OwnedObjectPath,
    ) -> Result<Vec<OwnedObjectPath>> {
        let raw: Vec<RawRef> = decode(
            &self
                .call(stamp, action, path, A, "GetChildren", &())
                .await?,
        )?;
        if raw.len() > 128 {
            return Err(unavailable());
        }
        let mut out = Vec::with_capacity(raw.len());
        for r in raw {
            out.push(self.source_ref(stamp, action, r).await?);
        }
        let unique: HashSet<_> = out.iter().collect();
        if unique.len() != out.len() {
            return Err(unavailable());
        }
        Ok(out)
    }
    async fn do_click(&self, epoch: u64, id: u32, index: i32) -> Result<bool> {
        if index != 0 {
            return Ok(false);
        }
        let _permit = self.ingress.try_acquire().map_err(|_| unavailable())?;
        let (stamp, node, geom) = self.get(epoch, id, true)?;
        let click = node.click.ok_or_else(unsupported)?;
        let _dispatch = tokio::time::timeout(RPC, self.dispatch.lock())
            .await
            .map_err(|_| unavailable())?;
        // Re-read actual ancestry, role, state, geometry and index immediately
        // before the only privileged source method. Total time bound.
        let valid = tokio::time::timeout(RPC, async {
            self.check_ancestry(stamp, id, true).await?;
            self.visible_ancestors(stamp, id, true).await?;
            let role: u32 = decode(
                &self
                    .call(stamp, true, &node.source, A, "GetRole", &())
                    .await?,
            )?;
            let state = self.read_state(stamp, true, &node.source).await?;
            let rect = self.rect(stamp, true, &node.source).await?;
            let n: String = decode(
                &self
                    .call(
                        stamp,
                        true,
                        &node.source,
                        ACTION,
                        "GetName",
                        &(click.index,),
                    )
                    .await?,
            )?;
            if role != node.role
                || !bit(&state, STATE_ENABLED)
                || !bit(&state, STATE_SENSITIVE)
                || !bit(&state, STATE_SHOWING)
                || !bit(&state, STATE_VISIBLE)
                || !geom.painted(rect).is_some_and(Rect::visible)
                || n != click.source_name
            {
                return Err(unavailable());
            }
            Ok(())
        })
        .await;
        if !matches!(valid, Ok(Ok(()))) || !self.current(stamp, true) {
            return Ok(false);
        }
        // This lock is retained across send and reply. Revoke marks the gate
        // immediately and waits for lock release before acknowledging cover.
        let reply = self
            .call(
                stamp,
                true,
                &node.source,
                ACTION,
                "DoAction",
                &(click.index,),
            )
            .await;
        if !self.current(stamp, true) {
            return Ok(false);
        }
        let ok: bool = decode(&reply?)?;
        if !matches!(
            tokio::time::timeout(RPC, self.check_ancestry(stamp, id, true)).await,
            Ok(Ok(()))
        ) {
            return Ok(false);
        }
        Ok(ok)
    }
}

/// Production-visible mode is only available through the trusted native
/// controller. This *candidate* still requires the incremental worker to
/// replace its static publication before production integration.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ContentMode {
    Fixture,
    ActiveVisibleDocument,
}
/// One publication from the trusted controller/AccessKit token. None of these
/// inputs is deserialized from a public D-Bus request.
pub struct Publication<'a> {
    pub epoch: u64,
    /// Trusted nonblocking revocation witness (e.g. ForeignAnchor::is_live).
    pub authority_witness: Arc<dyn Fn() -> bool + Send + Sync>,
    pub content_mode: ContentMode,
    pub source_monitor_serial: u64,
    pub authority: Authority,
    pub geometry: Geometry,
    pub parent: PublicRef,
    pub application: PublicRef,
    pub labels: &'a LabelPolicy,
    pub approved_text: &'a HashMap<OwnedObjectPath, String>,
    pub approved_locales: &'a BTreeSet<String>,
    pub permitted_source_actions: &'a HashSet<OwnedObjectPath>,
}

#[derive(Clone)]
struct OwnedContentPolicy {
    mode: ContentMode,
    labels: LabelPolicy,
    approved_text: HashMap<OwnedObjectPath, String>,
    approved_locales: BTreeSet<String>,
    permitted_source_actions: HashSet<OwnedObjectPath>,
}
impl OwnedContentPolicy {
    fn borrow(&self) -> ContentPolicy<'_> {
        ContentPolicy {
            mode: self.mode,
            approved_text: &self.approved_text,
            approved_locales: &self.approved_locales,
            permitted_source_actions: &self.permitted_source_actions,
        }
    }
}
struct ContentPolicy<'a> {
    mode: ContentMode,
    approved_text: &'a HashMap<OwnedObjectPath, String>,
    approved_locales: &'a BTreeSet<String>,
    permitted_source_actions: &'a HashSet<OwnedObjectPath>,
}

fn content_eligibility(
    role: u32,
    state: &[u32],
    rect: Option<Rect>,
    geometry: Geometry,
    protected_ancestor: bool,
    protected_or_hidden_descendant: bool,
) -> production_policy::Eligibility {
    production_policy::Eligibility {
        role,
        state_showing: bit(state, STATE_SHOWING),
        state_visible: bit(state, STATE_VISIBLE),
        editable: bit(state, STATE_EDITABLE),
        some_bounds_painted: rect
            .and_then(|r| geometry.painted(r))
            .is_some_and(Rect::visible),
        entire_bounds_painted: rect.is_some_and(|r| text::fully_painted(geometry, r)),
        protected_ancestor,
        protected_or_hidden_descendant,
    }
}
pub struct Broker {
    core: Arc<Core>,
}
impl Broker {
    pub fn new(source: Connection, public: Connection, anchor: VerifiedAnchor) -> Result<Self> {
        if source.server_guid() == public.server_guid()
            || source.server_guid().as_str() != anchor.bus_guid
            || source.unique_name().is_none()
            || public.unique_name().is_none()
        {
            return Err(invalid());
        }
        Ok(Self {
            core: Arc::new(Core {
                source,
                public,
                anchor,
                state: Mutex::new(State::default()),
                dispatch: AsyncMutex::new(()),
                read_dispatch: AsyncMutex::new(()),
                ingress: Semaphore::new(8),
                focus_wakeup: tokio::sync::Notify::new(),
                focus_probe_pending: std::sync::atomic::AtomicBool::new(false),
                refresh_dispatch: AsyncMutex::new(()),
                lifecycle: AsyncMutex::new(Vec::new()),
            }),
        })
    }
    /// Trusted owner only. Must be called before UI releases input authority.
    pub fn focus(&self, focused: bool) {
        let changed = {
            let mut s = self.core.state.lock().expect("broker state");
            let before = s.stamp(true).is_some();
            s.gate.focus(focused);
            before != s.stamp(true).is_some()
        };
        if changed {
            if focused {
                self.notify_native_focus_hint();
            } else {
                self.core.focus_wakeup.notify_one();
            }
        }
    }
    /// Trusted controller only: one coalesced event-driven state observation
    /// after real input accepted by the current visible native view.
    pub fn notify_native_focus_hint(&self) {
        let allowed = {
            let s = self.core.state.lock().expect("broker state");
            s.ready && s.stamp(true).is_some()
        };
        if allowed {
            self.core
                .focus_probe_pending
                .store(true, std::sync::atomic::Ordering::Release);
            self.core.focus_wakeup.notify_one();
        }
    }
    /// Immediate invalidation for a trusted source topology/owner/visibility
    /// event; the controller must then call revoke before detaching the graft.
    pub fn invalidate(&self) {
        self.invalidate_now();
    }
    /// Call synchronously before view replacement or handing input authority
    /// to a different scope. No D-Bus work is performed here.
    pub fn invalidate_now(&self) {
        self.core.invalidate();
    }
    /// Stop new source work and wait for the one authorized dispatch to
    /// finish or time out. This does not wait on public bus cleanup.
    pub async fn revoke(&self) {
        self.invalidate();
        let _dispatch = self.core.dispatch.lock().await;
        let _read = self.core.read_dispatch.lock().await;
    }

    /// Focus loss invalidates all admitted actions, including when refocused.
    /// This acknowledgement waits for any already-dispatched operation.
    pub async fn blur(&self) {
        let old = {
            let mut state = self.core.state.lock().expect("broker state");
            let old = state.stamp(true).map(|stamp| {
                let ids = state.announced_focus.take().into_iter().collect::<Vec<_>>();
                (stamp, ids)
            });
            state.gate.focus(false);
            old
        };
        let _dispatch = self.core.dispatch.lock().await;
        let _read = self.core.read_dispatch.lock().await;
        if let Some((stamp, ids)) = old {
            for id in ids {
                let current = {
                    let state = self.core.state.lock().expect("broker state");
                    state.ready && state.current(stamp, false) && state.stamp(true).is_none()
                };
                if current {
                    let _ = self.core.emit_focus(stamp.epoch, id, false).await;
                }
            }
        }
    }

    /// Retire inaccessible objects on the auxiliary public bus. The controller
    /// must first revoke authority and detach the foreign child. Call from a
    /// background task, not the UI renderer. A new publication must wait for
    /// this cleanup, bounding accumulated objects.
    /// Dedicated broker public connection only, never the native adapter
    /// connection. Close even if outstanding registrations retain Arc<Core>.
    /// Controller uses this terminal operation after each publication retires.
    pub async fn shutdown_public(&self) -> Result<()> {
        self.invalidate_now();
        bounded(self.core.public.clone().close()).await
    }
    pub async fn retire_revoked(&self) -> Result<()> {
        let result =
            tokio::time::timeout(Duration::from_secs(3), self.retire_revoked_inner()).await;
        match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                let _ = self.shutdown_public().await;
                Err(e)
            }
            Err(_) => {
                let _ = self.shutdown_public().await;
                Err(unavailable())
            }
        }
    }
    async fn retire_revoked_inner(&self) -> Result<()> {
        let mut objects = self.core.lifecycle.lock().await;
        if self
            .core
            .state
            .lock()
            .expect("broker state")
            .stamp(false)
            .is_some()
        {
            return Err(invalid());
        }
        // Public Cache is intentionally absent. Individual nodes are retired
        // with sanitized defunct state changes before unregistering.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while let Some((path, component, action, metadata)) = objects.last().cloned() {
            if tokio::time::Instant::now() >= deadline {
                return Err(unavailable());
            }
            if path.as_str().ends_with("/n1") {
                let owner = self
                    .core
                    .public
                    .unique_name()
                    .ok_or_else(unavailable)?
                    .as_str()
                    .to_owned();
                let _ = self.core.remove_cached_root((owner, path.clone())).await;
            }
            let body = (
                "defunct",
                1_i32,
                0_i32,
                Variant::from(0_i32),
                BTreeMap::<String, Variant<'_>>::new(),
            );
            let _ = bounded(self.core.public.emit_signal(
                None::<&str>,
                path.as_str(),
                "org.a11y.atspi.Event.Object",
                "StateChanged",
                &body,
            ))
            .await;
            if metadata & 1 != 0 {
                let _ = self
                    .core
                    .public
                    .object_server()
                    .remove::<text::ReadText, _>(path.as_str())
                    .await;
            }
            if metadata & 2 != 0 {
                let _ = self
                    .core
                    .public
                    .object_server()
                    .remove::<document::ReadDocument, _>(path.as_str())
                    .await;
            }
            if metadata & 4 != 0 {
                let _ = self
                    .core
                    .public
                    .object_server()
                    .remove::<document::ReadHypertext, _>(path.as_str())
                    .await;
            }
            if metadata & 16 != 0 {
                let _ = self
                    .core
                    .public
                    .object_server()
                    .remove::<collection::Collection, _>(path.as_str())
                    .await;
            }
            if metadata & 8 != 0 {
                let _ = self
                    .core
                    .public
                    .object_server()
                    .remove::<document::ReadHyperlink, _>(path.as_str())
                    .await;
            }
            if action {
                let _ = self
                    .core
                    .public
                    .object_server()
                    .remove::<Actions, _>(path.as_str())
                    .await;
            }
            if component {
                let _ = self
                    .core
                    .public
                    .object_server()
                    .remove::<Component, _>(path.as_str())
                    .await;
            }
            let _ = self
                .core
                .public
                .object_server()
                .remove::<Accessible, _>(path.as_str())
                .await;
            objects.pop();
        }
        Ok(())
    }
    /// Build only one static topology, using same-owner parent-checked
    /// descendants. A trusted mutation event must invalidate this publication.
    /// Caller must supply current measured viewport geometry and AccessKit
    /// anchor/application refs from its authenticated preparation callback.
    pub async fn publish(&self, publication: Publication<'_>) -> Result<PublicRef> {
        let Publication {
            epoch: publication_epoch,
            authority_witness,
            content_mode,
            source_monitor_serial,
            authority,
            geometry,
            parent,
            application,
            labels,
            approved_text,
            approved_locales,
            permitted_source_actions,
        } = publication;
        self.revoke().await;
        self.retire_revoked().await?;
        let mut objects = self.core.lifecycle.lock().await;
        if authority.host != self.core.anchor.host
            || !authority.valid()
            || !geometry.valid()
            || !parent.0.starts_with(':')
            || parent.0 != application.0
            || application.1.as_str() != ROOT
            || !parent.1.as_str().starts_with("/org/a11y/atspi/accessible/")
        {
            return Err(invalid());
        }
        let public_id: String = decode(
            &bounded(self.core.public.call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetId",
                &(),
            ))
            .await?,
        )?;
        if public_id == self.core.anchor.bus_id {
            return Err(invalid());
        }
        // Validate AccessKit public owner is alive on this exact public bus;
        // the trusted callback supplies the appropriate parent, not a public request.
        let alive: bool = decode(
            &bounded(self.core.public.call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &(parent.0.as_str(),),
            ))
            .await?,
        )?;
        if !alive {
            return Err(unavailable());
        }
        let stamp = {
            let mut s = self.core.state.lock().expect("broker state");
            if !s.monitor_armed || s.monitor_serial != source_monitor_serial || !authority_witness()
            {
                return Err(unavailable());
            }
            s.witness = Some(authority_witness);
            s.gate
                .start(publication_epoch, authority)
                .ok_or_else(unavailable)?
        };
        let result = tokio::time::timeout(
            BUILD,
            self.discover(
                stamp,
                geometry,
                ContentPolicy {
                    mode: content_mode,
                    approved_text,
                    approved_locales,
                    permitted_source_actions,
                },
            ),
        )
        .await;
        let nodes = match result {
            Ok(Ok(nodes)) => nodes,
            _ => {
                self.invalidate();
                return Err(unavailable());
            }
        };
        for (id, node) in &nodes {
            if !self
                .core
                .state
                .lock()
                .expect("broker state")
                .current(stamp, false)
            {
                return Err(unavailable());
            }
            self.core
                .register(stamp.epoch, *id, node, &mut objects)
                .await?;
        }
        self.core
            .public
            .object_server()
            .at(
                cache::CACHE_PATH,
                cache::RootCache(Arc::downgrade(&self.core)),
            )
            .await
            .map_err(|_| unavailable())?;
        let mut state = self.core.state.lock().expect("broker state");
        if !state.current(stamp, false) {
            return Err(unavailable());
        }
        state.next_id = nodes.keys().copied().max().unwrap_or(0);
        state.nodes = nodes;
        state.announced_focus = None;
        state.policy = Some(OwnedContentPolicy {
            mode: content_mode,
            labels: labels.clone(),
            approved_text: approved_text.clone(),
            approved_locales: approved_locales.clone(),
            permitted_source_actions: permitted_source_actions.clone(),
        });
        state.geometry = Some(geometry);
        state.parent = Some(parent);
        state.application = Some(application);
        state.ready = true;
        self.core.focus_wakeup.notify_one();
        Ok(local_ref(&self.core, stamp.epoch, 1))
    }
    async fn discover(
        &self,
        stamp: Stamp,
        geometry: Geometry,
        policy: ContentPolicy<'_>,
    ) -> Result<BTreeMap<u32, Node>> {
        let root = &self.core.anchor.root;
        let bus_id: String = decode(
            &self
                .core
                .rpc(
                    stamp,
                    false,
                    self.core.source.call_method(
                        Some("org.freedesktop.DBus"),
                        "/org/freedesktop/DBus",
                        Some("org.freedesktop.DBus"),
                        "GetId",
                        &(),
                    ),
                )
                .await?,
        )?;
        if bus_id != self.core.anchor.bus_id {
            return Err(unavailable());
        }
        let pid: u32 = decode(
            &self
                .core
                .rpc(
                    stamp,
                    false,
                    self.core.source.call_method(
                        Some("org.freedesktop.DBus"),
                        "/org/freedesktop/DBus",
                        Some("org.freedesktop.DBus"),
                        "GetConnectionUnixProcessID",
                        &(self.core.anchor.owner.as_str(),),
                    ),
                )
                .await?,
        )?;
        if pid != self.core.anchor.peer_pid
            || self.core.rect(stamp, false, root).await? != geometry.source_anchor
        {
            return Err(unavailable());
        }
        self.discover_branches(
            stamp,
            geometry,
            policy,
            BTreeMap::new(),
            vec![(root.clone(), None, 0)],
            0,
        )
        .await
    }
    async fn discover_branches(
        &self,
        stamp: Stamp,
        geometry: Geometry,
        policy: ContentPolicy<'_>,
        mut nodes: BTreeMap<u32, Node>,
        mut pending: Vec<(OwnedObjectPath, Option<u32>, usize)>,
        mut next_id: u32,
    ) -> Result<BTreeMap<u32, Node>> {
        let ContentPolicy {
            mode,
            approved_text,
            approved_locales,
            permitted_source_actions: permitted,
        } = policy;
        let mut seen: HashSet<_> = nodes.values().map(|n| n.source.clone()).collect();
        let mut new_ids = HashSet::new();
        while let Some((path, parent, depth)) = pending.pop() {
            if !self
                .core
                .state
                .lock()
                .expect("broker state")
                .current(stamp, false)
                || depth > MAX_DEPTH
                || nodes.len() >= MAX_NODES
                || !seen.insert(path.clone())
            {
                return Err(unavailable());
            }
            if let Some(parent) = parent
                && self.core.parent_path(stamp, false, &path).await?
                    != nodes.get(&parent).ok_or_else(unavailable)?.source
            {
                return Err(unavailable());
            }
            let role: u32 = decode(
                &self
                    .core
                    .call(stamp, false, &path, A, "GetRole", &())
                    .await?,
            )?;
            if role > 129 {
                return Err(unavailable());
            }
            let state = self.core.read_state(stamp, false, &path).await?;
            let interfaces: Vec<String> = decode(
                &self
                    .core
                    .call(stamp, false, &path, A, "GetInterfaces", &())
                    .await?,
            )?;
            let rect = if interfaces.iter().any(|s| s == C) {
                Some(self.core.rect(stamp, false, &path).await?)
            } else {
                None
            };
            let mut ancestor = parent;
            let mut protected_ancestor = false;
            while let Some(p) = ancestor {
                let p = nodes.get(&p).ok_or_else(unavailable)?;
                if production_policy::protected_role(p.role) || bit(&p.state, STATE_EDITABLE) {
                    protected_ancestor = true;
                    break;
                }
                ancestor = p.parent;
            }
            let eligibility =
                content_eligibility(role, &state, rect, geometry, protected_ancestor, false);
            let can_click = match mode {
                ContentMode::Fixture => role != 40 && permitted.contains(&path),
                ContentMode::ActiveVisibleDocument => eligibility.click_allowed(),
            };
            let click = if can_click && rect.is_some() && interfaces.iter().any(|s| s == ACTION) {
                let count: i32 = self
                    .core
                    .property(stamp, false, &path, ACTION, "NActions")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                let mut found = None;
                if (0..=16).contains(&count) {
                    for index in 0..count {
                        let name: String = decode(
                            &self
                                .core
                                .call(stamp, false, &path, ACTION, "GetName", &(index,))
                                .await?,
                        )?;
                        if matches!(
                            name.to_ascii_lowercase().as_str(),
                            "click" | "press" | "activate"
                        ) {
                            found = Some(Click {
                                index,
                                source_name: name,
                            });
                            break;
                        }
                    }
                }
                found
            } else {
                None
            };
            let native_text = interfaces.iter().any(|s| s == text::TEXT);
            let text = if mode == ContentMode::Fixture
                && native_text
                && text::safe_scope(role, &state, rect, geometry)
            {
                approved_text
                    .get(&path)
                    .and_then(|s| text::TextGrant::new(s))
            } else {
                None
            };
            let document =
                matches!(role, 82 | 95) && interfaces.iter().any(|s| s == document::DOCUMENT);
            let locale = if document {
                let locale: Result<String> = match self
                    .core
                    .call(stamp, false, &path, document::DOCUMENT, "GetLocale", &())
                    .await
                {
                    Ok(message) => decode(&message),
                    Err(e) => Err(e),
                };
                locale
                    .ok()
                    .filter(|s| s.len() <= 64 && approved_locales.contains(s))
            } else {
                None
            };
            let native_hypertext = interfaces.iter().any(|s| s == document::HYPERTEXT);
            let native_hyperlink = interfaces.iter().any(|s| s == document::HYPERLINK);
            next_id = next_id.checked_add(1).ok_or_else(unavailable)?;
            let id = next_id;
            new_ids.insert(id);
            if let Some(parent) = parent {
                nodes
                    .get_mut(&parent)
                    .ok_or_else(unavailable)?
                    .children
                    .push(id);
            }
            nodes.insert(
                id,
                Node {
                    source: path.clone(),
                    parent,
                    children: Vec::new(),
                    expanded: mode == ContentMode::Fixture || role == 40,
                    role,
                    state,
                    rect,
                    click,
                    text,
                    native_text,
                    document,
                    collection: document && interfaces.iter().any(|s| s == collection::COLLECTION),
                    locale,
                    native_hypertext,
                    native_hyperlink,
                    hypertext: None,
                    link: None,
                },
            );
            // Password values/descendants are not exported, regardless of claims.
            if role == 40 || mode == ContentMode::ActiveVisibleDocument {
                // Production publishes only the actual root/explicitly
                // requested child branch. Native text scope below is bounded
                // separately and does not eagerly mount all descendants.
                continue;
            }
            let children: Vec<RawRef> = decode(
                &self
                    .core
                    .call(stamp, false, &path, A, "GetChildren", &())
                    .await?,
            )?;
            if children.len() + nodes.len() + pending.len() > MAX_NODES {
                return Err(unavailable());
            }
            for child in children.into_iter().rev() {
                pending.push((
                    self.core.source_ref(stamp, false, child).await?,
                    Some(id),
                    depth + 1,
                ));
            }
        }
        let ids: Vec<u32> = nodes
            .iter()
            .filter_map(|(id, node)| {
                if !new_ids.contains(id) {
                    return None;
                }
                let candidate = match mode {
                    ContentMode::Fixture => node.text.is_some(),
                    ContentMode::ActiveVisibleDocument => {
                        node.native_text
                            && text::safe_scope(node.role, &node.state, node.rect, geometry)
                    }
                };
                candidate.then_some(*id)
            })
            .collect();
        for id in ids {
            let n = &nodes[&id];
            let mut ancestor = n.parent;
            let mut safe = true;
            while let Some(p) = ancestor {
                let a = &nodes[&p];
                if production_policy::protected_role(a.role) || bit(&a.state, STATE_EDITABLE) {
                    safe = false;
                    break;
                }
                ancestor = a.parent;
            }
            let mut pending = n.children.clone();
            while let Some(child) = pending.pop() {
                let c = &nodes[&child];
                if production_policy::protected_role(c.role)
                    || bit(&c.state, STATE_EDITABLE)
                    || !bit(&c.state, STATE_VISIBLE)
                    || !bit(&c.state, STATE_SHOWING)
                    || !c.rect.is_some_and(|r| text::fully_painted(geometry, r))
                {
                    safe = false;
                    break;
                }
                pending.extend(c.children.iter().copied());
            }
            if !safe {
                nodes.get_mut(&id).expect("exists").text = None;
                continue;
            }
            if mode == ContentMode::ActiveVisibleDocument {
                let n = &nodes[&id];
                let grant: Result<Option<text::TextGrant>> = tokio::time::timeout(RPC, async {
                    self.core
                        .check_visible_native_text_tree(stamp, &n.source, geometry)
                        .await?;
                    let eligibility =
                        content_eligibility(n.role, &n.state, n.rect, geometry, false, false);
                    if !eligibility.text_allowed() {
                        return Ok(None);
                    }
                    let count: i32 = self
                        .core
                        .property(stamp, false, &n.source, text::TEXT, "CharacterCount")
                        .await?
                        .try_into()
                        .map_err(|_| unavailable())?;
                    if !(0..=2048).contains(&count) {
                        return Ok(None);
                    }
                    if count > 0 {
                        let bounds: (i32, i32, i32, i32) = decode(
                            &self
                                .core
                                .call(
                                    stamp,
                                    false,
                                    &n.source,
                                    text::TEXT,
                                    "GetRangeExtents",
                                    &(0_i32, count, 1_u32),
                                )
                                .await?,
                        )?;
                        if !text::fully_painted(geometry, Rect::from_tuple(bounds)) {
                            return Ok(None);
                        }
                    }
                    let native: String = decode(
                        &self
                            .core
                            .call(
                                stamp,
                                false,
                                &n.source,
                                text::TEXT,
                                "GetText",
                                &(0_i32, count),
                            )
                            .await?,
                    )?;
                    let Some(approved) =
                        production_policy::visible_text(eligibility, &native, count)
                    else {
                        return Ok(None);
                    };
                    Ok(text::TextGrant::new(approved))
                })
                .await
                .unwrap_or_else(|_| Err(unavailable()));
                let Some(grant) = grant.ok().flatten() else {
                    continue;
                };
                nodes.get_mut(&id).expect("exists").text = Some(grant);
            }
            let n = &nodes[&id];
            let validated = text::validate_grant(
                &self.core,
                stamp,
                &n.source,
                n.text.as_ref().expect("grant"),
                geometry,
            )
            .await;
            if let Err(e) = validated {
                if mode == ContentMode::Fixture {
                    return Err(e);
                }
                nodes.get_mut(&id).expect("exists").text = None;
            }
        }
        document::validate_links(&self.core, stamp, &mut nodes, &new_ids).await?;
        Ok(nodes)
    }
}

#[derive(Clone)]
struct Object {
    core: Arc<Core>,
    epoch: u64,
    id: u32,
}
impl Object {
    fn node(&self) -> Result<(Stamp, Node, Geometry)> {
        self.core.get(self.epoch, self.id, false)
    }
    async fn guarded_read<T>(
        &self,
        request: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        let _permit = self.core.ingress.try_acquire().map_err(|_| unavailable())?;
        tokio::time::timeout(PUBLIC_READ, request)
            .await
            .map_err(|_| unavailable())?
    }
    async fn checked(&self) -> Result<(Stamp, Node, Geometry)> {
        self.guarded_read(self.checked_unadmitted()).await
    }
    async fn checked_unadmitted(&self) -> Result<(Stamp, Node, Geometry)> {
        let (stamp, mut n, g) = self.node()?;
        tokio::time::timeout(RPC, async {
            self.core.check_ancestry(stamp, self.id, false).await?;
            n.state = self.core.read_state(stamp, false, &n.source).await?;
            if n.rect.is_some() {
                n.rect = Some(self.core.rect(stamp, false, &n.source).await?);
            }
            {
                let s = self.core.state.lock().expect("broker state");
                if !s.current(stamp, false) || s.dirty.contains(&self.id) {
                    return Err(unavailable());
                }
            }
            Ok((stamp, n, g))
        })
        .await
        .map_err(|_| unavailable())?
    }
    fn reference(&self, id: u32) -> PublicRef {
        local_ref(&self.core, self.epoch, id)
    }
    async fn window(&self) -> Result<Rect> {
        let (_, node, geom) = self.checked().await?;
        geom.window(node.rect.ok_or_else(unsupported)?)
            .ok_or_else(unavailable)
    }
    async fn extents(&self, coord: u32) -> Result<Rect> {
        self.guarded_read(async {
            let (stamp, node, geom) = self.checked_unadmitted().await?;
            let r = node.rect.ok_or_else(unsupported)?;
            match coord {
                1 => geom.window(r).ok_or_else(unavailable),
                2 => {
                    if let Some(parent) = node.parent {
                        let (_, p, _) = self.core.get(self.epoch, parent, false)?;
                        let parent_rect = self.core.rect(stamp, false, &p.source).await?;
                        self.core.check_ancestry(stamp, self.id, false).await?;
                        geom.parent(r, parent_rect).ok_or_else(unavailable)
                    } else {
                        let r = geom.window(r).ok_or_else(unavailable)?;
                        Ok(Rect {
                            x: r.x - geom.dest_panel.x,
                            y: r.y - geom.dest_panel.y,
                            ..r
                        })
                    }
                }
                _ => Err(unsupported()),
            }
        })
        .await
    }
}
impl Object {
    async fn unique_descendant_hit(
        &self,
        stamp: Stamp,
        geometry: Geometry,
        x: i32,
        y: i32,
    ) -> Result<(PublicRef,)> {
        // Root-level WebKit GetAccessibleAtPoint is NotSupported on 2.54.5.
        // A fallback is safe only for one unambiguous, actual verified
        // Component descendant. No guessed sibling z-order.
        let candidates = {
            let state = self.core.state.lock().expect("broker state");
            if !state.ready || !state.current(stamp, false) {
                return Err(unavailable());
            }
            let ancestors = |child: u32, parent: u32| {
                let mut next = state.nodes.get(&child).and_then(|n| n.parent);
                for _ in 0..MAX_DEPTH {
                    match next {
                        Some(id) if id == parent => return true,
                        Some(id) => next = state.nodes.get(&id).and_then(|n| n.parent),
                        None => return false,
                    }
                }
                false
            };
            let candidates: Vec<_> = state
                .nodes
                .iter()
                .filter(|(id, n)| {
                    **id != self.id
                        && ancestors(**id, self.id)
                        && bit(&n.state, STATE_VISIBLE)
                        && bit(&n.state, STATE_SHOWING)
                        && n.rect
                            .and_then(|r| geometry.painted(r))
                            .is_some_and(|r| r.contains(x.into(), y.into()))
                })
                .map(|(id, n)| (*id, n.clone()))
                .collect();
            if candidates.len() > 16 {
                return Err(unsupported());
            }
            let ids: Vec<u32> = candidates.iter().map(|(id, _)| *id).collect();
            candidates
                .into_iter()
                .filter(|(id, _)| {
                    !ids.iter()
                        .any(|other| *other != *id && ancestors(*other, *id))
                })
                .collect::<Vec<_>>()
        };
        if candidates.len() > 1 {
            return Err(unsupported());
        }
        let Some((id, node)) = candidates.into_iter().next() else {
            return Ok((null(),));
        };
        tokio::time::timeout(RPC, async {
            self.core.check_ancestry(stamp, id, false).await?;
            let actual = self.core.rect(stamp, false, &node.source).await?;
            let state = self.core.read_state(stamp, false, &node.source).await?;
            if Some(actual) != node.rect
                || !bit(&state, STATE_VISIBLE)
                || !bit(&state, STATE_SHOWING)
                || !geometry
                    .painted(actual)
                    .is_some_and(|r| r.contains(x.into(), y.into()))
            {
                return Err(unavailable());
            }
            let (sx, sy) = geometry
                .source_point(x.into(), y.into())
                .ok_or_else(unavailable)?;
            // If the candidate itself implements native hit testing, honor it.
            // When the source explicitly reports NotSupported, a unique
            // verified paint rectangle is the conservative fallback.
            let require_contains = match self
                .core
                .call(
                    stamp,
                    false,
                    &node.source,
                    C,
                    "GetAccessibleAtPoint",
                    &(sx, sy, 1_u32),
                )
                .await
            {
                Ok(message) => {
                    let (raw,): (RawRef,) = decode(&message)?;
                    if raw.0.is_empty() || raw.1.as_str() == NULL {
                        Some(true)
                    } else {
                        let path = self.core.source_ref(stamp, false, raw).await?;
                        if path != node.source {
                            return Err(unsupported());
                        }
                        None
                    }
                }
                Err(fdo::Error::NotSupported(_)) => Some(false),
                Err(e) => return Err(e),
            };
            if let Some(require_positive) = require_contains {
                match self
                    .core
                    .call(stamp, false, &node.source, C, "Contains", &(sx, sy, 1_u32))
                    .await
                {
                    Ok(message) => {
                        if !decode::<bool>(&message)? {
                            return Ok((null(),));
                        }
                    }
                    Err(fdo::Error::NotSupported(_)) if !require_positive => {}
                    Err(e) => return Err(e),
                }
            }

            if !self.core.current(stamp, false) {
                return Err(unavailable());
            }
            Ok((self.reference(id),))
        })
        .await
        .map_err(|_| unavailable())?
    }
}
struct Accessible(Object);
#[interface(name = "org.a11y.atspi.Accessible")]
impl Accessible {
    #[zbus(property)]
    async fn name(&self) -> Result<String> {
        self.0
            .guarded_read(async {
                let (stamp, n, g) = self.0.checked_unadmitted().await?;
                let (policy, protected_ancestor) = {
                    let s = self.0.core.state.lock().expect("broker state");
                    let mut current = n.parent;
                    let mut protected = false;
                    while let Some(id) = current {
                        let a = s.nodes.get(&id).ok_or_else(unavailable)?;
                        protected |= production_policy::protected_role(a.role)
                            || bit(&a.state, STATE_EDITABLE);
                        current = a.parent;
                    }
                    (s.policy.clone().ok_or_else(unavailable)?, protected)
                };
                let eligible =
                    content_eligibility(n.role, &n.state, n.rect, g, protected_ancestor, false);
                let allowed = match policy.mode {
                    ContentMode::Fixture => n.role != 40 && !protected_ancestor,
                    ContentMode::ActiveVisibleDocument => eligible.name_allowed(),
                };
                if !allowed
                    || self
                        .0
                        .core
                        .visible_ancestors(stamp, self.0.id, false)
                        .await
                        .is_err()
                {
                    return Ok(String::new());
                }
                let name: String = self
                    .0
                    .core
                    .property(stamp, false, &n.source, A, "Name")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                self.0.core.check_ancestry(stamp, self.0.id, false).await?;
                self.0
                    .core
                    .visible_ancestors(stamp, self.0.id, false)
                    .await?;
                let live = self.0.core.read_state(stamp, false, &n.source).await?;
                let actual_rect = if n.rect.is_some() {
                    Some(self.0.core.rect(stamp, false, &n.source).await?)
                } else {
                    None
                };
                let eligible =
                    content_eligibility(n.role, &live, actual_rect, g, protected_ancestor, false);
                Ok(match policy.mode {
                    ContentMode::Fixture => policy.labels.label(name, n.role),
                    ContentMode::ActiveVisibleDocument => {
                        production_policy::visible_name(eligible, &name)
                            .unwrap_or("")
                            .to_owned()
                    }
                })
            })
            .await
    }
    #[zbus(property)]
    async fn description(&self) -> Result<String> {
        self.0.checked().await?;
        Ok(String::new())
    }
    #[zbus(property)]
    async fn parent(&self) -> Result<PublicRef> {
        let (stamp, n, _) = self.0.checked().await?;
        if let Some(parent) = n.parent {
            Ok(self.0.reference(parent))
        } else {
            let s = self.0.core.state.lock().expect("broker state");
            if !s.current(stamp, false) {
                return Err(unavailable());
            }
            s.parent.clone().ok_or_else(unavailable)
        }
    }
    #[zbus(property)]
    async fn child_count(&self) -> Result<i32> {
        Ok(self
            .0
            .core
            .refresh_children(self.0.epoch, self.0.id)
            .await?
            .len() as i32)
    }
    #[zbus(property)]
    async fn locale(&self) -> Result<String> {
        self.0.checked().await?;
        Ok(String::new())
    }
    #[zbus(property)]
    async fn accessible_id(&self) -> Result<String> {
        self.0.checked().await?;
        Ok(String::new())
    }
    async fn get_children(&self) -> Result<Vec<PublicRef>> {
        Ok(self
            .0
            .core
            .refresh_children(self.0.epoch, self.0.id)
            .await?
            .into_iter()
            .map(|c| self.0.reference(c))
            .collect())
    }
    async fn get_child_at_index(&self, index: i32) -> Result<(PublicRef,)> {
        let children = self
            .0
            .core
            .refresh_children(self.0.epoch, self.0.id)
            .await?;
        Ok((usize::try_from(index)
            .ok()
            .and_then(|i| children.get(i))
            .map_or_else(null, |c| self.0.reference(*c)),))
    }
    async fn get_index_in_parent(&self) -> Result<i32> {
        let n = self.0.checked().await?.1;
        if let Some(parent) = n.parent {
            let children = self.0.core.refresh_children(self.0.epoch, parent).await?;
            children
                .iter()
                .position(|id| *id == self.0.id)
                .map(|i| i as i32)
                .ok_or_else(unavailable)
        } else {
            Ok(0)
        }
    }
    async fn get_role(&self) -> Result<u32> {
        Ok(self.0.checked().await?.1.role)
    }
    async fn get_interfaces(&self) -> Result<Vec<String>> {
        let n = self.0.checked().await?.1;
        let mut list = vec![A.into()];
        if n.rect.is_some() {
            list.push(C.into())
        }
        if n.click.is_some() {
            list.push(ACTION.into())
        }
        if n.text.is_some() {
            list.push(text::TEXT.into())
        }
        if n.document {
            list.push(document::DOCUMENT.into())
        }
        if n.collection {
            list.push(collection::COLLECTION.into())
        }
        if n.hypertext.is_some() {
            list.push(document::HYPERTEXT.into())
        }
        if n.link.is_some() {
            list.push(document::HYPERLINK.into())
        }
        Ok(list)
    }
    async fn get_application(&self) -> Result<(PublicRef,)> {
        let (stamp, _, _) = self.0.checked().await?;
        let s = self.0.core.state.lock().expect("broker state");
        if !s.current(stamp, false) {
            return Err(unavailable());
        }
        Ok((s.application.clone().ok_or_else(unavailable)?,))
    }
    async fn get_state(&self) -> Result<Vec<u32>> {
        let (stamp, n, geom) = self.0.checked().await?;
        let mut state = n.state;
        // Never imply an unsupported action/text capability; only expose
        // actual focus while the same outer input authority is still live.
        if !self
            .0
            .core
            .state
            .lock()
            .expect("broker state")
            .current(stamp, true)
        {
            clear(&mut state, STATE_FOCUSED);
        }
        clear(&mut state, STATE_EDITABLE);
        // Native focusability describes actual keyboard navigation, not a
        // promise that a programmatic GrabFocus operation is implemented.
        if !n
            .rect
            .and_then(|r| geom.painted(r))
            .is_some_and(Rect::visible)
            || !bit(&state, STATE_VISIBLE)
            || !bit(&state, STATE_SHOWING)
        {
            clear(&mut state, STATE_FOCUSABLE);
        }
        // A direct real state observation can wake the same event-driven
        // focus worker if a source notification was coalesced or missed.
        if bit(&state, STATE_FOCUSED) && !structural_focus_wrapper(n.role) {
            let mut s = self.0.core.state.lock().expect("broker state");
            if s.current(stamp, true)
                && s.announced_focus != Some(self.0.id)
                && let Some(n) = s.nodes.get_mut(&self.0.id)
            {
                n.state[STATE_FOCUSED / 32] |= 1 << (STATE_FOCUSED % 32);
                self.0.core.focus_wakeup.notify_one();
            }
        }
        if !n
            .rect
            .and_then(|r| geom.painted(r))
            .is_some_and(Rect::visible)
        {
            clear(&mut state, STATE_SHOWING);
        }
        Ok(state)
    }
    async fn get_relation_set(&self) -> Result<Vec<(u32, Vec<PublicRef>)>> {
        self.0.checked().await?;
        Ok(vec![])
    }
    async fn get_attributes(&self) -> Result<BTreeMap<String, String>> {
        self.0
            .guarded_read(async {
                let (stamp, node, geom) = self.0.checked_unadmitted().await?;
                // Trusted renderer identity, also the exact attribute emitted
                // by native WebKitGTK AccessibilityObjectAtspi::attributes().
                let mut attributes = BTreeMap::from([("toolkit".into(), "WebKitGTK".into())]);
                if node.role == 83
                    && bit(&node.state, STATE_SHOWING)
                    && bit(&node.state, STATE_VISIBLE)
                    && node
                        .rect
                        .and_then(|r| geom.painted(r))
                        .is_some_and(Rect::visible)
                {
                    self.0
                        .core
                        .visible_ancestors(stamp, self.0.id, false)
                        .await?;
                    let raw: BTreeMap<String, String> = decode(
                        &self
                            .0
                            .core
                            .call(stamp, false, &node.source, A, "GetAttributes", &())
                            .await?,
                    )?;
                    if let Some(level) = raw
                        .get("level")
                        .and_then(|s| s.parse::<u8>().ok())
                        .filter(|n| *n > 0)
                    {
                        self.0.core.check_ancestry(stamp, self.0.id, false).await?;
                        self.0
                            .core
                            .visible_ancestors(stamp, self.0.id, false)
                            .await?;
                        let state = self.0.core.read_state(stamp, false, &node.source).await?;
                        let rect = self.0.core.rect(stamp, false, &node.source).await?;
                        if bit(&state, STATE_SHOWING)
                            && bit(&state, STATE_VISIBLE)
                            && geom.painted(rect).is_some_and(Rect::visible)
                        {
                            attributes.insert("level".into(), level.to_string());
                        }
                    }
                }
                if !self.0.core.current(stamp, false) {
                    return Err(unavailable());
                }
                Ok(attributes)
            })
            .await
    }
}
struct Component(Object);
#[interface(name = "org.a11y.atspi.Component")]
impl Component {
    async fn get_extents(&self, coord: u32) -> Result<((i32, i32, i32, i32),)> {
        Ok((self.0.extents(coord).await?.tuple(),))
    }
    async fn contains(&self, x: i32, y: i32, coord: u32) -> Result<bool> {
        if coord != 1 {
            return Err(unsupported());
        }
        let (_, n, g) = self.0.checked().await?;
        Ok(n.rect
            .and_then(|r| g.painted(r))
            .is_some_and(|r| r.contains(x.into(), y.into())))
    }
    async fn get_accessible_at_point(&self, x: i32, y: i32, coord: u32) -> Result<(PublicRef,)> {
        self.0
            .guarded_read(async {
                if coord != 1 {
                    return Err(unsupported());
                }
                let (stamp, n, geom) = self.0.checked_unadmitted().await?;
                let Some((sx, sy)) = geom.source_point(x.into(), y.into()) else {
                    return Ok((null(),));
                };
                if !n
                    .rect
                    .and_then(|r| geom.painted(r))
                    .is_some_and(|r| r.contains(x.into(), y.into()))
                {
                    return Ok((null(),));
                }
                // Native hit test selects the actual renderer's z-order. Its typed
                // result can never cross the public bus except via a current,
                // already-admitted broker-owned descendant.
                let reply = self
                    .0
                    .core
                    .call(
                        stamp,
                        false,
                        &n.source,
                        C,
                        "GetAccessibleAtPoint",
                        &(sx, sy, 1_u32),
                    )
                    .await;
                let (raw,): (RawRef,) = match reply {
                    Ok(message) => decode(&message)?,
                    Err(fdo::Error::NotSupported(_)) => {
                        return self.0.unique_descendant_hit(stamp, geom, x, y).await;
                    }
                    Err(e) => return Err(e),
                };
                if raw.0.is_empty() || raw.1.as_str() == NULL {
                    return Ok((null(),));
                }
                let source = self.0.core.source_ref(stamp, false, raw).await?;
                let id = {
                    let state = self.0.core.state.lock().expect("broker state");
                    if !state.current(stamp, false) || !state.ready {
                        return Err(unavailable());
                    }
                    let Some((id, found)) =
                        state.nodes.iter().find(|(_, node)| node.source == source)
                    else {
                        return Ok((null(),));
                    };
                    if !found
                        .rect
                        .and_then(|r| geom.painted(r))
                        .is_some_and(|r| r.contains(x.into(), y.into()))
                    {
                        return Ok((null(),));
                    }
                    let mut parent = Some(*id);
                    let mut is_descendant = false;
                    for _ in 0..=MAX_DEPTH {
                        match parent {
                            Some(p) if p == self.0.id => {
                                is_descendant = true;
                                break;
                            }
                            Some(p) => parent = state.nodes.get(&p).and_then(|n| n.parent),
                            None => break,
                        }
                    }
                    if !is_descendant {
                        return Ok((null(),));
                    }
                    *id
                };
                self.0.core.check_ancestry(stamp, id, false).await?;
                if !self.0.core.current(stamp, false) {
                    return Err(unavailable());
                }
                Ok((self.0.reference(id),))
            })
            .await
    }
    async fn get_position(&self, coord: u32) -> Result<(i32, i32)> {
        let (x, y, _, _) = self.0.extents(coord).await?.tuple();
        Ok((x, y))
    }
    async fn get_size(&self) -> Result<(i32, i32)> {
        let (_, _, w, h) = self.0.window().await?.tuple();
        Ok((w, h))
    }
}
struct Actions(Object);
#[interface(name = "org.a11y.atspi.Action")]
impl Actions {
    #[zbus(property)]
    async fn n_actions(&self) -> Result<i32> {
        self.0.checked().await?;
        Ok(i32::from(self.0.core.available(self.0.epoch, self.0.id)?))
    }
    async fn get_name(&self, index: i32) -> Result<String> {
        self.0.checked().await?;
        if index != 0 || !self.0.core.available(self.0.epoch, self.0.id)? {
            return Err(unsupported());
        }
        Ok("click".into())
    }
    async fn get_localized_name(&self, index: i32) -> Result<String> {
        self.get_name(index).await
    }
    async fn get_description(&self, index: i32) -> Result<String> {
        self.get_name(index).await.map(|_| String::new())
    }
    async fn get_key_binding(&self, index: i32) -> Result<String> {
        self.get_description(index).await
    }
    async fn get_actions(&self) -> Result<Vec<(String, String, String)>> {
        self.0.checked().await?;
        if self.0.core.available(self.0.epoch, self.0.id)? {
            Ok(vec![("click".into(), String::new(), String::new())])
        } else {
            Ok(vec![])
        }
    }
    async fn do_action(&self, index: i32) -> Result<bool> {
        self.0.core.do_click(self.0.epoch, self.0.id, index).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_live_publication_disarms_only_the_current_monitor() {
        let mut state = State {
            monitor_serial: 1,
            monitor_armed: true,
            monitor_busy: true,
            ..State::default()
        };

        // publish() begins with revoke() after arming the source monitor.
        assert!(!state.invalidate_publication());
        assert!(state.watch_armed(1));

        let authority = Authority {
            host: 1,
            tab: 1,
            document: 1,
            geometry: 1,
        };
        let stamp = state.gate.start(1, authority).unwrap();
        state.witness = Some(Arc::new(|| true));
        state.ready = true;
        assert!(state.current(stamp, false));

        // The first invalidation requests a watch wake and retires the gate;
        // repeated invalidations do not produce a wake or rearm the monitor.
        assert!(state.invalidate_publication());
        assert!(!state.watch_armed(1));
        assert!(!state.current(stamp, false));
        assert!(state.stamp(false).is_none());
        assert!(!state.invalidate_publication());
        assert!(state.monitor_busy); // cleanup ACK still owns the registration

        state.monitor_serial = 2;
        state.monitor_armed = true;
        assert!(!state.watch_armed(1));
        assert!(state.watch_armed(2));
    }
}
