//! Native component geometry and explicit, scoped assistive operations.
//! Native WebKit hit-testing is authoritative; painted containment alone
//! is not proof of renderer z-order or of a hit target.
use super::*;

const WINDOW: u32 = 1;
const PARENT: u32 = 2;
const SCROLL_ANYWHERE: u32 = 6;
const MAX_SCROLL_VIEWPORTS: f64 = 4.;
const MAX_SCROLL_DISTANCE: f64 = 16_384.;
// Source WINDOW coordinates are snapped integers; allow one native logical
// pixel for flooring the mapped point and native rounding.
const SCROLL_POINT_TOLERANCE: f64 = 1.;

fn window_point(
    coord: u32,
    x: i32,
    y: i32,
    parent_origin: Option<(f64, f64)>,
) -> Result<(f64, f64)> {
    match coord {
        WINDOW => Ok((f64::from(x), f64::from(y))),
        PARENT => {
            let (px, py) = parent_origin.ok_or_else(unavailable)?;
            let point = (px + f64::from(x), py + f64::from(y));
            if point.0.is_finite() && point.1.is_finite() {
                Ok(point)
            } else {
                Err(unavailable())
            }
        }
        _ => Err(unsupported()), // Wayland SCREEN coordinates are not known.
    }
}

/// Limit offscreen navigation to an actually mapped, bounded object close
/// to this document viewport. Never send an arbitrary document coordinate.
fn bounded_scroll_rect(geometry: Geometry, rect: Rect) -> bool {
    if !geometry.valid() || !rect.visible() {
        return false;
    }
    let root = geometry.source_anchor;
    let mx = (root.w * MAX_SCROLL_VIEWPORTS).min(MAX_SCROLL_DISTANCE);
    let my = (root.h * MAX_SCROLL_VIEWPORTS).min(MAX_SCROLL_DISTANCE);
    rect.x >= root.x - mx
        && rect.y >= root.y - my
        && rect.x + rect.w <= root.x + root.w + mx
        && rect.y + rect.h <= root.y + root.h + my
}

#[derive(Clone, Copy)]
enum Operation {
    Focus,
    Scroll(u32),
    ScrollPoint { coord: u32, x: i32, y: i32 },
}

fn scroll_point_confirmed(rect: Rect, x: i32, y: i32) -> bool {
    rect.visible()
        && (rect.x - f64::from(x)).abs() <= SCROLL_POINT_TOLERANCE
        && (rect.y - f64::from(y)).abs() <= SCROLL_POINT_TOLERANCE
}

impl Operation {
    fn supported(self) -> bool {
        // WebKitGTK returns true even if an edge-specific alignment is not
        // implemented. Anywhere is the only mode with a visibility proof.
        !matches!(self, Self::Scroll(mode) if mode != SCROLL_ANYWHERE)
    }

    fn valid(self) -> bool {
        match self {
            Self::Focus => true,
            Self::Scroll(mode) => mode <= SCROLL_ANYWHERE,
            Self::ScrollPoint { coord, .. } => matches!(coord, WINDOW | PARENT),
        }
    }
}

fn public_nonsecret_role(role: u32, state: &[u32]) -> bool {
    (1..=129).contains(&role)
        && !production_policy::protected_role(role)
        && !bit(state, STATE_EDITABLE)
        && bit(state, STATE_VISIBLE)
}

