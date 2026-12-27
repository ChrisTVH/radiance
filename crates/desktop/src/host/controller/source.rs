//! Active document discovery and revocable single-window semantic graft.
use super::{
    graft::{self, Attempt, Bootstrap, Event, Retirement},
    *,
};
use crate::accessibility::RegionStamp;
use iced::{
    Rectangle,
    advanced::widget::{Id, Operation, operation::Outcome},
    task::Handle,
};
use radiance_desktop::browser_bridge::{SourceDocument, SourceQuery, SourceReply};
use radiance_platform::accessibility::ForeignAnchor;
use radiance_platform::browser_source::ResolvedSource;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Key {
    host: u64,
    tab: u64,
    frame: u64,
    revision: u64,
    surface: u64,
    pub(super) geometry: u64,
    viewport: Viewport,
    pub(super) region: RegionStamp,
    framebuffer: [u32; 2],
}

#[derive(Clone, Copy)]
struct Pending {
    query: SourceQuery,
    key: Key,
    outer: Rectangle,
}

/// Hand off only to a trusted, epoch-bound broker; never to an AT client.
/// Rectangles are raw logical view and the measured outer Iced slot; final
/// clipping, source root WINDOW transform, and public epoch belong to broker.
pub(super) struct ResolvedView {
    pub(super) key: Key,
    pub query: SourceQuery,
    pub document: SourceDocument,
    pub outer: Rectangle,
    pub viewport_size: [u32; 2],
    pub framebuffer: [u32; 2],
    pub source: ResolvedSource,
}

#[derive(Default)]
pub(super) struct SourceState {
    host: u64,
    revision: u64,
    policy: bool,
    unsupported_host: bool,
    last_request: u64,
    attempted: Option<Key>,
    pending: Option<Pending>,
    resolving: Option<(Pending, Handle)>,
    resolved: Option<ResolvedView>,
    graft: Option<Attempt>,
    retiring: Option<Retirement>,
    failed_reader: Option<u64>,
    broker_retirement_failed: bool,
    reveal_wait: Option<Key>,
}

impl SourceState {
    pub(super) fn revoke(&mut self) {
        self.attempted = None;
        self.pending = None;
        if let Some((_, task)) = self.resolving.take() {
            task.abort();
        }
        self.resolved = None;
        self.reveal_wait = None;
    }

    fn attach(&mut self, host: u64) {
        if self.host != host {
            self.revoke();
            self.host = host;
            self.revision = 0;
            self.policy = false;
            self.unsupported_host = false;
            self.last_request = 0;
        }
    }

    fn observe_revision(&mut self, host: u64, revision: u64) {
        self.attach(host);
        if revision > self.revision {
            self.revoke();
            self.revision = revision;
        }
    }

    fn prepare(&mut self, key: Key, outer: Rectangle) -> Option<Pending> {
        if self.attempted != Some(key)
            || self.pending.is_some()
            || self.resolving.is_some()
            || outer.width <= 0.
            || outer.height <= 0.
            || ![outer.x, outer.y, outer.width, outer.height]
                .into_iter()
                .all(f32::is_finite)
        {
            return None;
        }
        self.last_request = self.last_request.checked_add(1)?;
        let query = SourceQuery {
            host: key.host,
            request: self.last_request,
            tab: key.tab,
            frame: key.frame,
            revision: key.revision,
        };
        if !query.valid() {
            return None;
        }
        let pending = Pending { query, key, outer };
        self.pending = Some(pending);
        Some(pending)
    }

    fn take_reply(&mut self, current: Option<Key>, reply: &SourceReply) -> Option<Pending> {
        // A stale response cannot revoke a newer outstanding request.
        let pending = self.pending.filter(|p| p.query == reply.query)?;
        self.pending = None;
        if reply.revision > self.revision {
            self.observe_revision(self.host, reply.revision);
            return None;
        }
        (current == Some(pending.key)
            && reply.revision == self.revision
            && reply.document.as_ref().is_some_and(SourceDocument::valid))
        .then_some(pending)
    }
}

fn page_id() -> Id {
    Id::new(super::surface::PAGE_FOCUS)
}

