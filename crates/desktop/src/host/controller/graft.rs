//! Lifecycle of a single trusted, public document graft.
use super::source::{Key, ResolvedView};
use crate::accessibility::RegionStamp;
use iced::{
    Task,
    futures::{SinkExt, channel::oneshot},
    task::Handle,
};
use radiance_desktop::browser_bridge::SourceQuery;
use radiance_platform::accessibility::{
    ForeignAnchor, ForeignRetirement,
    broker::{
        self, Broker, ContentMode, LabelPolicy, PublicRef, Publication, VerifiedAnchor,
        model::{Authority, Geometry, Rect},
    },
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

pub(super) struct Attempt {
    pub query: SourceQuery,
    pub key: Key,
    pub prepare: Option<Handle>,
    pub anchor: Option<ForeignAnchor>,
    pub bootstrap: Option<Handle>,
    pub worker: Option<Worker>,
    pub attach: Option<Handle>,
    pub attached: bool,
}
impl Attempt {
    pub fn new(query: SourceQuery, key: Key, prepare: Handle) -> Self {
        Self {
            query,
            key,
            prepare: Some(prepare),
            anchor: None,
            bootstrap: None,
            worker: None,
            attach: None,
            attached: false,
        }
    }
    pub fn current(&self) -> bool {
        self.anchor.as_ref().is_none_or(ForeignAnchor::is_live)
    }
    pub fn invalidate(self) -> Option<oneshot::Sender<bool>> {
        // Close the broker first, before cancellation or a new UI view.
        let worker = self.worker.map(|worker| {
            worker.broker.invalidate_now();
            let _ = worker.cancel.send(());
            worker.native_retired
        });
        for task in [self.prepare, self.bootstrap, self.attach]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        worker
    }
}

pub(super) struct Retirement {
    pub query: SourceQuery,
    pub reader: u64,
    pub native: Option<ForeignRetirement>,
    pub native_waiting: bool,
    pub worker_waiting: bool,
    pub detach_ack: Option<oneshot::Sender<bool>>,
    pub deadline: Option<Handle>,
}
impl Retirement {
    pub fn done(&self) -> bool {
        self.native.is_none() && !self.native_waiting && !self.worker_waiting
    }
    pub fn worker_finished(&mut self) {
        self.worker_waiting = false;
        self.detach_ack = None;
        if let Some(handle) = self.deadline.take() {
            handle.abort();
        }
    }
}

pub(super) struct Bootstrap {
    broker: Arc<Broker>,
    authority: Authority,
    geometry: Geometry,
    parent: PublicRef,
    application: PublicRef,
}
pub(super) enum Event {
    Published(PublicRef),
    Invalidated,
    Retired(bool),
}

pub(super) struct Worker {
    broker: Arc<Broker>,
    cancel: oneshot::Sender<()>,
    native_retired: oneshot::Sender<bool>,
}

fn rect(r: iced::Rectangle, scale: f64) -> Rect {
    Rect {
        x: f64::from(r.x) * scale,
        y: f64::from(r.y) * scale,
        w: f64::from(r.width) * scale,
        h: f64::from(r.height) * scale,
    }
}

/// Same contain fit as Surface::draw. Bounds from the private WebView are
/// relative to the entire private viewport, not the outer Iced page slot.
pub(super) fn geometry(
    slot: iced::Rectangle,
    region: RegionStamp,
    viewport: [u32; 2],
    framebuffer: [u32; 2],
    source_bounds: [f32; 4],
    source_root: Rect,
) -> Option<Geometry> {
    // The independently measured paint slot must contain the region from
    // the native scan; a stale disjoint or shifted layout is unauthorized.
    let overlap = slot.intersection(&region.bounds)?;
    if (overlap.x - region.bounds.x).abs() > 0.01
        || (overlap.y - region.bounds.y).abs() > 0.01
        || (overlap.width - region.bounds.width).abs() > 0.01
        || (overlap.height - region.bounds.height).abs() > 0.01
    {
        return None;
    }
    let slot = rect(slot, region.scale);
    let clip = rect(region.bounds, region.scale).clip(rect(region.root, region.scale));
    if !slot.visible()
        || !clip.visible()
        || viewport.contains(&0)
        || framebuffer.contains(&0)
        || !source_root.visible()
    {
        return None;
    }
    let [vw, vh] = viewport.map(f64::from);
    let [fw, fh] = framebuffer.map(f64::from);
    let factor = (slot.w / fw).min(slot.h / fh);
    let image = Rect {
        x: slot.x + (slot.w - fw * factor) / 2.,
        y: slot.y + (slot.h - fh * factor) / 2.,
        w: fw * factor,
        h: fh * factor,
    };
    let [x, y, w, h] = source_bounds.map(f64::from);
    let native = Rect { x, y, w, h };
    // A private widget can be inset, but never publish an offscreen or
    // partially outside private root whose relationship is not proven.
    if !native.visible() || x < 0. || y < 0. || x + w > vw + 1. || y + h > vh + 1. {
        return None;
    }
    let destination = Rect {
        x: image.x + x * image.w / vw,
        y: image.y + y * image.h / vh,
        w: w * image.w / vw,
        h: h * image.h / vh,
    };
    let geometry = Geometry {
        source_anchor: source_root,
        dest_panel: destination,
        clip: clip.clip(image),
    };
    (geometry.valid() && geometry.dest_panel.clip(geometry.clip).visible()).then_some(geometry)
}

pub(super) async fn bootstrap(view: ResolvedView, anchor: ForeignAnchor) -> Option<Bootstrap> {
    if !anchor.is_live() {
        return None;
    }
    let source = view.source;
    let verified = VerifiedAnchor::authenticate(
        &source.connection,
        view.query.host,
        &source.auth_guid,
        &source.bus_id,
        source.unique_owner,
        source.root,
        source.peer_pid,
    )
    .await
    .ok()?;
    if !anchor.is_live() {
        return None;
    }
    let root = verified.root_window_bounds(&source.connection).await.ok()?;
    let geometry = geometry(
        view.outer,
        view.key.region,
        view.viewport_size,
        view.framebuffer,
        view.document.bounds,
        root,
    )?;
    if !anchor.is_live() {
        return None;
    }
    let attestation = anchor.public_bus();
    if attestation.pid() != std::process::id()
        || anchor.parent().owner() != attestation.owner()
        || anchor.application().owner() != attestation.owner()
    {
        return None;
    }
    let public = broker::connect_attested_public(
        attestation.address(),
        attestation.server_guid(),
        attestation.bus_id(),
        attestation.owner(),
        attestation.pid(),
        attestation.uid(),
    )
    .await
    .ok()?;
    if !anchor.is_live() {
        return None;
    }
    let parent = broker::public_reference(anchor.parent().owner(), anchor.parent().path()).ok()?;
    let application =
        broker::public_reference(anchor.application().owner(), anchor.application().path()).ok()?;
    let authority = Authority {
        host: view.query.host,
        tab: view.query.tab,
        document: view.document.document,
        geometry: view.key.geometry,
    };
    let broker = Arc::new(Broker::new(source.connection, public, verified).ok()?);
    Some(Bootstrap {
        broker,
        authority,
        geometry,
        parent,
        application,
    })
}

/// Keep real broker and Watch ownership until cleanup ACK. The controller
/// retains the same Arc before this Task can publish, and synchronously
/// invalidates it if scope changes. Never abort this worker mid-publication.
pub(super) fn start(
    query: SourceQuery,
    ready: Bootstrap,
    anchor: ForeignAnchor,
) -> (Worker, Task<super::Msg>) {
    let (cancel, mut canceled) = oneshot::channel();
    let (native_retired, detached) = oneshot::channel();
    let controller = Worker {
        broker: ready.broker.clone(),
        cancel,
        native_retired,
    };
    let stream = iced::stream::channel(4, async move |mut output| {
        let broker = ready.broker;
        let mut watch = if anchor.is_live() {
            broker.arm_source_monitor().await.ok()
        } else {
            None
        };
        let root = if let Some(watch) = watch.as_ref().filter(|_| anchor.is_live()) {
            let witness = anchor.clone();
            let labels = LabelPolicy::default();
            let approved_text = HashMap::new();
            let approved_locales = BTreeSet::new();
            let permitted_source_actions = HashSet::new();
            broker
                .publish(Publication {
                    epoch: anchor.epoch(),
                    authority_witness: Arc::new(move || witness.is_live()),
                    content_mode: ContentMode::ActiveVisibleDocument,
                    source_monitor_serial: watch.serial(),
                    authority: ready.authority,
                    geometry: ready.geometry,
                    parent: ready.parent,
                    application: ready.application,
                    labels: &labels,
                    approved_text: &approved_text,
                    approved_locales: &approved_locales,
                    permitted_source_actions: &permitted_source_actions,
                })
                .await
                .ok()
        } else {
            None
        };
        if let Some(root) = root.filter(|_| anchor.is_live()) {
            if output.send(Event::Published(root)).await.is_ok()
                && let Some(watch) = watch.as_mut()
            {
                tokio::select! {
                    _ = &mut canceled => {},
                    _ = watch.wait_ref() => {
                        broker.invalidate_now();
                        let _ = output.send(Event::Invalidated).await;
                    }
                }
            }
        } else {
            broker.invalidate_now();
            let _ = output.send(Event::Invalidated).await;
        }
        broker.invalidate_now();
        broker.revoke().await;
        if let Some(watch) = watch {
            watch.close().await;
        }
        // Native witness already closed synchronously. Prefer its actual
        // structural-detach ACK before retiring broker objects. On lost ACK,
        // still close our private public-bus connection, never the adapter.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(7), detached).await;
        let retired = broker.retire_revoked().await.is_ok();
        let closed = broker.shutdown_public().await.is_ok();
        let _ = output.send(Event::Retired(retired && closed)).await;
    });
    (
        controller,
        Task::run(stream, move |event| super::Msg::GraftEvent(query, event)),
    )
}

impl Worker {
    pub fn focus(&self, focused: bool) {
        // The broker itself nudges only on actual focus-authority gain.
        self.broker.focus(focused);
    }
    pub fn native_focus_hint(&self) {
        self.broker.notify_native_focus_hint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(scale: f64) -> RegionStamp {
        let bounds = iced::Rectangle {
            x: 100.,
            y: 25.,
            width: 400.,
            height: 300.,
        };
        RegionStamp {
            generation: 1,
            scope: 2,
            target: 3,
            bounds,
            root: iced::Rectangle {
                x: 0.,
                y: 0.,
                width: 800.,
                height: 600.,
            },
            scale,
        }
    }
    #[test]
    fn exact_contain_clip_and_fractional_physical_mapping() {
        let region = stamp(1.25);
        let raw = Rect {
            x: 0.,
            y: 0.,
            w: 500.,
            h: 375.,
        };
        let result = geometry(
            region.bounds,
            region,
            [400, 300],
            [500, 375],
            [0., 0., 400., 300.],
            raw,
        )
        .unwrap();
        assert_eq!(
            result.dest_panel,
            Rect {
                x: 125.,
                y: 31.25,
                w: 500.,
                h: 375.
            }
        );
        let inset = geometry(
            region.bounds,
            region,
            [400, 300],
            [500, 375],
            [10., 20., 380., 260.],
            Rect {
                x: 10.,
                y: 20.,
                w: 475.,
                h: 325.,
            },
        )
        .unwrap();
        assert_eq!(
            inset.dest_panel,
            Rect {
                x: 137.5,
                y: 56.25,
                w: 475.,
                h: 325.
            }
        );
    }
    #[test]
    fn shifted_stale_slot_is_rejected_and_partial_region_is_clipped() {
        let mut region = stamp(1.);
        let slot = region.bounds;
        region.bounds.width = 200.;
        let source = Rect {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 300.,
        };
        let visible = geometry(
            slot,
            region,
            [400, 300],
            [400, 300],
            [0., 0., 400., 300.],
            source,
        )
        .unwrap();
        assert_eq!(
            visible.clip,
            Rect {
                x: 100.,
                y: 25.,
                w: 200.,
                h: 300.
            }
        );
        let shifted = iced::Rectangle { x: 101., ..slot };
        assert!(
            geometry(
                shifted,
                region,
                [400, 300],
                [400, 300],
                [0., 0., 400., 300.],
                source
            )
            .is_none()
        );
    }

    #[test]
    fn unknown_or_unpainted_geometry_fails_closed() {
        let region = stamp(1.);
        let root = Rect {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 300.,
        };
        assert!(
            geometry(
                region.bounds,
                region,
                [400, 300],
                [400, 300],
                [0., 0., 401.2, 300.],
                root
            )
            .is_none()
        );
        assert!(
            geometry(
                region.bounds,
                region,
                [400, 300],
                [400, 300],
                [0., 0., 0., 300.],
                root
            )
            .is_none()
        );
    }
}
