//! Private source notification arm. No source payload is copied to the public
//! bus. Focus-only updates are coalesced; incompatible changes revoke the tree.
use super::*;
use std::{future::poll_fn, num::NonZeroUsize};
use zbus::{MatchRule, MessageStream, export::futures_core::Stream, message::Type};

const REGISTRY: &str = "org.a11y.atspi.Registry";
const REGISTRY_PATH: &str = "/org/a11y/atspi/registry";

/// Keep exactly one monitor until its wait/close completes. Dropping instead
/// of explicitly closing fails closed and requires retiring the broker.
pub struct SourceWatch {
    serial: u64,
    core: Arc<Core>,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl SourceWatch {
    pub fn serial(&self) -> u64 {
        self.serial
    }
    pub async fn wait(mut self) {
        self.wait_ref().await;
    }
    /// Cancellation-safe: the handle stays in self until it completed.
    pub async fn wait_ref(&mut self) {
        if let Some(task) = self.task.as_mut() {
            let _ = task.await;
        }
        self.task.take();
        self.core.invalidate_monitor(self.serial);
    }
    pub async fn close(mut self) {
        self.core.invalidate_monitor(self.serial);
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.core.finish_monitor(self.serial).await;
    }
}
impl Drop for SourceWatch {
    fn drop(&mut self) {
        self.core.invalidate_monitor(self.serial);
        if let Some(task) = self.task.take() {
            task.abort();
        }
        // No new registration after abandoned monitor; close/retire broker.
    }
}
impl Core {
    fn invalidate_monitor(&self, serial: u64) {
        let mut s = self.state.lock().expect("broker state");
        if s.monitor_serial == serial {
            s.monitor_armed = false;
            s.invalidate_publication();
        }
    }
    async fn finish_monitor(&self, serial: u64) {
        {
            let s = self.state.lock().expect("broker state");
            if !s.monitor_busy || s.monitor_serial != serial {
                return;
            }
        }
        let _ = bounded(self.source.call_method(
            Some(REGISTRY),
            REGISTRY_PATH,
            Some(REGISTRY),
            "DeregisterEvent",
            &("object:state-changed:focused", ""),
        ))
        .await;
        if bounded(self.source.call_method(
            Some(REGISTRY),
            REGISTRY_PATH,
            Some(REGISTRY),
            "DeregisterEvent",
            &("object", ""),
        ))
        .await
        .is_ok()
        {
            let mut s = self.state.lock().expect("broker state");
            if s.monitor_serial == serial {
                s.monitor_busy = false;
            }
        }
        // An uncertain deregistration denies another registration on this broker.
    }
}
impl Broker {
    /// Install bounded match streams before registration. No ambient bus
    /// lookup. Installed registry/event delivery needs live fixture verification.
    pub async fn arm_source_monitor(&self) -> Result<SourceWatch> {
        let serial = {
            let mut s = self.core.state.lock().expect("broker state");
            if s.monitor_busy {
                return Err(invalid());
            }
            s.monitor_serial = s.monitor_serial.checked_add(1).ok_or_else(unavailable)?;
            s.monitor_busy = true;
            s.monitor_armed = false;
            s.monitor_serial
        };
        let setup = async {
            let owner = self.core.anchor.owner.as_str();
            let cap = NonZeroUsize::new(16);
            let change = MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(owner)
                .interface("org.a11y.atspi.Event.Object")
                .build()
                .map_err(|_| unavailable())?;
            let loss = MatchRule::builder()
                .msg_type(Type::Signal)
                .sender("org.freedesktop.DBus")
                .interface("org.freedesktop.DBus")
                .member("NameOwnerChanged")
                .arg(0, owner)
                .build()
                .map_err(|_| unavailable())?;
            let changes = bounded(MessageStream::for_match_rule(
                change,
                &self.core.source,
                cap,
            ))
            .await?;
            let losses =
                bounded(MessageStream::for_match_rule(loss, &self.core.source, cap)).await?;
            bounded(self.core.source.call_method(
                Some(REGISTRY),
                REGISTRY_PATH,
                Some(REGISTRY),
                "RegisterEvent",
                &("object", Vec::<String>::new(), ""),
            ))
            .await?;
            bounded(self.core.source.call_method(
                Some(REGISTRY),
                REGISTRY_PATH,
                Some(REGISTRY),
                "RegisterEvent",
                &("object:state-changed:focused", Vec::<String>::new(), ""),
            ))
            .await?;

            Ok((changes, losses))
        }
        .await;
        let (mut changes, mut losses) = match setup {
            Ok(streams) => streams,
            Err(e) => {
                self.core.invalidate_monitor(serial);
                self.core.finish_monitor(serial).await;
                return Err(e);
            }
        };
        {
            let mut s = self.core.state.lock().expect("broker state");
            s.monitor_armed = true;
        }
        let core = self.core.clone();
        let task = tokio::spawn(async move {
            'monitor: loop {
                // A public refresh or focus query can fail closed while no
                // native signal follows. The invalidation wake must end this
                // exact watch even if the native source remains alive.
                if !core.state.lock().expect("broker state").watch_armed(serial) {
                    break 'monitor;
                }
                let mut paths = HashSet::new();
                let mut topology = HashSet::new();
                let first = tokio::select! {
                    event=poll_fn(|cx|std::pin::Pin::new(&mut changes).poll_next(cx))=>Some(event),
                    _=poll_fn(|cx|std::pin::Pin::new(&mut losses).poll_next(cx))=>break,
                    _=core.focus_wakeup.notified()=>None,
                };
                if let Some(event) = first {
                    let Some((path, structure)) = event_path(event) else {
                        break;
                    };
                    paths.insert(path.clone());
                    if structure {
                        topology.insert(path);
                    }
                    let mut coalesce = Box::pin(tokio::time::sleep(Duration::from_millis(16)));
                    loop {
                        let event = tokio::select! {
                            event=poll_fn(|cx|std::pin::Pin::new(&mut changes).poll_next(cx))=>event,
                            _=poll_fn(|cx|std::pin::Pin::new(&mut losses).poll_next(cx))=>break 'monitor,
                            _=core.focus_wakeup.notified()=>break,
                            _=&mut coalesce=>break,
                        };
                        let Some((path, structure)) = event_path(event) else {
                            break 'monitor;
                        };
                        paths.insert(path.clone());
                        if structure {
                            topology.insert(path);
                        }
                        // Do not revoke a whole active tree when a burst of
                        // native focus/state hints contains several objects.
                        // Bound a batch; next queued message starts next batch.
                        if paths.len() >= 16 {
                            break;
                        }
                    }
                }
                // The source can emit only StateChanged for a real child
                // replacement. No mutation payload is trusted. Query known
                // structural branches only; stale direct refs still independently
                // validate actual topology for every public read/action.
                let branches = {
                    let s = core.state.lock().expect("broker state");
                    if !s.watch_armed(serial) {
                        break 'monitor;
                    }
                    if !s.ready {
                        continue;
                    }
                    let Some(stamp) = s.stamp(false) else {
                        break 'monitor;
                    };
                    topology
                        .iter()
                        .filter_map(|p| {
                            s.nodes
                                .iter()
                                .find(|(_, n)| &n.source == p)
                                .map(|(id, _)| (stamp.epoch, *id))
                        })
                        .collect::<Vec<_>>()
                };
                for (epoch, id) in branches {
                    let _ = core.refresh_children(epoch, id).await;
                }
                if core
                    .focus_probe_pending
                    .swap(false, std::sync::atomic::Ordering::AcqRel)
                {
                    // One bounded observation window per real input burst,
                    // not 3 independent per-query budgets. Delay is allowed
                    // for asynchronous GTK/WebKit focus updates. Do not
                    // announce a transient structural wrapper on early reads.
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                    let mut seen_descendant = false;
                    for (index, delay) in [16u64, 80, 200].into_iter().enumerate() {
                        tokio::select! {
                            _=tokio::time::sleep(Duration::from_millis(delay))=>{}
                            _=tokio::time::sleep_until(deadline)=>break,
                            _=poll_fn(|cx|std::pin::Pin::new(&mut losses).poll_next(cx))=>break 'monitor,
                        }
                        if tokio::time::Instant::now() >= deadline {
                            break;
                        }
                        let attempt_deadline = if index < 2 {
                            deadline.min(tokio::time::Instant::now() + Duration::from_millis(550))
                        } else {
                            deadline
                        };
                        if let Ok(observation) = core
                            .observe_native_focus(
                                attempt_deadline,
                                deadline,
                                index == 2 && !seen_descendant,
                            )
                            .await
                        {
                            seen_descendant |= observation.descendant;
                            let _ = tokio::time::timeout_at(
                                deadline,
                                core.refresh_focus_paths(
                                    serial,
                                    &observation.paths,
                                    observation.preferred.as_ref(),
                                ),
                            )
                            .await;
                        }
                    }
                } else {
                    // Native event header or current actual state observation,
                    // not a structural wrapper assertion from GetState.
                    let _ = tokio::time::timeout(
                        PUBLIC_READ,
                        core.refresh_focus_paths(serial, &paths, None),
                    )
                    .await;
                }
            }
            core.invalidate_monitor(serial);
            // Retire the streams before making registry calls: an unpolled
            // full source stream can backpressure the connection's replies.
            drop(changes);
            drop(losses);
            core.finish_monitor(serial).await;
        });
        Ok(SourceWatch {
            serial,
            core: self.core.clone(),
            task: Some(task),
        })
    }
}

