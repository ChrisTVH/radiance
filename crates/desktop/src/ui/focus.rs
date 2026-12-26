//! Keyboard traversal and reveal in the active Iced widget tree.
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use iced::{
    Event, Rectangle, Task, Vector,
    advanced::widget::{
        Id, Operation, operate,
        operation::{Focusable, Outcome, Scrollable, scrollable::AbsoluteOffset},
    },
    mouse, touch,
};

/// Visual focus follows the input that caused it; logical focus still drives
/// traversal, activation and the accessibility tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ControlFocus {
    #[default]
    None,
    Pointer,
    Keyboard,
}

impl Focusable for ControlFocus {
    fn is_focused(&self) -> bool {
        *self != Self::None
    }

    fn focus(&mut self) {
        *self = Self::Keyboard;
    }

    fn unfocus(&mut self) {
        *self = Self::None;
    }
}

impl ControlFocus {
    pub(crate) fn visible(self) -> bool {
        self == Self::Keyboard
    }

    fn replace(&mut self, next: Self) -> bool {
        std::mem::replace(self, next) != next
    }

    pub(crate) fn pointer(&mut self, focused: bool) -> bool {
        self.replace(if focused { Self::Pointer } else { Self::None })
    }

    pub(crate) fn hide_on_pointer(&mut self, event: &Event) -> bool {
        self.visible()
            && matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(_))
                    | Event::Touch(touch::Event::FingerPressed { .. })
            )
            && self.pointer(true)
    }

    pub(crate) fn keyboard(&mut self) -> bool {
        self.is_focused() && self.replace(Self::Keyboard)
    }
}

/// Count eligible mounted targets, then assign focus exclusively to the
/// chosen target, including a single-step wrap at each end.
pub(crate) fn step<M: Send + 'static>(previous: bool) -> Task<M> {
    operate(Traversal::new(Direction::Step { previous }))
}

/// Focus an identified control and reveal it through its scroll ancestors.
/// An absent or ambiguous ID is not allowed to move focus elsewhere.
pub(crate) fn target<M: Send + 'static>(id: impl Into<Id>) -> Task<M> {
    operate(Traversal::new(Direction::Target(id.into())))
}

/// Immutable authority of one live native page layout. Values are opaque
/// generations and IDs, never page content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PageTravelStamp {
    pub host: u64,
    pub surface: u64,
    pub frame: u64,
    pub viewport: u64,
    pub tab: u64,
    pub chrome_revision: u64,
    pub window: iced::window::Id,
}

impl PageTravelStamp {
    /// Layout revision changes invalidate direction, not the existing page
    /// focus lease. All host, viewport, tab and window identities must match.
    pub(crate) fn same_lease(self, other: Self) -> bool {
        Self {
            chrome_revision: other.chrome_revision,
            ..self
        } == other
    }
}

/// One asynchronous exit operation. Cancellation cannot move focus, and a
/// successful operation must actually focus the destination and leave the page.
#[derive(Clone, Default)]
pub(crate) struct PageExit(Arc<AtomicU8>);

impl PageExit {
    pub(crate) fn cancel(&self) {
        let _ = self
            .0
            .compare_exchange(0, 2, Ordering::Relaxed, Ordering::Relaxed);
    }

    pub(crate) fn applied(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 1
    }

    fn pending(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 0
    }

