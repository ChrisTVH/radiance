//! Covered content may be measured without exporting its input or semantics.
use iced::{
    Rectangle,
    advanced::widget::{Id, Operation, operation::TextInput},
};

pub(in crate::host) struct MeasureOnly<'a>(pub &'a mut dyn Operation);

impl Operation for MeasureOnly<'_> {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        self.0
            .traverse(&mut |operation| visit(&mut MeasureOnly(operation)));
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.0.container(id, bounds);
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn TextInput) {
        self.0.text_input(id, bounds, &mut HiddenField);
    }
}

/// The history layout probe needs only the editor rectangle, not its text or
/// editing operations. Do not pass the hidden editor's mutable state through.
struct HiddenField;

impl TextInput for HiddenField {
    fn text(&self) -> &str {
        ""
    }
    fn move_cursor_to_front(&mut self) {}
    fn move_cursor_to_end(&mut self) {}
    fn move_cursor_to(&mut self, _: usize) {}
    fn select_all(&mut self) {}
    fn select_range(&mut self, _: usize, _: usize) {}
}