impl Object {
    async fn parent_origin(
        &self,
        stamp: Stamp,
        node: &Node,
        geometry: Geometry,
        action: bool,
    ) -> Result<(f64, f64)> {
        let rect = if let Some(parent) = node.parent {
            let (_, parent, _) = self.core.get(self.epoch, parent, action)?;
            let parent = self.core.rect(stamp, action, &parent.source).await?;
            geometry.window(parent).ok_or_else(unavailable)?
        } else {
            // The graft root's *real public* parent is the measured Iced
            // placeholder. Its origin can differ from the native painted
            // panel (letterboxing/inset), so do not substitute panel origin.
            let parent = {
                let s = self.core.state.lock().expect("broker state");
                if !s.ready || !s.current(stamp, action) {
                    return Err(unavailable());
                }
                s.parent.clone().ok_or_else(unavailable)?
            };
            // Exact trusted registered parent, not an address or method from
            // public arguments. No core lock held while the public adapter replies.
            let (bounds,): ((i32, i32, i32, i32),) = decode(
                &bounded(self.core.public.call_method(
                    Some(parent.0.as_str()),
                    parent.1.as_str(),
                    Some(C),
                    "GetExtents",
                    &(WINDOW,),
                ))
                .await?,
            )?;
            let parent = Rect::from_tuple(bounds);
            if !parent.visible()
                || !parent
                    .clip(geometry.dest_panel.clip(geometry.clip))
                    .visible()
            {
                return Err(unavailable());
            }
            parent
        };
        self.core.check_ancestry(stamp, self.id, action).await?;
        if !self.core.current(stamp, action) || !rect.valid() {
            return Err(unavailable());
        }
        Ok((rect.x, rect.y))
    }

    async fn point(
        &self,
        stamp: Stamp,
        node: &Node,
        geometry: Geometry,
        action: bool,
        coord: u32,
        point: (i32, i32),
    ) -> Result<(f64, f64)> {
        let origin = if coord == PARENT {
            Some(self.parent_origin(stamp, node, geometry, action).await?)
        } else {
            None
        };
        window_point(coord, point.0, point.1, origin)
    }

    async fn window(&self) -> Result<Rect> {
        let (_, node, geometry) = self.checked().await?;
        geometry
            .window(node.rect.ok_or_else(unsupported)?)
            .ok_or_else(unavailable)
    }

    async fn extents(&self, coord: u32) -> Result<Rect> {
        self.guarded_read(async {
            if !matches!(coord, WINDOW | PARENT) {
                return Err(unsupported());
            }
            let (stamp, node, geometry) = self.checked_unadmitted().await?;
            let r = geometry
                .window(node.rect.ok_or_else(unsupported)?)
                .ok_or_else(unavailable)?;
            if coord == PARENT {
                let (x, y) = self.parent_origin(stamp, &node, geometry, false).await?;
                let r = Rect {
                    x: r.x - x,
                    y: r.y - y,
                    ..r
                };
                r.valid().then_some(r).ok_or_else(unavailable)
            } else {
                Ok(r)
            }
        })
        .await
    }

    fn current_document_component(&self, stamp: Stamp) -> Result<()> {
        let s = self.core.state.lock().expect("broker state");
        if !s.ready
            || !s.current(stamp, true)
            || !s
                .policy
                .as_ref()
                .is_some_and(|p| p.mode == ContentMode::ActiveVisibleDocument)
        {
            return Err(unavailable());
        }
        let mut current = Some(self.id);
        let mut document = false;
        for _ in 0..32 {
            let Some(id) = current else {
                break;
            };
            let n = s.nodes.get(&id).ok_or_else(unavailable)?;
            if s.dirty.contains(&id)
                || production_policy::protected_role(n.role)
                || bit(&n.state, STATE_EDITABLE)
            {
                return Err(unavailable());
            }
            document |= matches!(n.role, 82 | 95);
            current = n.parent;
            if current.is_none() && n.source != self.core.anchor.root {
                return Err(unavailable());
            }
        }
        (document && current.is_none())
            .then_some(())
            .ok_or_else(unavailable)
    }

