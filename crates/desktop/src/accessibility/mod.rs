//! Iced presentation owner for the platform accessibility adapter.
//! The adapter receives only explicitly annotated, visible controls.
mod collect;
mod root;

use collect::{Collect, Entry, Scan, bounds};
use iced::{
    Element, Subscription, Task,
    advanced::widget::{Id, operate},
    futures::stream,
    window,
};
use radiance_platform::accessibility as native;
use std::{any::Any, collections::HashMap};

#[cfg(test)]
pub(crate) fn root<M: 'static>(view: Element<'_, M>) -> Element<'_, M> {
    root::mark(view, None)
}

pub(crate) fn root_at<M: 'static>(view: Element<'_, M>, epoch: Option<u64>) -> Element<'_, M> {
    root::mark(view, epoch)
}

pub(crate) struct Bridge {
    adapter: native::Adapter,
    epoch: u64,
    revision: u64,
    pending: Option<MeasureTicket>,
    layout_retries: u8,
    dirty: bool,
    focused: bool,
    next_id: u64,
    published: HashMap<Id, (u64, Entry)>,
    #[cfg(feature = "browser")]
    published_geometry: Option<(u64, iced::Rectangle, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MeasureTicket {
    generation: u64,
    epoch: u64,
    revision: u64,
}

/// Exact identity and clipped logical geometry from the published Iced tree.
#[cfg(feature = "browser")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RegionStamp {
    pub generation: u64,
    pub scope: u64,
    pub target: u64,
    pub bounds: iced::Rectangle,
    pub root: iced::Rectangle,
    pub scale: f64,
}

pub(crate) enum Update<M> {
    Native(native::Event),
    Measure,
    Scanned(MeasureTicket, f64, Scan<M>),
    Requested(u64, u64, native::Request, Scan<M>),
}

pub(crate) enum Command<M> {
    None,
    Focus(Id),
    Activate(M),
}

impl Bridge {
    pub(crate) fn new() -> Self {
        Self {
            adapter: native::Adapter::new(),
            epoch: 1,
            revision: 0,
            pending: None,
            layout_retries: 0,
            dirty: false,
            focused: false,
            next_id: 1,
            published: HashMap::new(),
            #[cfg(feature = "browser")]
            published_geometry: None,
        }
    }

    pub(crate) fn subscription<M: Clone + Send + 'static>(&self) -> Subscription<Update<M>> {
        let events = Subscription::run_with(self.adapter.events(), |events| {
            stream::unfold(events.clone(), |events| async move {
                let next = events.next().await;
                Some((Update::Native(next), events))
            })
        });
        if !self.adapter.activation().active {
            return events;
        }
        // Focus and scroll can change inside a widget without an app message.
        // Do not subscribe to frame/redraw events or pointer motion.
        let geometry = iced::event::listen_with(|event, _, _| {
            use iced::{Event, keyboard, mouse, touch};
            matches!(
                event,
                Event::Keyboard(
                    keyboard::Event::KeyPressed { .. } | keyboard::Event::KeyReleased { .. }
                ) | Event::Mouse(
                    mouse::Event::ButtonPressed(_)
                        | mouse::Event::ButtonReleased(_)
                        | mouse::Event::WheelScrolled { .. }
                ) | Event::Touch(
                    touch::Event::FingerPressed { .. } | touch::Event::FingerLifted { .. }
                ) | Event::Window(
                    window::Event::Resized(_) | window::Event::Focused | window::Event::Unfocused
                )
            )
            .then_some(Update::Measure)
        });
        Subscription::batch([events, geometry])
    }

    pub(crate) fn set_window_focus(&mut self, focused: bool) {
        self.focused = focused;
        self.adapter.set_window_focus(focused);
        self.mark_dirty();
    }

    pub(crate) fn revoke(&mut self) {
        let Some(epoch) = self.epoch.checked_add(1) else {
            return;
        };
        self.epoch = epoch;
        self.pending = None;
        self.published.clear();
        #[cfg(feature = "browser")]
        {
            self.published_geometry = None;
        }
        self.adapter.revoke(epoch);
        self.mark_dirty();
    }

    pub(crate) fn scope_epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn active(&self) -> bool {
        self.adapter.activation().active
    }

    #[cfg(feature = "browser")]
    pub(crate) fn reader_generation(&self) -> Option<u64> {
        let activation = self.adapter.activation();
        activation.active.then_some(activation.generation)
    }

