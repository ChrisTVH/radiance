//! Reveal a newly opened form without scrolling past its first fields.

use super::OPTIONS_SCROLL;
use crate::app::Message;
use iced::{
    Rectangle, Task, Vector,
    advanced::widget::{
        Id, Operation, operate,
        operation::{Outcome, Scrollable, scrollable},
    },
};

pub(crate) const PROXY_SECTION: &str = "radiance.proxy.section";
pub(super) const PROXY_APPLY: &str = "radiance.proxy.apply";

pub(crate) fn reveal_proxy(target: &'static str) -> Task<Message> {
    operate(RevealForm::new(target))
}

pub(crate) fn reveal_form(target: &'static str) -> Task<Message> {
    operate(RevealForm {
        keep_visible: true,
        ..RevealForm::new(target)
    })
}

pub(crate) fn reveal_proxy_apply() -> Task<Message> {
    operate(RevealForm::apply_button())
}

pub(super) struct RevealForm {
    pane: Id,
    target: Id,
    viewport: Option<(Rectangle, f32)>,
    keep_visible: bool,
    form: Option<Rectangle>,
}

impl RevealForm {
    pub(super) fn new(target: &'static str) -> Self {
        Self {
            pane: Id::new(OPTIONS_SCROLL),
            target: Id::new(target),
            viewport: None,
            keep_visible: false,
            form: None,
        }
    }
    pub(super) fn apply_button() -> Self {
        Self {
            keep_visible: true,
            ..Self::new(PROXY_APPLY)
        }
    }
}

impl<T: 'static> Operation<T> for RevealForm {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<T>)) {
        visit(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        if id == Some(&self.pane) {
            self.viewport = Some((bounds, translation.y));
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.form = Some(bounds);
        }
    }

    fn finish(&self) -> Outcome<T> {
        const GAP: f32 = 8.0;
        let (Some((viewport, current)), Some(form)) = (self.viewport, self.form) else {
            return Outcome::None;
        };
        // Widget operations see the content's unscrolled coordinates.
        let top = form.y - viewport.y;
        let bottom = top + form.height;
        let offset =
            if !self.keep_visible || top < current || form.height + 2.0 * GAP > viewport.height {
                (top - GAP).max(0.0)
            } else if bottom > current + viewport.height {
                (bottom - viewport.height + GAP).max(0.0)
            } else {
                return Outcome::None;
            };
        Outcome::Chain(Box::new(scrollable::scroll_to(
            self.pane.clone(),
            scrollable::AbsoluteOffset {
                x: None,
                y: Some(offset),
            },
        )))
    }
}