    /// Scroll can reveal a currently offscreen visible-semantic descendant
    /// whose immediate layout wrappers are also outside the clip. Require
    /// bounded live geometry for each such wrapper, but still require the
    /// real document itself to be showing. No allowance for hidden/editable
    /// ancestors or for offscreen focus/text operations.
    async fn scroll_ancestors(&self, stamp: Stamp, geometry: Geometry) -> Result<()> {
        let (chain, mut above_document) = {
            let s = self.core.state.lock().expect("broker state");
            if !s.ready || !s.current(stamp, true) {
                return Err(unavailable());
            }
            let target = s.nodes.get(&self.id).ok_or_else(unavailable)?;
            let mut parent = target.parent;
            let mut chain = Vec::new();
            while let Some(id) = parent {
                if chain.len() >= 32 {
                    return Err(unavailable());
                }
                let node = s.nodes.get(&id).ok_or_else(unavailable)?;
                parent = node.parent;
                chain.push(node.clone());
            }
            (chain, matches!(target.role, 82 | 95))
        };
        for ancestor in chain {
            let state = self.core.read_state(stamp, true, &ancestor.source).await?;
            if production_policy::protected_role(ancestor.role) || bit(&state, STATE_EDITABLE) {
                return Err(unavailable());
            }
            let document = matches!(ancestor.role, 82 | 95);
            if above_document && matches!(ancestor.role, 20 | 49) {
                continue;
            }
            if !bit(&state, STATE_VISIBLE) {
                return Err(unavailable());
            }
            if !bit(&state, STATE_SHOWING)
                && (document
                    || above_document
                    || ancestor.rect.is_none()
                    || !bounded_scroll_rect(
                        geometry,
                        self.core.rect(stamp, true, &ancestor.source).await?,
                    ))
            {
                return Err(unavailable());
            }
            above_document |= document;
        }
        self.core
            .current(stamp, true)
            .then_some(())
            .ok_or_else(unavailable)
    }

    /// Reprove the actual root before interpreting a previously measured
    /// transform. Native full-page scrolling can displace this root without
    /// changing the active document or topology generation.
    pub(super) async fn verify_calibration(
        &self,
        stamp: Stamp,
        action: bool,
        geometry: Geometry,
    ) -> Result<()> {
        let actual = self
            .core
            .rect(stamp, action, &self.core.anchor.root)
            .await?;
        if actual == geometry.source_anchor {
            return Ok(());
        }
        let wake = {
            let mut state = self.core.state.lock().expect("broker state");
            // Calibration belongs to this publication even if outer focus
            // was lost in the meantime. Never invalidate a newer epoch.
            state.ready && state.current(stamp, false) && state.invalidate_publication()
        };
        if wake {
            self.core.focus_wakeup.notify_one();
        }
        Err(unavailable())
    }

    fn invalidate_scroll_if_current(&self, stamp: Stamp, operation: Operation) {
        if matches!(operation, Operation::Focus) {
            return;
        }
        let wake = {
            let mut state = self.core.state.lock().expect("broker state");
            // Never invalidate an authority that changed while the native
            // operation was in flight. The old witness is already closed.
            state.ready && state.current(stamp, true) && state.invalidate_publication()
        };
        if wake {
            self.core.focus_wakeup.notify_one();
        }
    }