    fn complete(&self) {
        let _ = self
            .0
            .compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// A live surface proves its current authority and that it still owns focus.
pub(crate) struct PageFocusWitness {
    pub stamp: PageTravelStamp,
    pub focused: bool,
}

/// Only an actual keyboard focus transition writes this marker. Direct AT
/// GrabFocus and pointer focus do not imply a traversal into the document.
#[derive(Default)]
pub(crate) struct FocusArrival(pub Option<bool>);

pub(crate) fn leave_page<M: Send + 'static>(
    anchor: Id,
    stamp: PageTravelStamp,
    previous: bool,
    exit: PageExit,
) -> Task<M> {
    let mut traversal = Traversal::new(Direction::Adjacent {
        anchor,
        stamp,
        previous,
    });
    traversal.exit = Some(exit);
    operate(traversal)
}

enum Direction {
    Step {
        previous: bool,
    },
    Target(Id),
    Adjacent {
        anchor: Id,
        stamp: PageTravelStamp,
        previous: bool,
    },
}

struct Traversal {
    direction: Direction,
    count: usize,
    focused: Option<usize>,
    eligible: Vec<Target>,
    scroll_count: usize,
    pending_scroll: Option<ScrollScope>,
    scroll_ancestors: Vec<ScrollScope>,
    witness: Option<(Id, PageTravelStamp, bool)>,
    ambiguous_witness: bool,
    exit: Option<PageExit>,
}

struct Target {
    index: usize,
    id: Option<Id>,
    reveals: Vec<(usize, AbsoluteOffset<Option<f32>>)>,
}

struct ScrollScope {
    index: usize,
    viewport: Rectangle,
    content: Rectangle,
    translation: Vector,
}

fn axis_reveal(
    start: f32,
    length: f32,
    low: f32,
    span: f32,
    content_span: f32,
    offset: f32,
) -> f32 {
    let visible_start = start - offset;
    let visible_end = visible_start + length;
    let candidate = if length > span || visible_start < low {
        start - low
    } else if visible_end > low + span {
        start + length - low - span
    } else {
        offset
    };
    candidate.clamp(0.0, (content_span - span).max(0.0))
}

fn usable(rect: Rectangle) -> bool {
    [rect.x, rect.y, rect.width, rect.height]
        .into_iter()
        .all(f32::is_finite)
        && rect.width > 0.0
        && rect.height > 0.0
}

// Iced operations use unscrolled layout coordinates, even inside nested
// scrollables. Reveal the target from the innermost scroller outward, and
// forward only the resulting visible portion to the enclosing scroller.
// No virtualized controls are materialized by this operation.
fn reveal_plan(
    mut bounds: Rectangle,
    ancestors: &[ScrollScope],
) -> Option<Vec<(usize, AbsoluteOffset<Option<f32>>)>> {
    if !usable(bounds) {
        return None;
    }
    let mut reveals = Vec::new();
    for scope in ancestors.iter().rev() {
        if !usable(scope.viewport)
            || !usable(scope.content)
            || !scope.translation.x.is_finite()
            || !scope.translation.y.is_finite()
        {
            return None;
        }
        let x = axis_reveal(
            bounds.x,
            bounds.width,
            scope.viewport.x,
            scope.viewport.width,
            scope.content.width,
            scope.translation.x,
        );
        let y = axis_reveal(
            bounds.y,
            bounds.height,
            scope.viewport.y,
            scope.viewport.height,
            scope.content.height,
            scope.translation.y,
        );
        let offset = AbsoluteOffset {
            x: (x != scope.translation.x).then_some(x),
            y: (y != scope.translation.y).then_some(y),
        };
        if offset.x.is_some() || offset.y.is_some() {
            reveals.push((scope.index, offset));
        }
        bounds.x -= x;
        bounds.y -= y;
        bounds = bounds.intersection(&scope.viewport)?;
        if !usable(bounds) {
            return None;
        }
    }
    Some(reveals)
}

impl Traversal {
    fn new(direction: Direction) -> Self {
        Self {
            direction,
            count: 0,
            focused: None,
            eligible: Vec::new(),
            scroll_count: 0,
            pending_scroll: None,
            scroll_ancestors: Vec::new(),
            witness: None,
            ambiguous_witness: false,
            exit: None,
        }
    }

