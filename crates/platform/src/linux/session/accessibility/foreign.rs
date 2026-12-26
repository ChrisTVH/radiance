//! Application-scoped, revocable foreign document publication.
//!
//! Only a measured, published native region can mint an anchor. The private
//! WebKit bus, document nodes and actions never enter this interface.

use accesskit::{Node, NodeId, Rect, Role};
use accesskit_unix::ForeignAnchor as NativeAnchor;
pub use accesskit_unix::{ForeignPublicBus, ForeignPublicRef};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{oneshot, watch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Authority {
    pub generation: u64,
    pub scope_epoch: u64,
    pub target: u64,
    pub epoch: u64,
}

pub(super) struct Operation {
    pub authority: Authority,
    pub node: NodeId,
    live: AtomicBool,
    native: Mutex<NativeState>,
    attach_started: AtomicBool,
    settled: watch::Sender<Option<bool>>,
}

struct NativeState {
    prepared: Prepared,
    retirement_started: bool,
}

enum Prepared {
    Pending,
    Complete(Option<NativeAnchor>),
    Failed,
}

impl Operation {
    pub fn new(authority: Authority, node: NodeId) -> Arc<Self> {
        let (settled, _) = watch::channel(None);
        Arc::new(Self {
            authority,
            node,
            live: AtomicBool::new(true),
            native: Mutex::new(NativeState {
                prepared: Prepared::Pending,
                retirement_started: false,
            }),
            attach_started: AtomicBool::new(false),
            settled,
        })
    }

    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
            && match &self.native.lock().expect("foreign anchor").prepared {
                Prepared::Pending => true,
                Prepared::Complete(anchor) => anchor.as_ref().is_some_and(NativeAnchor::is_live),
                Prepared::Failed => false,
            }
    }

    pub fn close_gate(&self) {
        self.live.store(false, Ordering::Release);
    }

    pub fn invalidate(&self) {
        self.close_gate();
        self.begin_retirement();
    }

    pub fn complete(&self, native: Option<NativeAnchor>) {
        {
            let mut state = self.native.lock().expect("foreign anchor");
            if matches!(state.prepared, Prepared::Pending) {
                if native.is_none() {
                    self.close_gate();
                }
                state.prepared = Prepared::Complete(native);
            }
        }
        self.begin_retirement();
    }

    pub fn prepare_failed(&self) {
        self.close_gate();
        {
            let mut state = self.native.lock().expect("foreign anchor");
            if matches!(state.prepared, Prepared::Pending) {
                state.prepared = Prepared::Failed;
            }
        }
        self.begin_retirement();
    }

    fn begin_retirement(&self) {
        if self.live.load(Ordering::Acquire) {
            return;
        }
        // Do not hold the slot lock while enqueuing native work. Exactly
        // one worker ACK owns settlement, even when callbacks race with blur.
        let token = {
            let mut state = self.native.lock().expect("foreign anchor");
            if state.retirement_started {
                return;
            }
            let token = match &state.prepared {
                Prepared::Pending => return,
                Prepared::Complete(None) => {
                    state.retirement_started = true;
                    self.settled.send_replace(Some(true));
                    return;
                }
                Prepared::Failed => {
                    state.retirement_started = true;
                    self.settled.send_replace(Some(false));
                    return;
                }
                Prepared::Complete(Some(anchor)) => anchor.clone(),
            };
            state.retirement_started = true;
            token
        };
        let reply = RetireReply(Some(self.settled.clone()));
        // Marks the native link synchronously, then queues structural events.
        // If the receiver has stopped, dropping the callback signals failure.
        let _ = token.retire(move |ok| reply.complete(ok));
    }

    pub fn retirement(&self) -> ForeignRetirement {
        self.invalidate();
        ForeignRetirement(self.settled.subscribe())
    }

    pub fn settled(&self) -> Option<bool> {
        *self.settled.borrow()
    }

    pub fn start_attach(&self) -> bool {
        !self.attach_started.swap(true, Ordering::AcqRel)
    }
}

struct RetireReply(Option<watch::Sender<Option<bool>>>);

impl RetireReply {
    fn complete(mut self, ok: bool) {
        if let Some(sender) = self.0.take() {
            sender.send_replace(Some(ok));
        }
    }
}

impl Drop for RetireReply {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            sender.send_replace(Some(false));
        }
    }
}