    async fn component_operation(&self, operation: Operation) -> Result<bool> {
        if !operation.valid() {
            return Err(invalid());
        }
        if !operation.supported() {
            return Ok(false);
        }
        let _permit = self.core.ingress.try_acquire().map_err(|_| unavailable())?;
        let (stamp, node, geometry) = self.core.get(self.epoch, self.id, true)?;
        let _dispatch = tokio::time::timeout(RPC, self.core.dispatch.lock())
            .await
            .map_err(|_| unavailable())?;
        // Keep the dispatch lock through the typed source call and its one
        // fresh postcondition. Blur/retirement closes witness immediately.
        let validation = tokio::time::timeout(RPC, async {
            self.current_document_component(stamp)?;
            self.verify_calibration(stamp, true, geometry).await?;
            self.core.check_ancestry(stamp, self.id, true).await?;
            if matches!(operation, Operation::Focus) {
                self.core.visible_ancestors(stamp, self.id, true).await?;
            } else {
                self.scroll_ancestors(stamp, geometry).await?;
            }
            let interfaces: Vec<String> = decode(
                &self
                    .core
                    .call(stamp, true, &node.source, A, "GetInterfaces", &())
                    .await?,
            )?;
            if node.rect.is_none() || !interfaces.iter().any(|s| s == C) {
                return Err(unsupported());
            }
            let state = self.core.read_state(stamp, true, &node.source).await?;
            let rect = self.core.rect(stamp, true, &node.source).await?;
            if !public_nonsecret_role(node.role, &state) || !rect.visible() {
                return Err(unavailable());
            }
            let painted =
                bit(&state, STATE_SHOWING) && geometry.painted(rect).is_some_and(Rect::visible);
            let coordinates = match operation {
                Operation::Focus => {
                    if !painted
                        || structural_focus_wrapper(node.role)
                        || !bit(&state, STATE_FOCUSABLE)
                        || !bit(&state, STATE_ENABLED)
                        || !bit(&state, STATE_SENSITIVE)
                    {
                        return Err(unavailable());
                    }
                    None
                }
                Operation::Scroll(_) => {
                    if !bounded_scroll_rect(geometry, rect) {
                        return Err(unavailable());
                    }
                    None
                }
                Operation::ScrollPoint { coord, x, y } => {
                    if !bounded_scroll_rect(geometry, rect) {
                        return Err(unavailable());
                    }
                    let (wx, wy) = self
                        .point(stamp, &node, geometry, true, coord, (x, y))
                        .await?;
                    let (sx, sy) = geometry.source_point(wx, wy).ok_or_else(unavailable)?;
                    Some((sx, sy))
                }
            };
            self.verify_calibration(stamp, true, geometry).await?;
            self.current_document_component(stamp)?;
            Ok(coordinates)
        })
        .await;
        let Ok(Ok(coordinates)) = validation else {
            return Ok(false);
        };
        if !self.core.current(stamp, true) {
            return Ok(false);
        }
        let reply = match operation {
            Operation::Focus => {
                self.core
                    .call(stamp, true, &node.source, C, "GrabFocus", &())
                    .await
            }
            Operation::Scroll(mode) => {
                self.core
                    .call(stamp, true, &node.source, C, "ScrollTo", &(mode,))
                    .await
            }
            Operation::ScrollPoint { .. } => {
                let Some((sx, sy)) = coordinates else {
                    return Ok(false);
                };
                self.core
                    .call(
                        stamp,
                        true,
                        &node.source,
                        C,
                        "ScrollToPoint",
                        &(WINDOW, sx, sy),
                    )
                    .await
            }
        };
        let ok: bool = match reply {
            Ok(message) => match decode(&message) {
                Ok(ok) => ok,
                Err(e) => {
                    self.invalidate_scroll_if_current(stamp, operation);
                    return Err(e);
                }
            },
            Err(fdo::Error::NotSupported(_)) => return Ok(false),
            Err(e) => {
                self.invalidate_scroll_if_current(stamp, operation);
                return Err(e);
            }
        };
        if !ok || !self.core.current(stamp, true) {
            return Ok(false);
        }
        // WebKitGTK 2.54.5 updates state/extents synchronously for the
        // verified operations. No wait or polling; if another renderer
        // reports early success, return false rather than guessing an effect.
        let after = tokio::time::timeout(RPC, async {
            self.current_document_component(stamp)?;
            self.verify_calibration(stamp, true, geometry).await?;
            self.core.check_ancestry(stamp, self.id, true).await?;
            self.core.visible_ancestors(stamp, self.id, true).await?;
            let state = self.core.read_state(stamp, true, &node.source).await?;
            let rect = self.core.rect(stamp, true, &node.source).await?;
            let painted = geometry.painted(rect).ok_or_else(unavailable)?;
            if !public_nonsecret_role(node.role, &state)
                || !bit(&state, STATE_SHOWING)
                || !painted.visible()
            {
                return Err(unavailable());
            }
            if matches!(operation, Operation::Focus)
                && (!bit(&state, STATE_FOCUSED)
                    || !bit(&state, STATE_FOCUSABLE)
                    || !bit(&state, STATE_ENABLED)
                    || !bit(&state, STATE_SENSITIVE))
            {
                return Err(unavailable());
            }
            if let Some((sx, sy)) = coordinates
                && !scroll_point_confirmed(rect, sx, sy)
            {
                return Err(unavailable());
            }
            self.verify_calibration(stamp, true, geometry).await?;
            self.current_document_component(stamp)?;
            Ok((state, rect))
        })
        .await;
        let Ok(Ok((state, rect))) = after else {
            // A real scroll can change native calibration, e.g. WebKit
            // reports its root displaced after top-level document scroll.
            // This effect was authorized but the result cannot be confirmed.
            // Retire this publication instead of serving stale geometry.
            self.invalidate_scroll_if_current(stamp, operation);
            return Ok(false);
        };
        let mut s = self.core.state.lock().expect("broker state");
        if !s.ready || !s.current(stamp, true) || s.dirty.contains(&self.id) {
            return Ok(false);
        }
        let Some(current) = s.nodes.get_mut(&self.id) else {
            return Ok(false);
        };
        // Only verified live target geometry/state. Never cache a native
        // value or text, and never fabricate a successful focus event.
        current.rect = Some(rect);
        current.state = state;
        if matches!(operation, Operation::Focus) {
            self.core.focus_wakeup.notify_one();
        }
        Ok(true)
    }
}