    #[cfg(feature = "browser")]
    pub(crate) fn region_stamp(&self, id: &Id, fresh: bool) -> Option<RegionStamp> {
        let (generation, root, scale) = self.published_geometry?;
        if !self.focused
            || self.reader_generation() != Some(generation)
            || (fresh && (self.dirty || self.pending.is_some()))
        {
            return None;
        }
        let (target, entry) = self.published.get(id)?;
        if entry.semantic.role != crate::ui::interaction::Role::Region
            || entry.semantic.disabled
            || self
                .published
                .values()
                .any(|(_, other)| other.semantic.parent.as_ref() == Some(id))
            || entry.bounds.intersection(&root) != Some(entry.bounds)
            || entry.bounds.width <= 0.
            || entry.bounds.height <= 0.
            || !scale.is_finite()
            || scale <= 0.
        {
            return None;
        }
        Some(RegionStamp {
            generation,
            scope: self.epoch,
            target: *target,
            bounds: entry.bounds,
            root,
            scale,
        })
    }

    #[cfg(feature = "browser")]
    pub(crate) fn prepare_foreign(
        &mut self,
        id: &Id,
        stamp: RegionStamp,
    ) -> Option<native::ForeignPrepare> {
        if self.region_stamp(id, true) != Some(stamp) {
            return None;
        }
        self.adapter
            .prepare_foreign_anchor(stamp.generation, stamp.scope, stamp.target)
    }

    #[cfg(feature = "browser")]
    pub(crate) fn attach_foreign(
        &mut self,
        id: &Id,
        stamp: RegionStamp,
        anchor: &native::ForeignAnchor,
        owner: &str,
        path: &str,
    ) -> Option<native::ForeignAttach> {
        if self.region_stamp(id, false) != Some(stamp)
            || !anchor.is_live()
            || (anchor.generation(), anchor.scope_epoch(), anchor.target())
                != (stamp.generation, stamp.scope, stamp.target)
        {
            return None;
        }
        self.adapter.attach_foreign_child(anchor, owner, path)
    }

    #[cfg(feature = "browser")]
    pub(crate) fn revoke_foreign(&mut self) -> Option<native::ForeignRetirement> {
        self.adapter
            .revoke_foreign_child()
            .or_else(|| self.adapter.foreign_retirement())
    }

    #[cfg(feature = "browser")]
    pub(crate) fn foreign_retirement(&self) -> Option<native::ForeignRetirement> {
        self.adapter.foreign_retirement()
    }

    pub(crate) fn mark_dirty(&mut self) {
        if self.adapter.activation().active {
            self.revision = self.revision.wrapping_add(1);
            self.layout_retries = 0;
            self.dirty = true;
        }
    }