/// A stable asynchronous completion. True confirms native removal and
/// structural events (or that no native token was issued). False means
/// no acknowledgement; the owner must not reopen on this activation.
#[derive(Clone)]
pub struct ForeignRetirement(watch::Receiver<Option<bool>>);

impl ForeignRetirement {
    pub async fn resolve(mut self) -> bool {
        loop {
            if let Some(settled) = *self.0.borrow_and_update() {
                return settled;
            }
            if self.0.changed().await.is_err() {
                return false;
            }
        }
    }
}

/// The public parent and application are real objects of the owning native
/// window. This token contains no private bus or source reference.
#[derive(Clone)]
pub struct ForeignAnchor {
    operation: Arc<Operation>,
    native: NativeAnchor,
}

impl fmt::Debug for ForeignAnchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForeignAnchor")
            .field("authority", &self.operation.authority)
            .field("live", &self.is_live())
            .finish_non_exhaustive()
    }
}

impl ForeignAnchor {
    pub fn epoch(&self) -> u64 {
        self.operation.authority.epoch
    }

    pub fn generation(&self) -> u64 {
        self.operation.authority.generation
    }

    pub fn scope_epoch(&self) -> u64 {
        self.operation.authority.scope_epoch
    }

    pub fn target(&self) -> u64 {
        self.operation.authority.target
    }

    pub fn parent(&self) -> &ForeignPublicRef {
        self.native.parent()
    }

    pub fn application(&self) -> &ForeignPublicRef {
        self.native.application()
    }

    pub fn public_bus(&self) -> &ForeignPublicBus {
        self.native.public_bus()
    }

    /// The broker must check this witness before returning any document data
    /// or dispatching an action, including after every asynchronous operation.
    pub fn is_live(&self) -> bool {
        self.operation.live.load(Ordering::Acquire) && self.native.is_live()
    }

    pub(super) fn operation(&self) -> &Arc<Operation> {
        &self.operation
    }

    pub(super) fn native(&self) -> &NativeAnchor {
        &self.native
    }
}

pub struct ForeignPrepare {
    operation: Arc<Operation>,
    result: Option<oneshot::Receiver<Option<ForeignAnchor>>>,
    delivered: bool,
}

impl ForeignPrepare {
    pub(super) fn channel(operation: Arc<Operation>) -> (Self, PrepareReply) {
        let (sender, receiver) = oneshot::channel();
        (
            Self {
                operation: operation.clone(),
                result: Some(receiver),
                delivered: false,
            },
            PrepareReply {
                operation,
                sender: Some(sender),
            },
        )
    }

    pub async fn resolve(mut self) -> Option<ForeignAnchor> {
        let result = self.result.take()?.await.ok().flatten()?;
        if !result.is_live() {
            return None;
        }
        self.delivered = true;
        Some(result)
    }
}

impl Drop for ForeignPrepare {
    fn drop(&mut self) {
        if !self.delivered {
            self.operation.invalidate();
        }
    }
}

pub(super) struct PrepareReply {
    operation: Arc<Operation>,
    sender: Option<oneshot::Sender<Option<ForeignAnchor>>>,
}

impl PrepareReply {
    pub fn complete(mut self, native: Option<NativeAnchor>) {
        // Always retain a returned token for owner-side retirement, even if
        // the waiting UI task was canceled during this request.
        self.operation.complete(native.clone());
        let anchor = native
            .map(|native| ForeignAnchor {
                operation: self.operation.clone(),
                native,
            })
            .filter(ForeignAnchor::is_live);
        if self
            .sender
            .take()
            .is_some_and(|sender| sender.send(anchor).is_err())
        {
            self.operation.invalidate();
        }
    }
}

impl Drop for PrepareReply {
    fn drop(&mut self) {
        if self.sender.is_some() {
            self.operation.prepare_failed();
        }
    }
}

pub struct ForeignAttach {
    operation: Arc<Operation>,
    result: Option<oneshot::Receiver<bool>>,
    delivered: bool,
}

impl ForeignAttach {
    pub(super) fn channel(operation: Arc<Operation>) -> (Self, AttachReply) {
        let (sender, receiver) = oneshot::channel();
        (
            Self {
                operation: operation.clone(),
                result: Some(receiver),
                delivered: false,
            },
            AttachReply {
                operation,
                sender: Some(sender),
            },
        )
    }