    fn selected(&self) -> Option<&Target> {
        match &self.direction {
            Direction::Target(id) => {
                let mut matching = self
                    .eligible
                    .iter()
                    .filter(|target| target.id.as_ref() == Some(id));
                let target = matching.next()?;
                matching.next().is_none().then_some(target)
            }
            Direction::Adjacent {
                anchor,
                stamp,
                previous,
            } => {
                if self.exit.as_ref().is_some_and(|exit| !exit.pending())
                    || self.ambiguous_witness
                    || !self
                        .witness
                        .as_ref()
                        .is_some_and(|(id, observed, focused)| {
                            id == anchor && observed == stamp && *focused
                        })
                {
                    return None;
                }
                let mut matches = self
                    .eligible
                    .iter()
                    .enumerate()
                    .filter(|(_, target)| target.id.as_ref() == Some(anchor));
                let (index, _) = matches.next()?;
                if matches.next().is_some() || self.focused != Some(index) {
                    return None;
                }
                let count = self.eligible.len();
                if count <= 1 {
                    return None;
                }
                let adjacent = if *previous {
                    (index + count - 1) % count
                } else {
                    (index + 1) % count
                };
                self.eligible.get(adjacent)
            }
            Direction::Step { previous } => {
                let count = self.eligible.len();
                if count == 0 {
                    return None;
                }
                let index = match (*previous, self.focused) {
                    (true, None | Some(0)) => count - 1,
                    (true, Some(index)) => index - 1,
                    (false, None) => 0,
                    (false, Some(index)) => (index + 1) % count,
                };
                self.eligible.get(index)
            }
        }
    }
}

impl<M: 'static> Operation<M> for Traversal {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<M>)) {
        // Scrollable::operate reports its viewport immediately before
        // traversing its content. Restore the ancestor stack on return.
        let depth = self.scroll_ancestors.len();
        if let Some(scope) = self.pending_scroll.take() {
            self.scroll_ancestors.push(scope);
        }
        visit(self);
        self.scroll_ancestors.truncate(depth);
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        viewport: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.pending_scroll = Some(ScrollScope {
            index: self.scroll_count,
            viewport,
            content,
            translation,
        });
        self.scroll_count += 1;
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        if let Some(reveals) = reveal_plan(bounds, &self.scroll_ancestors) {
            if state.is_focused() && self.focused.is_none() {
                self.focused = Some(self.eligible.len());
            }
            self.eligible.push(Target {
                index: self.count,
                id: id.cloned(),
                reveals,
            });
        }
        self.count += 1;
    }

    fn custom(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn std::any::Any) {
        if let (Some(id), Some(witness)) = (id, state.downcast_ref::<PageFocusWitness>()) {
            self.ambiguous_witness |= self
                .witness
                .replace((id.clone(), witness.stamp, witness.focused))
                .is_some();
        }
    }

    fn finish(&self) -> Outcome<M> {
        let Some(target) = self.selected() else {
            return Outcome::None;
        };
        Outcome::Chain(Box::new(Select {
            index: target.index,
            current: 0,
            scroll_index: 0,
            reveals: target.reveals.clone(),
            arrival: match &self.direction {
                Direction::Step { previous } => target.id.clone().map(|id| (id, *previous)),
                Direction::Target(_) | Direction::Adjacent { .. } => None,
            },
            arrived: false,
            exit: match &self.direction {
                Direction::Adjacent { anchor, .. } => {
                    self.exit.clone().map(|exit| (anchor.clone(), exit))
                }
                _ => None,
            },
            destination_focused: false,
            page_released: false,
        }))
    }
}

struct Select {
    index: usize,
    current: usize,
    scroll_index: usize,
    reveals: Vec<(usize, AbsoluteOffset<Option<f32>>)>,
    arrival: Option<(Id, bool)>,
    arrived: bool,
    exit: Option<(Id, PageExit)>,
    destination_focused: bool,
    page_released: bool,
}