#[derive(Default)]
struct MeasurePage {
    bounds: Option<Rectangle>,
    duplicate: bool,
}
impl Operation<Option<Rectangle>> for MeasurePage {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<Option<Rectangle>>)) {
        visit(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(ui_chrome::PAGE)) {
            self.duplicate |= self.bounds.replace(bounds).is_some();
        }
    }
    fn finish(&self) -> Outcome<Option<Rectangle>> {
        Outcome::Some(if self.duplicate { None } else { self.bounds })
    }
}

impl Desktop {
    fn source_key(&self) -> Option<Key> {
        if !self
            .accessibility
            .as_ref()
            .is_some_and(Accessibility::active)
            || !self.visible()
            || self.app.shutdown_requested
            || self.phase != Phase::Native
            || !self.chrome_ready()
            || !self.chrome.active_page()
            || self.chrome.pending.is_some()
            || self.chrome.page_pending.is_some()
            || self.chrome.replacement_pending.is_some()
            || self.replacement_navigation.is_some()
            || self.chrome.snapshot.last_action_serial != self.chrome.last_sent_action
            || self.chrome.state.menu_open()
            || self.resume_geometry.is_some()
            || self.transition.is_some()
            || !self.presentation.matches_viewport()
            || self.presentation.pending_frame().is_some()
            || self.connection.is_none()
            || !self.source_view.policy
            || matches!(self.source_view.revision, 0 | u64::MAX)
        {
            return None;
        }
        let region = self
            .accessibility
            .as_ref()?
            .region_stamp(&page_id(), false)?;
        let size = self.presentation.frame()?.size();
        let framebuffer = [size.width, size.height];
        if framebuffer
            != radiance_platform::browser_client::frame_size(
                self.viewport.size,
                self.viewport.scale,
            )
        {
            return None;
        }
        Some(Key {
            host: self.gen_id,
            tab: self.chrome.snapshot.active?,
            frame: self.frame_generation,
            revision: self.source_view.revision,
            surface: self.surface_epoch,
            geometry: self.viewport_seq,
            viewport: self.viewport,
            region,
            framebuffer,
        })
    }

    pub(super) fn sync_source_view(&mut self) -> Task<Msg> {
        if self.source_view.host != self.gen_id {
            self.revoke_source_view();
        }
        self.source_view.attach(self.gen_id);
        let reader = self
            .accessibility
            .as_ref()
            .is_some_and(Accessibility::active)
            && self.phase == Phase::Native
            && !self.app.shutdown_requested
            && !self.source_view.unsupported_host;
        if reader != self.source_view.policy {
            self.revoke_source_view();
            self.source_view.revision = 0;
            if reader
                && self
                    .connection
                    .as_mut()
                    .and_then(Connection::source_endpoint)
                    .is_none()
            {
                self.source_view.unsupported_host = true;
                return self.drive_source_retirement();
            }
            self.source_view.policy = reader;
            if self.phase == Phase::Native && !self.send(HostCommand::SourcePolicy(reader)) {
                return Task::batch([self.transport_failure(), self.drive_source_retirement()]);
            }
            return self.drive_source_retirement();
        }

        let key = self.source_key();
        if self
            .source_view
            .graft
            .as_ref()
            .is_some_and(|attempt| Some(attempt.key) != key || !attempt.current())
        {
            let failed = self
                .source_view
                .graft
                .as_ref()
                .map(|a| a.key)
                .filter(|k| Some(*k) == key);
            self.revoke_source_view();
            self.source_view.attempted = failed;
        }
        if let Some(attempt) = self
            .source_view
            .graft
            .as_ref()
            .filter(|a| Some(a.key) == key && a.attached)
            && let Some(worker) = attempt.worker.as_ref()
        {
            worker.focus(self.browser_focused && self.native_input_ready());
        }
        if self
            .source_view
            .retiring
            .as_ref()
            .is_some_and(Retirement::done)
        {
            self.source_view.retiring = None;
        }
        if self.source_view.retiring.is_some() {
            return self.drive_source_retirement();
        }
        let Some(key) = key else {
            self.revoke_source_view();
            return self.drive_source_retirement();
        };
        if self.source_view.broker_retirement_failed
            || self.source_view.failed_reader == Some(key.region.generation)
            || self.source_view.attempted == Some(key)
        {
            return Task::none();
        }
        // Only one reader-triggered wake after the existing reveal fade.
        // No periodic reader or browser query while idle.
        let Some(revealed) = self.presentation.revealed_at() else {
            return Task::none();
        };
        let reveal = std::time::Duration::from_millis(180);
        if let Some(delay) = reveal
            .checked_sub(revealed.elapsed())
            .filter(|d| !d.is_zero())
        {
            if self.source_view.reveal_wait == Some(key) {
                return Task::none();
            }
            self.source_view.reveal_wait = Some(key);
            return Task::future(async move {
                tokio::time::sleep(delay).await;
                Msg::SourceReveal(key)
            });
        }
        if self
            .accessibility
            .as_ref()
            .and_then(|a| a.region_stamp(&page_id(), true))
            != Some(key.region)
        {
            return Task::none();
        }
        self.revoke_source_view();
        if self.source_view.retiring.is_some() {
            return self.drive_source_retirement();
        }
        self.source_view.attempted = Some(key);
        if self
            .connection
            .as_mut()
            .and_then(Connection::source_endpoint)
            .is_none()
        {
            return Task::none();
        }
        iced_runtime::task::widget(MeasurePage::default())
            .map(move |bounds| Msg::SourceMeasured(key, bounds))
    }