    pub async fn resolve(mut self) -> bool {
        let ok = match self.result.take() {
            Some(receiver) => receiver.await.unwrap_or(false),
            None => false,
        };
        self.delivered = ok && self.operation.is_live();
        self.delivered
    }
}

impl Drop for ForeignAttach {
    fn drop(&mut self) {
        if !self.delivered {
            self.operation.invalidate();
        }
    }
}

pub(super) struct AttachReply {
    operation: Arc<Operation>,
    sender: Option<oneshot::Sender<bool>>,
}

impl AttachReply {
    pub fn complete(mut self, attached: bool) {
        let ok = attached && self.operation.is_live();
        if !ok
            || self
                .sender
                .take()
                .is_some_and(|sender| sender.send(ok).is_err())
        {
            self.operation.invalidate();
        }
    }
}

impl Drop for AttachReply {
    fn drop(&mut self) {
        if self.sender.is_some() {
            self.operation.invalidate();
        }
    }
}

/// Accept only a visible, positive, clipped, enabled native leaf. The entire
/// browser/document authority is still supplied separately by the UI owner.
pub(super) fn eligible_anchor(node: &Node, window: Rect) -> bool {
    matches!(node.role(), Role::Pane | Role::WebView)
        && node.children().is_empty()
        && !node.is_disabled()
        && node.bounds().is_some_and(|bounds| {
            bounds.x0 >= window.x0
                && bounds.y0 >= window.y0
                && bounds.x1 <= window.x1
                && bounds.y1 <= window.y1
                && bounds.x1 > bounds.x0
                && bounds.y1 > bounds.y0
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authority() -> Authority {
        Authority {
            generation: 1,
            scope_epoch: 2,
            target: 3,
            epoch: 4,
        }
    }

    #[test]
    fn only_real_clipped_enabled_leaf_is_eligible() {
        let window = Rect::new(0., 0., 800., 600.);
        let bounds = Rect::new(10., 20., 400., 500.);
        for role in [Role::Pane, Role::WebView] {
            let mut node = Node::new(role);
            node.set_bounds(bounds);
            assert!(eligible_anchor(&node, window));
            node.set_children(vec![NodeId(1)]);
            assert!(!eligible_anchor(&node, window));
            node.set_children(Vec::new());
            node.set_disabled();
            assert!(!eligible_anchor(&node, window));
            node.clear_disabled();
            node.set_bounds(Rect::new(10., 20., 801., 500.));
            assert!(!eligible_anchor(&node, window));
            node.set_bounds(Rect::new(10., 20., 10., 500.));
            assert!(!eligible_anchor(&node, window));
        }
        let mut ordinary = Node::new(Role::Button);
        ordinary.set_bounds(bounds);
        assert!(!eligible_anchor(&ordinary, window));
    }

    #[tokio::test]
    async fn cancellation_closes_authority_but_waits_for_late_prepare_result() {
        let operation = Operation::new(authority(), NodeId(5));
        let (pending, callback) = ForeignPrepare::channel(operation.clone());
        assert!(operation.is_live());
        drop(pending);
        assert!(!operation.is_live());
        let retired = operation.retirement();
        assert!(operation.settled().is_none());
        drop(callback);
        assert!(!retired.resolve().await);
        assert_eq!(operation.settled(), Some(false));
    }

    #[tokio::test]
    async fn failure_does_not_deliver_authority_or_reopen_canceled_slot() {
        let operation = Operation::new(authority(), NodeId(5));
        let (pending, reply) = ForeignPrepare::channel(operation.clone());
        operation.invalidate();
        reply.complete(None);
        assert!(pending.resolve().await.is_none());
        assert!(!operation.is_live());
        assert!(operation.retirement().resolve().await);
        assert_eq!(operation.settled(), Some(true));
    }

    #[test]
    fn public_token_is_a_thread_safe_witness_and_completion_futures_are_send() {
        fn assert_send<T: Send>() {}
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ForeignAnchor>();
        assert_send::<ForeignPrepare>();
        assert_send::<ForeignAttach>();
        assert_send::<ForeignRetirement>();
    }

    #[test]
    fn attachment_is_single_use_and_cancellation_invalidates() {
        let operation = Operation::new(authority(), NodeId(5));
        assert!(operation.start_attach());
        assert!(!operation.start_attach());
        let (pending, callback) = ForeignAttach::channel(operation.clone());
        drop(callback);
        drop(pending);
        assert!(!operation.is_live());
    }
}
