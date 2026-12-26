//! Keyboard traversal and reveal in the active Iced widget tree.
use iced::{
    Rectangle, Task, Vector,
    advanced::widget::{
        Id, Operation, operate,
        operation::{Focusable, Outcome, Scrollable, scrollable::AbsoluteOffset},
    },
};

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

enum Direction {
    Step { previous: bool },
    Target(Id),
}

struct Traversal {
    direction: Direction,
    count: usize,
    focused: Option<usize>,
    eligible: Vec<Target>,
    scroll_count: usize,
    pending_scroll: Option<ScrollScope>,
    scroll_ancestors: Vec<ScrollScope>,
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

    fn finish(&self) -> Outcome<M> {
        let Some(target) = self.selected() else {
            return Outcome::None;
        };
        Outcome::Chain(Box::new(Select {
            index: target.index,
            current: 0,
            scroll_index: 0,
            reveals: target.reveals.clone(),
        }))
    }
}

struct Select {
    index: usize,
    current: usize,
    scroll_index: usize,
    reveals: Vec<(usize, AbsoluteOffset<Option<f32>>)>,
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

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        let focused = self.index == self.current;
        if focused != state.is_focused() {
            if focused {
                state.focus();
            } else {
                state.unfocus();
            }
        }
        self.current += 1;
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