impl<M> Operation<M> for Select {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<M>)) {
        visit(self);
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        _: Vector,
        state: &mut dyn Scrollable,
    ) {
        if self.exit.as_ref().is_some_and(|(_, exit)| !exit.pending()) {
            return;
        }
        if let Some((_, offset)) = self
            .reveals
            .iter()
            .find(|(index, _)| *index == self.scroll_index)
        {
            // Radiance's scrollers use Iced's default start anchor.
            state.scroll_to(*offset);
        }
        self.scroll_index += 1;
    }

    fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if self.exit.as_ref().is_some_and(|(_, exit)| !exit.pending()) {
            return;
        }
        let focused = self.index == self.current;
        if focused != state.is_focused() {
            if focused {
                state.focus();
                self.arrived = true;
            } else {
                state.unfocus();
            }
        }
        if let Some((anchor, _)) = &self.exit {
            self.destination_focused |= focused && state.is_focused();
            self.page_released |= id == Some(anchor) && !state.is_focused();
        }
        self.current += 1;
    }

    fn custom(&mut self, id: Option<&Id>, _: Rectangle, data: &mut dyn std::any::Any) {
        if self.arrived
            && let Some((target, previous)) = &self.arrival
            && id == Some(target)
            && let Some(marker) = data.downcast_mut::<FocusArrival>()
        {
            marker.0 = Some(*previous);
            self.arrival = None;
        }
    }

    fn finish(&self) -> Outcome<M> {
        if let Some((_, exit)) = &self.exit
            && self.destination_focused
            && self.page_released
        {
            exit.complete();
        }
        Outcome::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct State(bool);

    impl Focusable for State {
        fn is_focused(&self) -> bool {
            self.0
        }
        fn focus(&mut self) {
            self.0 = true;
        }
        fn unfocus(&mut self) {
            self.0 = false;
        }
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }

    fn apply<const N: usize>(initial: [bool; N], previous: bool) -> [bool; N] {
        let mut states = initial.map(State);
        let mut traversal = Traversal::new(Direction::Step { previous });
        for state in &mut states {
            Operation::<()>::focusable(&mut traversal, None, rect(0., 0., 5., 5.), state);
        }
        if let Outcome::Chain(mut select) = Operation::<()>::finish(&traversal) {
            for state in &mut states {
                select.focusable(None, rect(0., 0., 5., 5.), state);
            }
        }
        states.map(|state| state.0)
    }

    #[test]
    fn traversal_wraps_and_selects_only_one_target() {
        assert_eq!(apply([false, false, false], false), [true, false, false]);
        assert_eq!(apply([false, false, false], true), [false, false, true]);
        assert_eq!(apply([false, false, true], false), [true, false, false]);
        assert_eq!(apply([true, false, false], true), [false, false, true]);
        assert_eq!(apply([true, false, true], false), [false, true, false]);
        assert_eq!(apply([true], false), [true]);
        assert!(apply([], true).is_empty());
    }

    #[test]
    fn nested_scroll_reveal_is_inner_first_and_clamped() {
        let outer = ScrollScope {
            index: 0,
            viewport: rect(0., 0., 100., 100.),
            content: rect(0., 0., 100., 500.),
            translation: Vector::new(0., 0.),
        };
        let inner = ScrollScope {
            index: 1,
            viewport: rect(0., 150., 80., 60.),
            content: rect(0., 150., 80., 300.),
            translation: Vector::new(0., 10.),
        };
        let reveals = reveal_plan(rect(5., 360., 30., 20.), &[outer, inner]).unwrap();
        assert_eq!(
            reveals,
            vec![
                (
                    1,
                    AbsoluteOffset {
                        x: None,
                        y: Some(170.)
                    }
                ),
                (
                    0,
                    AbsoluteOffset {
                        x: None,
                        y: Some(110.)
                    }
                ),
            ]
        );
    }

    #[test]
    fn focus_by_id_rejects_missing_duplicate_and_zero_size_targets() {
        let id = Id::new("target");
        let mut traversal = Traversal::new(Direction::Target(id.clone()));
        let mut state = State(false);
        Operation::<()>::focusable(&mut traversal, Some(&id), Rectangle::default(), &mut state);
        assert!(traversal.selected().is_none());
        Operation::<()>::focusable(&mut traversal, Some(&id), rect(0., 0., 5., 5.), &mut state);
        assert_eq!(traversal.selected().unwrap().index, 1);
        Operation::<()>::focusable(&mut traversal, Some(&id), rect(0., 0., 5., 5.), &mut state);
        assert!(traversal.selected().is_none());
    }

    #[test]
    fn native_boundary_requires_current_focused_page_and_wraps_exactly_once() {
        let page = Id::new("page");
        let stamp = PageTravelStamp {
            host: 1,
            surface: 2,
            frame: 3,
            viewport: 4,
            tab: 5,
            chrome_revision: 6,
            window: iced::window::Id::unique(),
        };
        let bounds = rect(0., 0., 5., 5.);
        for (previous, expected) in [(false, 0), (true, 1)] {
            let mut traversal = Traversal::new(Direction::Adjacent {
                anchor: page.clone(),
                stamp,
                previous,
            });
            let mut state = [State(false), State(false), State(true)];
            let ids = [Id::new("first"), Id::new("second"), page.clone()];
            for (state, id) in state.iter_mut().zip(&ids) {
                Operation::<()>::focusable(&mut traversal, Some(id), bounds, state);
            }
            assert!(traversal.selected().is_none());
            Operation::<()>::custom(
                &mut traversal,
                Some(&page),
                bounds,
                &mut PageFocusWitness {
                    stamp,
                    focused: true,
                },
            );
            assert_eq!(traversal.selected().unwrap().index, expected);
            if let Outcome::Chain(mut select) = Operation::<()>::finish(&traversal) {
                for (state, id) in state.iter_mut().zip(&ids) {
                    select.focusable(Some(id), bounds, state);
                }
            } else {
                panic!("adjacent focus");
            }
            assert_eq!(state.map(|s| s.0), [expected == 0, expected == 1, false]);
            Operation::<()>::custom(
                &mut traversal,
                Some(&page),
                bounds,
                &mut PageFocusWitness {
                    stamp,
                    focused: true,
                },
            );
            assert!(traversal.selected().is_none());
        }
        let mut traversal = Traversal::new(Direction::Adjacent {
            anchor: page.clone(),
            stamp,
            previous: false,
        });
        Operation::<()>::focusable(&mut traversal, Some(&page), bounds, &mut State(true));
        Operation::<()>::focusable(&mut traversal, None, bounds, &mut State(false));
        Operation::<()>::custom(
            &mut traversal,
            Some(&page),
            bounds,
            &mut PageFocusWitness {
                stamp: PageTravelStamp { frame: 9, ..stamp },
                focused: true,
            },
        );
        assert!(traversal.selected().is_none());
    }

    #[test]
    fn exit_guard_reports_actual_page_release_and_cancels_old_direction() {
        let page = Id::new("page");
        let stamp = PageTravelStamp {
            host: 1,
            surface: 2,
            frame: 3,
            viewport: 4,
            tab: 5,
            chrome_revision: 6,
            window: iced::window::Id::unique(),
        };
        let bounds = rect(0., 0., 5., 5.);
        for cancelled in [false, true] {
            let exit = PageExit::default();
            let mut traversal = Traversal::new(Direction::Adjacent {
                anchor: page.clone(),
                stamp,
                previous: false,
            });
            traversal.exit = Some(exit.clone());
            let mut target = State(false);
            let mut source = State(true);
            Operation::<()>::focusable(&mut traversal, None, bounds, &mut target);
            Operation::<()>::focusable(&mut traversal, Some(&page), bounds, &mut source);
            Operation::<()>::custom(
                &mut traversal,
                Some(&page),
                bounds,
                &mut PageFocusWitness {
                    stamp,
                    focused: true,
                },
            );
            let Outcome::Chain(mut select) = Operation::<()>::finish(&traversal) else {
                panic!("adjacent focus");
            };
            if cancelled {
                exit.cancel();
            }
            select.focusable(None, bounds, &mut target);
            select.focusable(Some(&page), bounds, &mut source);
            let _ = select.finish();
            assert_eq!(exit.applied(), !cancelled);
            assert_eq!(target.0, !cancelled);
            assert_eq!(source.0, cancelled);
        }
    }

    #[test]
    fn only_physical_step_reports_arrival_at_the_actual_target() {
        let page = Id::new("page");
        let bounds = rect(0., 0., 5., 5.);
        for (direction, expected) in [
            (Direction::Step { previous: true }, Some(true)),
            (Direction::Target(page.clone()), None),
        ] {
            let mut traversal = Traversal::new(direction);
            let mut first = State(true);
            let mut last = State(false);
            Operation::<()>::focusable(&mut traversal, None, bounds, &mut first);
            Operation::<()>::focusable(&mut traversal, Some(&page), bounds, &mut last);
            let Outcome::Chain(mut select) = Operation::<()>::finish(&traversal) else {
                panic!("select");
            };
            select.focusable(None, bounds, &mut first);
            select.focusable(Some(&page), bounds, &mut last);
            let mut marker = FocusArrival::default();
            select.custom(Some(&page), bounds, &mut marker);
            assert_eq!(marker.0, expected);
            assert!(last.0 && !first.0);
        }
    }

    #[test]
    fn focusable_not_revealable_within_scroll_extent_is_excluded() {
        let scope = ScrollScope {
            index: 0,
            viewport: rect(0., 0., 100., 100.),
            content: rect(0., 0., 100., 200.),
            translation: Vector::ZERO,
        };
        assert!(reveal_plan(rect(5., 301., 10., 10.), &[scope]).is_none());
    }
}