    pub(crate) fn measure<M: Clone + Send + 'static>(
        &mut self,
        window: Option<window::Id>,
        text_scale: f32,
        action: fn(&mut dyn Any) -> Option<M>,
    ) -> Task<Update<M>> {
        let activation = self.adapter.activation();
        let (Some(window), true, true, None) =
            (window, activation.active, self.dirty, self.pending)
        else {
            return Task::none();
        };
        let ticket = MeasureTicket {
            generation: activation.generation,
            epoch: self.epoch,
            revision: self.revision,
        };
        self.dirty = false;
        self.pending = Some(ticket);
        window::scale_factor(window).then(move |native_scale| {
            operate(Collect::new(None, action)).map(move |scan| {
                Update::Scanned(
                    ticket,
                    f64::from(native_scale) * f64::from(text_scale),
                    scan,
                )
            })
        })
    }

    pub(crate) fn update<M: Clone + Send + 'static>(
        &mut self,
        message: Update<M>,
        action: fn(&mut dyn Any) -> Option<M>,
    ) -> (Task<Update<M>>, Command<M>) {
        let mut task = Task::none();
        let mut command = Command::None;
        match message {
            Update::Native(native::Event::Activation(activation)) => {
                if activation == self.adapter.activation() {
                    if activation.active {
                        self.revoke();
                    } else {
                        self.pending = None;
                        self.published.clear();
                        #[cfg(feature = "browser")]
                        {
                            self.published_geometry = None;
                        }
                        self.dirty = false;
                        self.adapter.deactivate();
                    }
                }
            }
            Update::Measure => self.mark_dirty(),
            Update::Scanned(ticket, scale, scan) => {
                if self.pending == Some(ticket) && self.epoch == ticket.epoch {
                    self.pending = None;
                    let activation = self.adapter.activation();
                    if activation.active
                        && activation.generation == ticket.generation
                        && self.revision == ticket.revision
                    {
                        if scan.root_epoch == Some(ticket.epoch) {
                            self.layout_retries = 0;
                            self.publish(ticket.generation, scale, scan);
                        } else if self.layout_retries < 2 {
                            // The widget task may have observed an interface
                            // from before a scope change. Never publish it.
                            self.layout_retries += 1;
                            self.dirty = true;
                        }
                    } else {
                        self.dirty = activation.active;
                    }
                }
            }
            Update::Native(native::Event::Action(request)) => {
                if self.request_current(request)
                    && let Some((id, _)) = self
                        .published
                        .iter()
                        .find(|(_, (n, _))| *n == request.target)
                {
                    let epoch = self.epoch;
                    let revision = self.revision;
                    // Do not execute a cached command from an earlier UI.
                    task = operate(Collect::new(Some(id.clone()), action))
                        .map(move |scan| Update::Requested(epoch, revision, request, scan));
                }
            }
            Update::Requested(epoch, revision, request, scan) => {
                if epoch == self.epoch
                    && revision == self.revision
                    && self.request_current(request)
                    && scan.valid
                    && scan.root.is_some()
                    && scan.root_epoch == Some(epoch)
                    && let Some((id, (_, prior))) = self
                        .published
                        .iter()
                        .find(|(_, (n, _))| *n == request.target)
                    && let Some(current) = scan.entries.iter().find(|e| &e.semantic.id == id)
                    && current.equivalent(prior)
                    && !current.semantic.disabled
                {
                    command = match request.action {
                        native::Action::Focus if current.focusable => Command::Focus(id.clone()),
                        native::Action::Activate if current.activation => {
                            scan.action.map_or(Command::None, Command::Activate)
                        }
                        _ => Command::None,
                    };
                }
            }
        }
        (task, command)
    }

    fn request_current(&self, request: native::Request) -> bool {
        let activation = self.adapter.activation();
        activation.active
            && activation.generation == request.generation
            && request.epoch == self.epoch
            && self.focused
    }

    fn publish<M>(&mut self, generation: u64, scale: f64, scan: Scan<M>) {
        let Some(root) = scan
            .root
            .filter(|_| scan.valid && scale.is_finite() && scale > 0.)
        else {
            self.revoke();
            // Do not keep retrying an invalid tree in a tight loop.
            self.dirty = false;
            return;
        };
        let mut next = HashMap::new();
        // Preserve native identity only while the same visible logical control
        // remains published. Reintroduced controls get fresh identities.
        for entry in &scan.entries {
            let id = &entry.semantic.id;
            let number = self
                .published
                .get(id)
                .filter(|(_, prior)| prior.equivalent(entry))
                .map(|(number, _)| *number)
                .unwrap_or_else(|| {
                    let number = self.next_id;
                    self.next_id = self.next_id.saturating_add(1);
                    number
                });
            next.insert(id.clone(), (number, entry.clone()));
        }
        let mut nodes = Vec::with_capacity(scan.entries.len());
        let mut focus = None;
        for item in &scan.entries {
            let (id, _) = next[&item.semantic.id];
            let parent = item
                .semantic
                .parent
                .as_ref()
                .and_then(|id| next.get(id))
                .map_or(0, |(id, _)| *id);
            if item.semantic.focused && item.focusable && !item.semantic.disabled {
                focus = Some(id);
            }
            let mut node = item.node(id, parent, scale);
            node.active_descendant = item
                .semantic
                .active_descendant
                .as_ref()
                .and_then(|id| next.get(id))
                .filter(|(_, entry)| {
                    !entry.semantic.disabled
                        && entry.semantic.parent.as_ref() == Some(&item.semantic.id)
                })
                .map(|(id, _)| *id);
            nodes.push(node);
        }
        let snapshot = native::Snapshot {
            generation,
            epoch: self.epoch,
            bounds: bounds(root, scale),
            nodes,
            focus,
        };
        if self.adapter.publish(snapshot) {
            self.published = next;
            #[cfg(feature = "browser")]
            {
                self.published_geometry = Some((generation, root, scale));
            }
        } else {
            self.published.clear();
            #[cfg(feature = "browser")]
            {
                self.published_geometry = None;
            }
        }
    }
}