pub(super) struct Component(pub(super) Object);

#[interface(name = "org.a11y.atspi.Component")]
impl Component {
    async fn get_extents(&self, coord: u32) -> Result<((i32, i32, i32, i32),)> {
        Ok((self.0.extents(coord).await?.tuple(),))
    }

    async fn contains(&self, x: i32, y: i32, coord: u32) -> Result<bool> {
        self.0
            .guarded_read(async {
                let (stamp, node, geometry) = self.0.checked_unadmitted().await?;
                let (wx, wy) = self
                    .0
                    .point(stamp, &node, geometry, false, coord, (x, y))
                    .await?;
                if !self.0.core.current(stamp, false) {
                    return Err(unavailable());
                }
                // Geometric containment only. Native WebKit Contains returns
                // false for the tested rendered controls; never use this mapped
                // rectangle as proof of a hit or as action authority.
                Ok(node
                    .rect
                    .and_then(|r| geometry.painted(r))
                    .is_some_and(|r| r.contains(wx, wy)))
            })
            .await
    }

    async fn get_accessible_at_point(&self, x: i32, y: i32, coord: u32) -> Result<(PublicRef,)> {
        self.0
            .guarded_read(async {
                let (stamp, node, geometry) = self.0.checked_unadmitted().await?;
                let (wx, wy) = self
                    .0
                    .point(stamp, &node, geometry, false, coord, (x, y))
                    .await?;
                let Some((sx, sy)) = geometry.source_point(wx, wy) else {
                    return Ok((null(),));
                };
                if !node
                    .rect
                    .and_then(|r| geometry.painted(r))
                    .is_some_and(|r| r.contains(wx, wy))
                {
                    return Ok((null(),));
                }
                let reply = self
                    .0
                    .core
                    .call(
                        stamp,
                        false,
                        &node.source,
                        C,
                        "GetAccessibleAtPoint",
                        &(sx, sy, WINDOW),
                    )
                    .await;
                let (raw,): (RawRef,) = match reply {
                    Ok(message) => decode(&message)?,
                    // The native renderer explicitly did not supply a target.
                    // A unique admitted paint rectangle cannot prove z-order.
                    Err(fdo::Error::NotSupported(_)) => return Ok((null(),)),
                    Err(e) => return Err(e),
                };
                if raw.0.is_empty() || raw.1.as_str() == NULL {
                    return Ok((null(),));
                }
                let source = self.0.core.source_ref(stamp, false, raw).await?;
                let (id, role) = {
                    let s = self.0.core.state.lock().expect("broker state");
                    if !s.current(stamp, false) || !s.ready {
                        return Err(unavailable());
                    }
                    let Some((id, found)) = s.nodes.iter().find(|(_, n)| n.source == source) else {
                        return Ok((null(),));
                    };
                    let mut parent = Some(*id);
                    let mut descendant = false;
                    for _ in 0..=MAX_DEPTH {
                        match parent {
                            Some(p) if p == self.0.id => {
                                descendant = true;
                                break;
                            }
                            Some(p) => parent = s.nodes.get(&p).and_then(|n| n.parent),
                            None => break,
                        }
                    }
                    if !descendant || s.dirty.contains(id) || found.rect.is_none() {
                        return Ok((null(),));
                    }
                    (*id, found.role)
                };
                self.0.core.check_ancestry(stamp, id, false).await?;
                self.0.core.visible_ancestors(stamp, id, false).await?;
                let actual = self.0.core.rect(stamp, false, &source).await?;
                let state = self.0.core.read_state(stamp, false, &source).await?;
                if !public_nonsecret_role(role, &state)
                    || !bit(&state, STATE_SHOWING)
                    || !geometry.painted(actual).is_some_and(|r| r.contains(wx, wy))
                {
                    return Ok((null(),));
                }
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

    async fn grab_focus(&self) -> Result<bool> {
        self.0.component_operation(Operation::Focus).await
    }

    async fn scroll_to(&self, scroll_type: u32) -> Result<bool> {
        self.0
            .component_operation(Operation::Scroll(scroll_type))
            .await
    }

    async fn scroll_to_point(&self, coord: u32, x: i32, y: i32) -> Result<bool> {
        self.0
            .component_operation(Operation::ScrollPoint { coord, x, y })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry() -> Geometry {
        Geometry {
            source_anchor: Rect {
                x: 0.,
                y: 0.,
                w: 800.,
                h: 600.,
            },
            dest_panel: Rect {
                x: 300.,
                y: 80.,
                w: 800.,
                h: 600.,
            },
            clip: Rect {
                x: 310.,
                y: 90.,
                w: 780.,
                h: 580.,
            },
        }
    }

    #[test]
    fn parent_coordinates_use_actual_origin_not_the_paint_slot() {
        assert_eq!(
            window_point(PARENT, 20, 30, Some((280., 70.))).unwrap(),
            (300., 100.)
        );
        assert_eq!(window_point(WINDOW, 20, 30, None).unwrap(), (20., 30.));
        assert!(window_point(0, 20, 30, None).is_err());
        assert!(window_point(PARENT, 20, 30, None).is_err());
        assert!(geometry().source_point(300., 100.).is_none());
        assert_eq!(geometry().source_point(320., 100.), Some((20, 20)));
    }

    #[test]
    fn scroll_targets_are_bounded_and_enums_are_typed() {
        let g = geometry();
        let far = Rect {
            x: 20.,
            y: 1254.,
            w: 160.,
            h: 46.,
        };
        assert!(bounded_scroll_rect(g, far));
        assert!(!bounded_scroll_rect(g, Rect { y: 100_000., ..far }));
        assert!(!bounded_scroll_rect(g, Rect { w: 0., ..far }));
        assert!(!bounded_scroll_rect(g, Rect { x: f64::NAN, ..far }));
        for mode in 0..=6 {
            assert!(Operation::Scroll(mode).valid());
            assert_eq!(Operation::Scroll(mode).supported(), mode == SCROLL_ANYWHERE);
        }
        assert!(!Operation::Scroll(7).valid());
        assert!(
            !Operation::ScrollPoint {
                coord: 0,
                x: 1,
                y: 2
            }
            .valid()
        );
    }

    #[test]
    fn scroll_point_requires_real_origin_not_containment() {
        let r = Rect {
            x: 20.,
            y: 100.,
            w: 160.,
            h: 46.,
        };
        assert!(scroll_point_confirmed(r, 20, 100));
        assert!(scroll_point_confirmed(r, 21, 99));
        assert!(r.contains(40., 120.));
        assert!(!scroll_point_confirmed(r, 40, 120));
        assert!(!scroll_point_confirmed(r, 22, 100));
        assert!(!scroll_point_confirmed(Rect { w: 0., ..r }, 20, 100));
    }
}