    pub(super) fn source_reveal(&mut self, key: Key) -> Task<Msg> {
        if self.source_view.reveal_wait == Some(key) {
            self.source_view.reveal_wait = None;
        }
        Task::none()
    }

    pub(super) fn source_measured(&mut self, key: Key, bounds: Option<Rectangle>) -> Task<Msg> {
        if self.source_key() != Some(key) {
            return Task::none();
        }
        if self
            .accessibility
            .as_ref()
            .and_then(|a| a.region_stamp(&page_id(), true))
            != Some(key.region)
        {
            self.source_view.attempted = None;
            return Task::none();
        }
        let Some(pending) = bounds.and_then(|r| self.source_view.prepare(key, r)) else {
            return Task::none();
        };
        let Some(prepare) = self
            .accessibility
            .as_mut()
            .and_then(|a| a.prepare_foreign(&page_id(), key.region))
        else {
            self.source_view.pending = None;
            if let Some(native) = self
                .accessibility
                .as_ref()
                .and_then(Accessibility::foreign_retirement)
            {
                self.source_view.retiring = Some(Retirement {
                    query: pending.query,
                    reader: key.region.generation,
                    native: Some(native),
                    native_waiting: false,
                    worker_waiting: false,
                    detach_ack: None,
                    deadline: None,
                });
                self.source_view.attempted = None;
                return self.drive_source_retirement();
            }
            return Task::none();
        };
        let query = pending.query;
        let (task, handle) =
            Task::future(async move { Msg::SourceAnchor(query, prepare.resolve().await) })
                .abortable();
        self.source_view.graft = Some(Attempt::new(query, key, handle));
        if !self.send(HostCommand::SourceQuery(query)) {
            self.revoke_source_view();
            return Task::batch([self.transport_failure(), self.drive_source_retirement()]);
        }
        task
    }

    pub(super) fn source_anchor_ready(
        &mut self,
        query: SourceQuery,
        anchor: Option<ForeignAnchor>,
    ) -> Task<Msg> {
        let key = self.source_key();
        let Some(attempt) = self.source_view.graft.as_mut().filter(|a| a.query == query) else {
            return Task::none();
        };
        attempt.prepare = None;
        let Some(anchor) = anchor.filter(|a| {
            a.is_live()
                && Some(attempt.key) == key
                && (a.generation(), a.scope_epoch(), a.target())
                    == (
                        attempt.key.region.generation,
                        attempt.key.region.scope,
                        attempt.key.region.target,
                    )
        }) else {
            return self.source_failed(query);
        };
        attempt.anchor = Some(anchor);
        self.start_graft_bootstrap()
    }

    pub(super) fn source_invalidated(&mut self, revision: u64) -> Task<Msg> {
        if !self.source_view.policy {
            return Task::none();
        }
        if revision > self.source_view.revision {
            self.revoke_source_view();
        }
        self.source_view.observe_revision(self.gen_id, revision);
        Task::none()
    }

