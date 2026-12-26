use super::{
    Action, Activation, Bounds, Event, Request, Snapshot,
    foreign::{
        Authority, ForeignAnchor, ForeignAttach, ForeignPrepare, ForeignRetirement, Operation,
        eligible_anchor,
    },
};
use accesskit::{
    ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Node as NativeNode,
    NodeId, TreeId, TreeInfo, TreeUpdate,
};
use std::{
    collections::{BTreeMap, VecDeque},
    hash::{Hash, Hasher},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::Notify;

const ROOT: NodeId = NodeId(0);
const MAX_REQUESTS: usize = 32;

#[derive(Default)]
struct Inbox {
    activation: Activation,
    activation_pending: bool,
    focused: bool,
    foreign: Option<Weak<Operation>>,
    routes: BTreeMap<NodeId, Route>,
    requests: VecDeque<Queued>,
}

struct Queued {
    native_id: NodeId,
    request: Request,
}

struct Route {
    epoch: u64,
    target: u64,
    actions: Vec<Action>,
}

#[derive(Default)]
struct Shared {
    inbox: Mutex<Inbox>,
    wake: Notify,
}

impl Shared {
    fn change_activation(&self, active: bool) {
        let mut inbox = self.inbox.lock().expect("accessibility inbox");
        let generation = inbox.activation.generation.checked_add(1);
        inbox.activation = Activation {
            generation: generation.unwrap_or(u64::MAX),
            active: active && generation.is_some(),
        };
        let foreign = inbox
            .foreign
            .take()
            .and_then(|operation| operation.upgrade());
        if let Some(operation) = &foreign {
            operation.close_gate();
        }
        inbox.activation_pending = true;
        inbox.requests.clear();
        inbox.routes.clear();
        drop(inbox);
        if let Some(operation) = foreign {
            operation.invalidate();
        }
        self.wake.notify_one();
    }
}

/// A stable, cloneable subscription identity. Only one consumer should await
/// events from an adapter. Activation/deactivation bypass the bounded action
/// queue, so a busy client cannot suppress a tree revocation or activation.
#[derive(Clone)]
pub struct Events(Arc<Shared>);

impl PartialEq for Events {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Events {}
impl Hash for Events {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl Events {
    pub async fn next(&self) -> Event {
        loop {
            let wake = self.0.wake.notified();
            {
                let mut inbox = self.0.inbox.lock().expect("accessibility inbox");
                if inbox.activation_pending {
                    inbox.activation_pending = false;
                    return Event::Activation(inbox.activation);
                }
                if let Some(request) = inbox.requests.pop_front() {
                    return Event::Action(request.request);
                }
            }
            wake.await;
        }
    }
}

#[derive(Clone)]
struct Handlers(Arc<Shared>);

impl ActivationHandler for Handlers {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.change_activation(true);
        // AccessKit installs its own temporary tree until the UI measures the
        // current layout and submits the full initial update.
        None
    }
}

impl DeactivationHandler for Handlers {
    fn deactivate_accessibility(&mut self) {
        self.0.change_activation(false);
    }
}

impl ActionHandler for Handlers {
    fn do_action(&mut self, request: ActionRequest) {
        if request.target_tree != TreeId::ROOT {
            return;
        }
        let Some(action) = Action::from_request(&request) else {
            return;
        };
        let mut inbox = self.0.inbox.lock().expect("accessibility inbox");
        if !inbox.activation.active || !inbox.focused || inbox.requests.len() >= MAX_REQUESTS {
            return;
        }
        let Some(route) = inbox.routes.get(&request.target_node) else {
            return;
        };
        if !route.actions.contains(&action) {
            return;
        }
        let accepted = Request {
            generation: inbox.activation.generation,
            epoch: route.epoch,
            target: route.target,
            action,
        };
        inbox.requests.push_back(Queued {
            native_id: request.target_node,
            request: accepted,
        });
        drop(inbox);
        self.0.wake.notify_one();
    }
}

/// Owns one window's Unix accessibility adapter. Call this on the UI owner
/// thread only; its workers never call into the application directly.
pub struct Adapter {
    shared: Arc<Shared>,
    native: accesskit_unix::Adapter,
    epoch: u64,
    generation: Option<u64>,
    next_id: u64,
    ids: BTreeMap<u64, NodeId>,
    published: BTreeMap<NodeId, NativeNode>,
    bounds: Bounds,
    focus: NodeId,
    foreign: Option<Arc<Operation>>,
    foreign_epoch: u64,
}

impl Default for Adapter {
    fn default() -> Self {
        Self::new()
    }
}

impl Adapter {
    pub fn new() -> Self {
        let shared = Arc::new(Shared::default());
        let handlers = Handlers(shared.clone());
        let native = accesskit_unix::Adapter::new(handlers.clone(), handlers.clone(), handlers);
        Self {
            shared,
            native,
            epoch: 0,
            generation: None,
            next_id: 1,
            ids: BTreeMap::new(),
            published: BTreeMap::new(),
            bounds: Bounds::default(),
            focus: ROOT,
            foreign: None,
            foreign_epoch: 0,
        }
    }

    pub fn events(&self) -> Events {
        Events(self.shared.clone())
    }

    pub fn activation(&self) -> Activation {
        self.shared
            .inbox
            .lock()
            .expect("accessibility inbox")
            .activation
    }

    pub fn set_window_focus(&mut self, focused: bool) {
        if !focused {
            let _ = self.revoke_foreign_child();
        }
        {
            let mut inbox = self.shared.inbox.lock().expect("accessibility inbox");
            inbox.focused = focused;
            if !focused {
                inbox.requests.clear();
            }
        }
        self.native.update_window_focus_state(focused);
    }

    /// Prepare an anchor for a currently measured and published document
    /// region. The scope/activation identity must match the UI owner. The
    /// separate publication epoch is monotonic even within one scope.
    pub fn prepare_foreign_anchor(
        &mut self,
        generation: u64,
        scope_epoch: u64,
        target: u64,
    ) -> Option<ForeignPrepare> {
        self.reap_foreign();
        if self.foreign.is_some()
            || self.generation != Some(generation)
            || self.epoch != scope_epoch
            || target == 0
        {
            return None;
        }
        let node = *self.ids.get(&target)?;
        if !eligible_anchor(self.published.get(&node)?, self.bounds.rect()) {
            return None;
        }
        let epoch = self.foreign_epoch.checked_add(1)?;
        let authority = Authority {
            generation,
            scope_epoch,
            target,
            epoch,
        };
        let operation = Operation::new(authority, node);
        {
            let mut inbox = self.shared.inbox.lock().expect("accessibility inbox");
            if !inbox.activation.active
                || inbox.activation.generation != generation
                || !inbox.focused
            {
                return None;
            }
            inbox.foreign = Some(Arc::downgrade(&operation));
        }
        self.foreign_epoch = epoch;
        self.foreign = Some(operation.clone());
        let (pending, reply) = ForeignPrepare::channel(operation.clone());
        if !self
            .native
            .prepare_foreign_anchor(node, epoch, move |anchor| reply.complete(anchor))
        {
            // The request was never queued, so no native token can arrive.
            // This is not an unacknowledged retirement of an existing slot.
            operation.invalidate();
            self.foreign = None;
            self.shared
                .inbox
                .lock()
                .expect("accessibility inbox")
                .foreign = None;
            return None;
        }
        Some(pending)
    }

    /// Attach only an in-process trusted broker's own public reference. The
    /// pinned Unix hook authenticates the unique bus owner, current PID and
    /// reserved epoch namespace against the actual public AT-SPI bus.
    pub fn attach_foreign_child(
        &mut self,
        anchor: &ForeignAnchor,
        owner: &str,
        path: &str,
    ) -> Option<ForeignAttach> {
        self.reap_foreign();
        let operation = self.foreign.as_ref()?.clone();
        if !Arc::ptr_eq(&operation, anchor.operation())
            || !anchor.is_live()
            || self.generation != Some(anchor.generation())
            || self.epoch != anchor.scope_epoch()
            || self.ids.get(&anchor.target()) != Some(&operation.node)
            || !self
                .published
                .get(&operation.node)
                .is_some_and(|node| eligible_anchor(node, self.bounds.rect()))
        {
            return None;
        }
        {
            let inbox = self.shared.inbox.lock().expect("accessibility inbox");
            if !inbox.activation.active
                || inbox.activation.generation != anchor.generation()
                || !inbox.focused
            {
                return None;
            }
        }
        // Only the broker root for this precise publication is eligible,
        // never another node of the broker tree or another generation.
        let expected = format!("/org/a11y/radiance/bridge/e{}/n1", anchor.epoch());
        let address = accesskit_unix::ForeignChildAddress::new(owner, path, std::process::id());
        let Some(address) = address.filter(|_| path == expected) else {
            let _ = self.revoke_foreign_child();
            return None;
        };
        if !operation.start_attach() {
            return None;
        }
        let (pending, reply) = ForeignAttach::channel(operation.clone());
        if !self
            .native
            .attach_foreign_child(anchor.native(), address, move |ok| reply.complete(ok))
        {
            operation.invalidate();
            self.reap_foreign();
            return None;
        }
        Some(pending)
    }

    /// Synchronously close the shared witness and the native link before
    /// changing scope. Broker RPCs must check the witness before and after
    /// asynchronous work. Removing exported broker objects can follow on
    /// its worker; no caller must keep serving cached stale public objects.
    pub fn revoke_foreign_child(&mut self) -> Option<ForeignRetirement> {
        let retirement = self
            .foreign
            .as_ref()
            .map(|operation| operation.retirement());
        self.reap_foreign();
        retirement
    }

    /// Obtain the existing retirement completion after automatic scope,
    /// focus, activation, owner loss or dropped asynchronous work. This
    /// does not revoke an active publication, and introduces no polling.
    pub fn foreign_retirement(&self) -> Option<ForeignRetirement> {
        self.foreign
            .as_ref()
            .filter(|operation| !operation.is_live())
            .map(|operation| operation.retirement())
    }

    fn reap_foreign(&mut self) {
        let Some(operation) = &self.foreign else {
            return;
        };
        if operation.is_live() {
            return;
        }
        operation.invalidate();
        // A new activation has discarded the old public Bus. Within the
        // same activation never issue a second token without a positive ACK.
        match operation.settled() {
            Some(true) => (),
            Some(false) if self.activation().generation != operation.authority.generation => (),
            _ => return,
        }
        self.foreign = None;
        self.shared
            .inbox
            .lock()
            .expect("accessibility inbox")
            .foreign = None;
    }

    fn validate_foreign_publication(
        &mut self,
        snapshot: &Snapshot,
        ids: &BTreeMap<u64, NodeId>,
        tree_nodes: &BTreeMap<NodeId, NativeNode>,
    ) {
        let Some(operation) = &self.foreign else {
            return;
        };
        // Changing the anchor's positive clipped bounds, native identity,
        // role, children, or the containing window invalidates its lease.
        // Ordinary unrelated controls can update without rebuilding it.
        let node = operation.node;
        let valid = operation.authority.generation == snapshot.generation
            && operation.authority.scope_epoch == snapshot.epoch
            && ids.get(&operation.authority.target) == Some(&node)
            && snapshot.bounds == self.bounds
            && tree_nodes.get(&node) == self.published.get(&node)
            && tree_nodes
                .get(&node)
                .is_some_and(|node| eligible_anchor(node, snapshot.bounds.rect()));
        if !valid {
            let _ = self.revoke_foreign_child();
        } else {
            self.reap_foreign();
        }
    }

    /// Retire old references before replacing or obscuring the underlying
    /// view. The scope epoch may not move backwards.
    pub fn revoke(&mut self, epoch: u64) {
        if epoch < self.epoch {
            return;
        }
        let _ = self.revoke_foreign_child();
        self.epoch = epoch;
        self.ids.clear();
        self.clear_routes();
        let activation = self.activation();
        if activation.active {
            let snapshot = Snapshot {
                generation: activation.generation,
                epoch,
                bounds: self.bounds,
                nodes: Vec::new(),
                focus: None,
            };
            let _ = self.publish_valid(snapshot);
        } else {
            self.published.clear();
            self.generation = None;
            self.focus = ROOT;
        }
    }

    fn clear_routes(&self) {
        let mut inbox = self.shared.inbox.lock().expect("accessibility inbox");
        inbox.routes.clear();
        inbox.requests.clear();
    }

    /// Clear retained semantic data when the reader is no longer active.
    /// The activation callback revokes request authority immediately;
    /// the UI owner invokes this after consuming the activation event.
    pub fn deactivate(&mut self) {
        if !self.activation().active {
            let _ = self.revoke_foreign_child();
            self.ids.clear();
            self.published.clear();
            self.generation = None;
            self.focus = ROOT;
        }
    }

    /// Publish one validated snapshot. A stale generation or epoch cannot
    /// replace the current tree. Invalid current input retires old references.
    pub fn publish(&mut self, snapshot: Snapshot) -> bool {
        let activation = self.activation();
        if !activation.active
            || activation.generation != snapshot.generation
            || snapshot.epoch < self.epoch
        {
            return false;
        }
        if !snapshot.valid() {
            self.revoke(snapshot.epoch);
            return false;
        }
        if snapshot.epoch > self.epoch {
            let _ = self.revoke_foreign_child();
            self.epoch = snapshot.epoch;
            self.ids.clear();
            self.clear_routes();
        }
        self.publish_valid(snapshot)
    }

    fn publish_valid(&mut self, snapshot: Snapshot) -> bool {
        if self.generation != Some(snapshot.generation) {
            let _ = self.revoke_foreign_child();
            self.ids.clear();
            self.published.clear();
            self.focus = ROOT;
        }
        // Never assign a retired native ID to a new node, even if the
        // application uses a compact structural key again.
        let mut ids = BTreeMap::new();
        for node in &snapshot.nodes {
            let native_id = if let Some(id) = self.ids.get(&node.id) {
                *id
            } else {
                let Some(next) = self.next_id.checked_add(1) else {
                    let _ = self.revoke_foreign_child();
                    self.clear_routes();
                    return false;
                };
                let id = NodeId(self.next_id);
                self.next_id = next;
                id
            };
            ids.insert(node.id, native_id);
        }

        let mut children: BTreeMap<u64, Vec<NodeId>> = BTreeMap::new();
        for node in &snapshot.nodes {
            children.entry(node.parent).or_default().push(ids[&node.id]);
        }
        let mut tree_nodes = BTreeMap::new();
        tree_nodes.insert(
            ROOT,
            root_node(snapshot.bounds, children.remove(&0).unwrap_or_default()),
        );
        let mut routes = BTreeMap::new();
        for node in &snapshot.nodes {
            let id = ids[&node.id];
            let mut native = node.native();
            if let Some(items) = children.remove(&node.id) {
                native.set_children(items);
            }
            if let Some(control) = node.controls {
                native.set_controls(vec![ids[&control]]);
            }
            if let Some(descendant) = node.active_descendant {
                native.set_active_descendant(ids[&descendant]);
            }
            if !node.disabled && !node.actions.is_empty() {
                routes.insert(
                    id,
                    Route {
                        epoch: snapshot.epoch,
                        target: node.id,
                        actions: node.actions.clone(),
                    },
                );
            }
            tree_nodes.insert(id, native);
        }
        self.validate_foreign_publication(&snapshot, &ids, &tree_nodes);
        let focus = snapshot.focus.map_or(ROOT, |id| ids[&id]);
        let fresh = self.generation != Some(snapshot.generation);
        if !fresh && self.published == tree_nodes && self.focus == focus {
            let activation = self.activation();
            return activation.active && activation.generation == snapshot.generation;
        }
        let nodes = tree_nodes
            .iter()
            .filter(|(id, node)| fresh || self.published.get(id) != Some(*node))
            .map(|(id, node)| (*id, node.clone()))
            .collect();
        let update = TreeUpdate {
            nodes,
            tree: fresh.then(tree_info),
            tree_id: TreeId::ROOT,
            focus,
        };
        let mut applied = false;
        self.native.update_if_active(|| {
            // The native adapter may have deactivated/reactivated while the
            // snapshot was prepared. Never send an earlier scope into a newly
            // activated tree. Do not hold our mutex across adapter calls.
            let mut inbox = self.shared.inbox.lock().expect("accessibility inbox");
            if inbox.activation.active && inbox.activation.generation == snapshot.generation {
                inbox.routes = routes;
                // Retain only requests for the same still-published native ID.
                // The UI also revalidates requests it already received.
                let pending = std::mem::take(&mut inbox.requests);
                inbox.requests = pending
                    .into_iter()
                    .filter(|queued| {
                        let r = queued.request;
                        r.generation == snapshot.generation
                            && r.epoch == snapshot.epoch
                            && inbox.routes.get(&queued.native_id).is_some_and(|route| {
                                route.target == r.target && route.actions.contains(&r.action)
                            })
                    })
                    .collect();
                applied = true;
                update
            } else {
                inbox.routes.clear();
                inbox.requests.clear();
                empty_update(snapshot.bounds)
            }
        });
        if applied {
            self.generation = Some(snapshot.generation);
            self.ids = ids;
            self.published = tree_nodes;
            self.bounds = snapshot.bounds;
            self.focus = focus;
        } else {
            let _ = self.revoke_foreign_child();
            self.generation = None;
            self.ids.clear();
            self.published.clear();
            self.focus = ROOT;
        }
        applied
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        let _ = self.revoke_foreign_child();
        self.shared.change_activation(false);
    }
}

fn root_node(bounds: Bounds, children: Vec<NodeId>) -> NativeNode {
    let mut root = NativeNode::new(accesskit::Role::Window);
    root.set_label("Radiance");
    root.set_bounds(bounds.rect());
    root.set_children(children);
    root
}

fn tree_info() -> TreeInfo {
    let mut info = TreeInfo::new(ROOT);
    info.toolkit_name = Some("Iced".into());
    info.toolkit_version = Some("0.14.0".into());
    info
}

fn empty_update(bounds: Bounds) -> TreeUpdate {
    TreeUpdate {
        nodes: vec![(ROOT, root_node(bounds, Vec::new()))],
        tree: Some(tree_info()),
        tree_id: TreeId::ROOT,
        focus: ROOT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(target: u64, action: accesskit::Action) -> ActionRequest {
        ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: NodeId(target),
            data: None,
        }
    }

    #[test]
    fn new_activation_revokes_inflight_foreign_authority_without_waiting_for_ui() {
        let shared = Arc::new(Shared::default());
        let mut handlers = Handlers(shared.clone());
        handlers.request_initial_tree();
        let operation = Operation::new(
            Authority {
                generation: 1,
                scope_epoch: 2,
                target: 3,
                epoch: 4,
            },
            NodeId(5),
        );
        shared.inbox.lock().unwrap().foreign = Some(Arc::downgrade(&operation));
        assert!(operation.is_live());
        handlers.deactivate_accessibility();
        assert!(!operation.is_live());
        handlers.request_initial_tree();
        assert!(!operation.is_live());
        assert!(shared.inbox.lock().unwrap().foreign.is_none());
    }

    #[tokio::test]
    async fn activation_notifications_survive_a_saturated_action_queue() {
        let shared = Arc::new(Shared::default());
        let events = Events(shared.clone());
        let mut handlers = Handlers(shared.clone());
        assert!(handlers.request_initial_tree().is_none());
        assert_eq!(
            events.next().await,
            Event::Activation(Activation {
                generation: 1,
                active: true
            })
        );
        {
            let mut inbox = shared.inbox.lock().unwrap();
            inbox.focused = true;
            inbox.routes.insert(
                NodeId(47),
                Route {
                    epoch: 4,
                    target: 5,
                    actions: vec![Action::Activate],
                },
            );
        }
        for _ in 0..(MAX_REQUESTS + 5) {
            handlers.do_action(request(47, accesskit::Action::Click));
        }
        assert_eq!(shared.inbox.lock().unwrap().requests.len(), MAX_REQUESTS);
        handlers.deactivate_accessibility();
        handlers.request_initial_tree();
        assert_eq!(
            events.next().await,
            Event::Activation(Activation {
                generation: 3,
                active: true
            })
        );
        let inbox = shared.inbox.lock().unwrap();
        assert!(inbox.requests.is_empty());
        assert!(inbox.routes.is_empty());
    }

    #[tokio::test]
    async fn only_current_focused_and_advertised_typed_actions_are_queued() {
        let shared = Arc::new(Shared::default());
        let events = Events(shared.clone());
        let mut handlers = Handlers(shared.clone());
        handlers.request_initial_tree();
        let _ = events.next().await;
        {
            let mut inbox = shared.inbox.lock().unwrap();
            inbox.routes.insert(
                NodeId(1),
                Route {
                    epoch: 7,
                    target: 9,
                    actions: vec![Action::Activate],
                },
            );
        }
        handlers.do_action(request(1, accesskit::Action::Click));
        assert!(shared.inbox.lock().unwrap().requests.is_empty());
        shared.inbox.lock().unwrap().focused = true;
        handlers.do_action(request(99, accesskit::Action::Click));
        handlers.do_action(request(1, accesskit::Action::Focus));
        let mut invalid = request(1, accesskit::Action::Click);
        invalid.data = Some(accesskit::ActionData::NumericValue(3.0));
        handlers.do_action(invalid);
        assert!(shared.inbox.lock().unwrap().requests.is_empty());
        handlers.do_action(request(1, accesskit::Action::Click));
        assert_eq!(
            events.next().await,
            Event::Action(Request {
                generation: 1,
                epoch: 7,
                target: 9,
                action: Action::Activate,
            })
        );
    }
}