fn event_path(event: Option<zbus::Result<Message>>) -> Option<(OwnedObjectPath, bool)> {
    let message = event?.ok()?;
    let header = message.header();
    let structure = header.member()?.as_str() == "ChildrenChanged";
    let path = header.path()?.as_str();
    if path.len() > 512 {
        return None;
    }
    Some((OwnedObjectPath::try_from(path).ok()?, structure))
}

impl Core {
    /// Focus is event-authoritative only after a fresh, bounded native
    /// StateSet and rooted-edge proof. Last *announced* focus is independent
    /// of the native state snapshot built by lazy discovery. Other changed
    /// state bits/retired hints cannot suppress an unrelated live focus gain.
    async fn refresh_focus_paths(
        &self,
        serial: u64,
        paths: &HashSet<OwnedObjectPath>,
        preferred: Option<&OwnedObjectPath>,
    ) -> Result<()> {
        let (stamp, targets, wants_focus, geometry, preferred_id) = {
            let s = self.state.lock().expect("broker state");
            if !s.ready || !s.monitor_armed || s.monitor_serial != serial {
                return Err(unavailable());
            }
            let stamp = s.stamp(false).ok_or_else(unavailable)?;
            let mut targets = s
                .nodes
                .iter()
                .filter_map(|(id, n)| {
                    let old = s.announced_focus == Some(*id);
                    let exact = preferred == Some(&n.source);
                    let ordinary = preferred.is_none()
                        && !structural_focus_wrapper(n.role)
                        && (paths.contains(&n.source) || bit(&n.state, STATE_FOCUSED));
                    (old || exact || ordinary).then_some((*id, n.source.clone()))
                })
                .collect::<Vec<_>>();
            // Announced old focus first, then source-event hints; still small.
            targets
                .sort_by_key(|(id, path)| (s.announced_focus != Some(*id), !paths.contains(path)));
            targets.truncate(18);
            (
                stamp,
                targets,
                s.stamp(true).is_some(),
                s.geometry.ok_or_else(unavailable)?,
                preferred.and_then(|path| {
                    s.nodes
                        .iter()
                        .find(|(_, n)| &n.source == path)
                        .map(|(id, _)| *id)
                }),
            )
        };
        let mut gained = Vec::new();
        let mut losses = HashSet::new();
        if wants_focus {
            for (id, path) in targets {
                let observed = tokio::time::timeout(RPC, async {
                    let state = self.read_state(stamp, false, &path).await?;
                    if !bit(&state, STATE_FOCUSED) {
                        return Ok::<bool, fdo::Error>(false);
                    }
                    self.check_ancestry(stamp, id, false).await?;
                    self.visible_ancestors(stamp, id, false).await?;
                    let state = self.read_state(stamp, false, &path).await?;
                    let rect = self.rect(stamp, false, &path).await?;
                    Ok(bit(&state, STATE_FOCUSED)
                        && bit(&state, STATE_SHOWING)
                        && bit(&state, STATE_VISIBLE)
                        && geometry.painted(rect).is_some_and(Rect::visible))
                })
                .await;
                match observed {
                    Ok(Ok(true)) => {
                        // The previously announced document may still have
                        // native Focused=true concurrently with a descendant;
                        // it is checked for loss but cannot beat Collection's
                        // exact current descendant.
                        if preferred_id == Some(id)
                            || (preferred.is_none()
                                && self
                                    .state
                                    .lock()
                                    .expect("broker state")
                                    .nodes
                                    .get(&id)
                                    .is_some_and(|n| !structural_focus_wrapper(n.role)))
                        {
                            gained.push(id);
                        }
                    }
                    Ok(Ok(false)) => {
                        losses.insert(id);
                    }
                    _ => {} // stale/retired/uncertain path cannot cancel another valid hint
                }
            }
        }
        let _guard = tokio::time::timeout(RPC, self.read_dispatch.lock())
            .await
            .map_err(|_| unavailable())?;
        let (old, new) = {
            let mut s = self.state.lock().expect("broker state");
            if !s.ready || !s.current(stamp, false) || s.monitor_serial != serial {
                return Err(unavailable());
            }
            // If UI lost authority while source query was in flight, no gain.
            let focused = s.current(stamp, true) && wants_focus;
            let candidate = if !focused {
                None
            } else if let Some(id) = preferred_id {
                gained.contains(&id).then_some(id)
            } else if gained.len() == 1 {
                gained.first().copied()
            } else {
                // Unrelated simultaneous native hints cannot pick focus
                // by order. A same-lineage descendant can be selected.
                let lineage = |mut id: u32| -> Option<Vec<u32>> {
                    let mut chain = Vec::new();
                    loop {
                        if chain.len() >= 32 || chain.contains(&id) {
                            return None;
                        }
                        chain.push(id);
                        match s.nodes.get(&id)?.parent {
                            Some(p) => id = p,
                            None => return Some(chain),
                        }
                    }
                };
                gained
                    .iter()
                    .filter_map(|id| lineage(*id).map(|chain| (*id, chain)))
                    .filter(|(_, chain)| gained.iter().all(|id| chain.contains(id)))
                    .map(|(id, _)| id)
                    .next()
            };
            let old = s.announced_focus;
            let actual_loss =
                old.is_some_and(|id| losses.contains(&id) || !s.nodes.contains_key(&id));
            let next = if !focused {
                None
            } else if let Some(c) = candidate {
                Some(c)
            } else if actual_loss {
                None
            } else {
                old
            };
            // Native content may set focusable/selected bits simultaneously;
            // record only verified focus bit and never overwrite policy state.
            for id in losses {
                if let Some(n) = s.nodes.get_mut(&id) {
                    clear(&mut n.state, STATE_FOCUSED);
                }
            }
            if let Some(c) = candidate {
                for (id, n) in &mut s.nodes {
                    clear(&mut n.state, STATE_FOCUSED);
                    if *id == c {
                        n.state[STATE_FOCUSED / 32] |= 1 << (STATE_FOCUSED % 32);
                    }
                }
            }
            (old, next)
        };
        if old == new {
            return Ok(());
        }
        if let Some(id) = old {
            let live = {
                let s = self.state.lock().expect("broker state");
                s.current(stamp, false)
                    && s.ready
                    && s.announced_focus == Some(id)
                    && s.nodes.contains_key(&id)
            };
            if live {
                self.emit_focus(stamp.epoch, id, false).await?;
            }
            let mut s = self.state.lock().expect("broker state");
            if !s.current(stamp, false) || s.announced_focus != Some(id) {
                return Err(unavailable());
            }
            s.announced_focus = None;
        }
        if let Some(id) = new {
            // One fresh focus serial and exact visible active token, no
            // replay of the input event or source payload.
            if !self.current(stamp, true) {
                return Err(unavailable());
            }
            self.emit_focus(stamp.epoch, id, true).await?;
            let mut s = self.state.lock().expect("broker state");
            if !s.current(stamp, true) || !s.ready {
                return Err(unavailable());
            }
            s.announced_focus = Some(id);
        }
        Ok(())
    }
    pub(super) async fn emit_focus(&self, epoch: u64, id: u32, focused: bool) -> Result<()> {
        let path = public_path(epoch, id);
        let body = (
            "focused",
            i32::from(focused),
            0_i32,
            Variant::from(0_i32),
            BTreeMap::<String, Variant<'_>>::new(),
        );
        bounded(self.public.emit_signal(
            None::<&str>,
            path.as_str(),
            "org.a11y.atspi.Event.Object",
            "StateChanged",
            &body,
        ))
        .await
    }
}