    pub(super) fn source_reply(&mut self, reply: SourceReply) -> Task<Msg> {
        let key = self.source_key();
        let query = reply.query;
        let Some(pending) = self.source_view.take_reply(key, &reply) else {
            return self.source_failed(query);
        };
        let Some(document) = reply.document else {
            return Task::none();
        };
        // Reader and visible authority were checked again above. Covering
        // now drops the abortable future and suppresses every late result.
        let Some((endpoint, pid)) = self
            .connection
            .as_mut()
            .and_then(Connection::source_endpoint)
        else {
            return self.source_failed(query);
        };
        let request = pending.query;
        let (task, handle) = Task::future(async move {
            let result = endpoint.resolve(pid, &document.token).await.ok();
            Msg::SourceResolved(request, document, result)
        })
        .abortable();
        self.source_view.resolving = Some((pending, handle));
        task
    }

    pub(super) fn source_resolved(
        &mut self,
        query: SourceQuery,
        document: SourceDocument,
        source: Option<ResolvedSource>,
    ) -> Task<Msg> {
        if self
            .source_view
            .resolving
            .as_ref()
            .is_none_or(|(p, _)| p.query != query)
        {
            return Task::none();
        }
        let Some((pending, _)) = self.source_view.resolving.take() else {
            return Task::none();
        };
        if self.source_key() == Some(pending.key)
            && let Some(source) = source
        {
            self.source_view.resolved = Some(ResolvedView {
                key: pending.key,
                query,
                document,
                outer: pending.outer,
                viewport_size: pending.key.viewport.size,
                framebuffer: pending.key.framebuffer,
                source,
            });
        } else {
            return self.source_failed(query);
        }
        self.start_graft_bootstrap()
    }

    fn start_graft_bootstrap(&mut self) -> Task<Msg> {
        let current = self.source_key();
        let Some(attempt) = self
            .source_view
            .graft
            .as_mut()
            .filter(|a| Some(a.key) == current && a.bootstrap.is_none() && a.worker.is_none())
        else {
            return Task::none();
        };
        let Some(anchor) = attempt.anchor.as_ref().filter(|a| a.is_live()).cloned() else {
            return Task::none();
        };
        let Some(view) = self
            .source_view
            .resolved
            .take()
            .filter(|v| v.query == attempt.query && Some(v.key) == current)
        else {
            return Task::none();
        };
        let query = attempt.query;
        let (task, handle) = Task::future(async move {
            Msg::GraftBootstrapped(query, graft::bootstrap(view, anchor).await)
        })
        .abortable();
        attempt.bootstrap = Some(handle);
        task
    }

    pub(super) fn graft_bootstrapped(
        &mut self,
        query: SourceQuery,
        ready: Option<Bootstrap>,
    ) -> Task<Msg> {
        let current = self.source_key();
        let Some(attempt) = self.source_view.graft.as_mut().filter(|a| a.query == query) else {
            return Task::none();
        };
        attempt.bootstrap = None;
        let Some(anchor) = attempt
            .anchor
            .as_ref()
            .filter(|a| a.is_live() && Some(attempt.key) == current)
            .cloned()
        else {
            return self.source_failed(query);
        };
        let Some(ready) = ready else {
            return self.source_failed(query);
        };
        let (worker, task) = graft::start(query, ready, anchor);
        attempt.worker = Some(worker);
        task
    }

    pub(super) fn graft_event(&mut self, query: SourceQuery, event: Event) -> Task<Msg> {
        match event {
            Event::Published((owner, path)) => {
                let current = self.source_key();
                let Some(attempt) = self.source_view.graft.as_mut().filter(|a| a.query == query)
                else {
                    return Task::none();
                };
                let Some(anchor) = attempt
                    .anchor
                    .as_ref()
                    .filter(|a| a.is_live() && Some(attempt.key) == current)
                else {
                    return self.source_failed(query);
                };
                let Some(attach) = self.accessibility.as_mut().and_then(|a| {
                    a.attach_foreign(
                        &page_id(),
                        attempt.key.region,
                        anchor,
                        &owner,
                        path.as_str(),
                    )
                }) else {
                    return self.source_failed(query);
                };
                let (task, handle) =
                    Task::future(async move { Msg::GraftAttached(query, attach.resolve().await) })
                        .abortable();
                attempt.attach = Some(handle);
                task
            }
            Event::Invalidated => self.source_failed(query),
            Event::Retired(ok) => {
                // Retirement may be reported after an invalidation that was
                // queued in the same worker stream. Never revive that scope.
                if self
                    .source_view
                    .graft
                    .as_ref()
                    .is_some_and(|a| a.query == query)
                {
                    let task = self.source_failed(query);
                    if let Some(retiring) = self
                        .source_view
                        .retiring
                        .as_mut()
                        .filter(|r| r.query == query)
                    {
                        retiring.worker_finished();
                        if !ok {
                            self.source_view.broker_retirement_failed = true;
                        }
                    }
                    return Task::batch([task, self.drive_source_retirement()]);
                }
                if let Some(retiring) = self
                    .source_view
                    .retiring
                    .as_mut()
                    .filter(|r| r.query == query)
                {
                    retiring.worker_finished();
                    if !ok {
                        self.source_view.broker_retirement_failed = true;
                    }
                }
                self.drive_source_retirement()
            }
        }
    }

    pub(super) fn graft_attached(&mut self, query: SourceQuery, ok: bool) -> Task<Msg> {
        let current = self.source_key();
        let action_focus = self.browser_focused && self.native_input_ready();
        let Some(attempt) = self.source_view.graft.as_mut().filter(|a| a.query == query) else {
            return Task::none();
        };
        attempt.attach = None;
        if !ok || !attempt.current() || Some(attempt.key) != current {
            return self.source_failed(query);
        }
        attempt.attached = true;
        if let Some(worker) = attempt.worker.as_ref() {
            worker.focus(action_focus);
        }
        Task::none()
    }

    fn source_failed(&mut self, query: SourceQuery) -> Task<Msg> {
        if let Some(key) = self
            .source_view
            .graft
            .as_ref()
            .filter(|a| a.query == query)
            .map(|a| a.key)
        {
            self.revoke_source_view();
            self.source_view.attempted = Some(key);
            return self.drive_source_retirement();
        }
        Task::none()
    }

    /// A successful ordered physical input dispatch may change native DOM
    /// focus even on WebKit builds that omit focus StateChanged signals.
    /// Only the current attached document can request the broker's bounded
    /// actual-state refresh. No page data is handed to the broker here.
    pub(super) fn notify_source_focus_input(&self) {
        if !self.browser_focused || !self.native_input_ready() {
            return;
        }
        let Some(attempt) = self
            .source_view
            .graft
            .as_ref()
            .filter(|a| a.attached && a.current())
        else {
            return;
        };
        if self.source_key() == Some(attempt.key)
            && let Some(worker) = attempt.worker.as_ref()
        {
            worker.native_focus_hint();
        }
    }

    pub(super) fn blur_source_actions(&self) {
        if let Some(worker) = self
            .source_view
            .graft
            .as_ref()
            .and_then(|g| g.worker.as_ref())
        {
            worker.focus(false);
        }
    }

    pub(super) fn source_retirement_ready(&self) -> bool {
        self.source_view.retiring.is_none() && self.source_view.graft.is_none()
    }

    pub(super) fn revoke_source_view(&mut self) {
        if self.source_view.pending.is_some()
            && let Some(connection) = &self.connection
        {
            connection.cancel_source_queries();
        }
        // Clear the broker and native link synchronously before the view can
        // be rebuilt or a new helper/navigation can take authority.
        if let Some(attempt) = self.source_view.graft.take() {
            let query = attempt.query;
            let reader = attempt.key.region.generation;
            let detach_ack = attempt.invalidate();
            let worker_waiting = detach_ack.is_some();
            let native = self
                .accessibility
                .as_mut()
                .and_then(Accessibility::revoke_foreign);
            self.source_view.retiring = Some(Retirement {
                query,
                reader,
                native,
                native_waiting: false,
                worker_waiting,
                detach_ack,
                deadline: None,
            });
        }
        self.source_view.revoke();
    }

    fn drive_source_retirement(&mut self) -> Task<Msg> {
        let Some(retiring) = self.source_view.retiring.as_mut() else {
            return Task::none();
        };
        let query = retiring.query;
        let deadline = if retiring.worker_waiting && retiring.deadline.is_none() {
            let (task, handle) = Task::future(async move {
                tokio::time::sleep(std::time::Duration::from_secs(16)).await;
                Msg::GraftRetireDeadline(query)
            })
            .abortable();
            retiring.deadline = Some(handle);
            task
        } else {
            Task::none()
        };
        let native = if let Some(native) = retiring.native.take() {
            retiring.native_waiting = true;
            Task::future(async move {
                let ok = tokio::time::timeout(std::time::Duration::from_secs(6), native.resolve())
                    .await
                    .unwrap_or(false);
                Msg::GraftNativeRetired(query, ok)
            })
        } else {
            if !retiring.native_waiting
                && let Some(ack) = retiring.detach_ack.take()
            {
                let _ = ack.send(true);
            }
            Task::none()
        };
        if retiring.done() {
            self.source_view.retiring = None;
        }
        Task::batch([deadline, native])
    }

    pub(super) fn graft_retire_deadline(&mut self, query: SourceQuery) -> Task<Msg> {
        if let Some(retiring) = self
            .source_view
            .retiring
            .as_mut()
            .filter(|r| r.query == query && r.worker_waiting)
        {
            // The worker remains invalidated; never publish another broker
            // in this process after unacknowledged cleanup. The application
            // and browser can continue, and shutdown cannot hang forever.
            retiring.worker_finished();
            self.source_view.broker_retirement_failed = true;
        }
        self.drive_source_retirement()
    }

    pub(super) fn graft_native_retired(&mut self, query: SourceQuery, ok: bool) -> Task<Msg> {
        if let Some(retiring) = self
            .source_view
            .retiring
            .as_mut()
            .filter(|r| r.query == query)
        {
            retiring.native_waiting = false;
            if let Some(ack) = retiring.detach_ack.take() {
                let _ = ack.send(ok);
            }
            if !ok {
                self.source_view.failed_reader = Some(retiring.reader);
            }
        }
        self.drive_source_retirement()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(rev: u64) -> Key {
        Key {
            host: 1,
            tab: 2,
            frame: 3,
            revision: rev,
            surface: 1,
            geometry: 1,
            viewport: Viewport::default(),
            region: RegionStamp {
                generation: 1,
                scope: 1,
                target: 1,
                bounds: Rectangle {
                    x: 0.,
                    y: 0.,
                    width: 640.,
                    height: 480.,
                },
                root: Rectangle {
                    x: 0.,
                    y: 0.,
                    width: 640.,
                    height: 480.,
                },
                scale: 1.,
            },
            framebuffer: [640, 480],
        }
    }
    fn reply(p: Pending) -> SourceReply {
        SourceReply {
            query: p.query,
            revision: p.key.revision,
            document: Some(SourceDocument {
                document: 1,
                token: format!("radiance-web-source-{}", "a".repeat(32)),
                bounds: [1., 2., 100., 100.],
            }),
        }
    }

    #[test]
    fn source_cover_revision_and_late_reply_do_not_authorize_new_publication() {
        let mut state = SourceState::default();
        state.attach(1);
        state.policy = true;
        state.observe_revision(1, 1);
        let rect = Rectangle {
            x: 1.,
            y: 1.,
            width: 100.,
            height: 100.,
        };
        let a = key(1);
        state.attempted = Some(a);
        let first = state.prepare(a, rect).unwrap();
        assert!(
            state.take_reply(None, &reply(first)).is_none(),
            "covered viewport"
        );
        state.revoke();
        state.attempted = Some(a);
        let old = state.prepare(a, rect).unwrap();
        state.observe_revision(1, 2);
        let b = key(2);
        state.attempted = Some(b);
        let new = state.prepare(b, rect).unwrap();
        assert!(state.take_reply(Some(b), &reply(old)).is_none());
        assert_eq!(
            state.pending.unwrap().query,
            new.query,
            "late reply cannot consume fresh request"
        );
        assert!(state.take_reply(Some(b), &reply(new)).is_some());
        state.attach(2);
        assert!(state.pending.is_none());
    }
}
