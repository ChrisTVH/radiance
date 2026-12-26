//! The line is thinner than its target. Dimensions passed by Iced are in
//! viewport units; the minimum usable pane width is an OS logical dimension.
use super::*;
use crate::ui::{
    focus::ControlFocus,
    interaction::{Activation, Role, Semantic},
};
use iced::advanced::Renderer as _;

const HISTORY_MIN_WIDTH: f32 = 408.;
const BROWSER_COMPACT_MIN_WIDTH: f32 = 220.;
const BROWSER_MIN_WIDTH: f32 = 670.;
const BROWSER_COMPACT_FRACTION: f32 = 0.35;
const KEY_STEP: f32 = 16.;
const DIVIDER_FOCUS: &str = "browser.divider";

pub(crate) fn split_width(total: f32, ratio: f32, text_scale: f32) -> f32 {
    if !total.is_finite() || total <= 0.0 {
        return 0.;
    }
    let scale = safe_scale(text_scale);
    let usable = (total - divider_width(scale)).max(0.);
    let ratio = if ratio.is_finite() {
        ratio.clamp(0., 1.)
    } else {
        0.5
    };
    let left = HISTORY_MIN_WIDTH / scale;
    // Keep the regular navigation chrome at its reference minimum on
    // wide windows. On smaller windows retain room to adjust both panes,
    // without forcing the default centered split into an asymmetrical one.
    let right = (usable * BROWSER_COMPACT_FRACTION)
        .clamp(BROWSER_COMPACT_MIN_WIDTH / scale, BROWSER_MIN_WIDTH / scale);
    if usable < left + right {
        // Keep both panes usable if the monitor cannot accommodate both minima.
        return usable * (left / (left + right));
    }
    (usable * ratio).clamp(left, usable - right)
}

/// Restrict exported activation to resetting this exact surface's divider.
#[derive(Clone, Copy)]
pub(crate) struct DividerReset {
    pub epoch: u64,
}

pub(crate) fn divider<'a>(
    available_width: f32,
    ratio: f32,
    text_scale: f32,
    colors: Colors,
    label: &str,
    enabled: bool,
    epoch: u64,
) -> Element<'a, SurfaceEvent> {
    Element::new(Divider {
        total: available_width,
        ratio,
        scale: safe_scale(text_scale),
        colors,
        label: label.to_owned(),
        enabled,
        epoch,
    })
}

fn key_step_ratio(total: f32, ratio: f32, scale: f32, right: bool) -> Option<f32> {
    let scale = safe_scale(scale);
    let usable = total - divider_width(scale);
    if !usable.is_finite() || usable <= 0. {
        return None;
    }
    let current = split_width(total, ratio, scale);
    let delta = (if right { KEY_STEP } else { -KEY_STEP }) / scale;
    let next = split_width(total, (current + delta) / usable, scale);
    ((next - current).abs() > 0.001).then_some(next / usable)
}

struct Divider {
    total: f32,
    ratio: f32,
    scale: f32,
    colors: Colors,
    label: String,
    enabled: bool,
    epoch: u64,
}

impl Divider {
    fn adjustable(&self) -> bool {
        self.enabled
            && split_width(self.total, 1., self.scale) - split_width(self.total, 0., self.scale)
                > 0.001
    }
}

#[derive(Default)]
struct Gesture {
    grab_offset: Option<f32>,
    last: Option<mouse::Click>,
    focus: ControlFocus,
}

impl Focusable for Gesture {
    fn is_focused(&self) -> bool {
        self.focus.is_focused()
    }

    fn focus(&mut self) {
        self.focus.focus();
    }

    fn unfocus(&mut self) {
        self.focus.unfocus();
    }
}

impl Widget<SurfaceEvent, Theme, Renderer> for Divider {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(divider_width(self.scale)), Length::Fill)
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(self.size().width, Length::Fill, Size::ZERO))
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Gesture>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Gesture::default())
    }
    fn diff(&self, tree: &mut Tree) {
        if !self.adjustable() {
            *tree.state.downcast_mut::<Gesture>() = Gesture::default();
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let bounds = layout.bounds();
        let id = Id::new(DIVIDER_FOCUS);
        let state = tree.state.downcast_mut::<Gesture>();
        let adjustable = self.adjustable();
        if adjustable {
            operation.focusable(Some(&id), bounds, state);
        }
        let mut semantic = Semantic::new(id.clone(), Role::Splitter, self.label.clone());
        semantic.disabled = !adjustable;
        semantic.focused = adjustable && state.is_focused();
        operation.custom(Some(&id), bounds, &mut semantic);
        if adjustable {
            operation.custom(
                Some(&id),
                bounds,
                &mut Activation(DividerReset { epoch: self.epoch }),
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, SurfaceEvent>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<Gesture>();
        let bounds = layout.bounds();
        let adjustable = self.adjustable();
        if state.focus.hide_on_pointer(event) {
            shell.request_redraw();
        }
        let pointer = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => cursor.position(),
            Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => Some(*position),
            _ => None,
        };
        if let Some(position) = pointer {
            let focused = adjustable
                && !shell.is_event_captured()
                && bounds.contains(position)
                && viewport.contains(position);
            if state.focus.pointer(focused) {
                shell.request_redraw();
            }
        }
        if !adjustable {
            *state = Gesture::default();
            return;
        }
        if !shell.is_event_captured()
            && state.is_focused()
            && viewport.intersects(&bounds)
            && let Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key),
                repeat,
                modifiers,
                ..
            }) = event
            && modifiers.is_empty()
        {
            use keyboard::key::Named;
            let ratio = match key {
                Named::ArrowLeft => key_step_ratio(self.total, self.ratio, self.scale, false),
                Named::ArrowRight => key_step_ratio(self.total, self.ratio, self.scale, true),
                Named::Home | Named::Enter | Named::Space if !*repeat => Some(0.5),
                Named::Home | Named::Enter | Named::Space => None,
                _ => {
                    return;
                }
            };
            if state.focus.keyboard() {
                shell.request_redraw();
            }
            if let Some(ratio) = ratio {
                shell.publish(SurfaceEvent::Divider(ratio));
            }
            shell.capture_event();
            return;
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if !shell.is_event_captured() && cursor.is_over(bounds) =>
            {
                let Some(p) = cursor.position() else { return };
                let click = mouse::Click::new(p, mouse::Button::Left, state.last);
                state.last = Some(click);
                if click.kind() == mouse::click::Kind::Double {
                    shell.publish(SurfaceEvent::Divider(0.5));
                    state.grab_offset = None;
                } else {
                    state.grab_offset = Some(p.x - bounds.x);
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.grab_offset.is_some() => {
                let x = position.x - state.grab_offset.unwrap_or_default();
                let usable = self.total - divider_width(self.scale);
                if usable > 0. {
                    let clamped = split_width(self.total, x / usable, self.scale);
                    shell.publish(SurfaceEvent::Divider(clamped / usable));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.grab_offset.take().is_some() =>
            {
                shell.capture_event()
            }
            Event::Window(window::Event::Unfocused) => {
                state.grab_offset = None;
                state.last = None;
            }
            _ => {}
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let b = layout.bounds();
        let focused = self.adjustable() && tree.state.downcast_ref::<Gesture>().focus.visible();
        let width = (if focused { 2. } else { 1. }) / self.scale;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: b.center_x() - width / 2.,
                    y: b.y,
                    width,
                    height: b.height,
                },
                snap: true,
                ..Default::default()
            },
            crate::color(if focused {
                self.colors.bar
            } else {
                self.colors.rule
            }),
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if self.adjustable()
            && (tree.state.downcast_ref::<Gesture>().grab_offset.is_some()
                || cursor.is_over(layout.bounds()))
        {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_steps_follow_native_limits_and_scale() {
        for scale in [0.75, 1., 1.25, 2.] {
            let total = 1920. / scale;
            let current = split_width(total, 0.5, scale);
            let left = key_step_ratio(total, 0.5, scale, false).unwrap();
            let right = key_step_ratio(total, 0.5, scale, true).unwrap();
            assert!(((current - split_width(total, left, scale)) * scale - KEY_STEP).abs() < 0.001);
            assert!(
                ((split_width(total, right, scale) - current) * scale - KEY_STEP).abs() < 0.001
            );
            assert!(key_step_ratio(total, 0., scale, false).is_none());
            assert!(key_step_ratio(total, 1., scale, true).is_none());
        }
        assert!(key_step_ratio(200., 0.5, 1., true).is_none());
        assert!(key_step_ratio(f32::NAN, 0.5, 1., true).is_none());
    }

    #[test]
    fn focused_divider_exposes_reset_and_keyboard_adjustment_only_when_enabled() {
        use iced::{
            Font, Pixels,
            advanced::{renderer::Headless, widget::operation},
            futures::FutureExt,
            keyboard::{
                Key, Location, Modifiers,
                key::{Named, NativeCode, Physical},
            },
        };
        use radiance_desktop::theme::Appearance;

        #[derive(Default)]
        struct Inspect {
            metadata: Option<Semantic>,
            reset: Option<DividerReset>,
            focusable: bool,
        }
        impl Operation for Inspect {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }
            fn focusable(&mut self, id: Option<&Id>, _: Rectangle, _: &mut dyn Focusable) {
                self.focusable = id == Some(&Id::new(DIVIDER_FOCUS));
            }
            fn custom(&mut self, id: Option<&Id>, _: Rectangle, value: &mut dyn std::any::Any) {
                assert_eq!(id, Some(&Id::new(DIVIDER_FOCUS)));
                if let Some(semantic) = value.downcast_ref::<Semantic>() {
                    self.metadata = Some(semantic.clone());
                }
                if let Some(reset) = value.downcast_ref::<Activation<DividerReset>>() {
                    self.reset = Some(reset.0);
                }
            }
        }

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("software renderer");
        let colors = *Appearance::Dark.colors();
        let viewport = Rectangle::with_size(Size::new(1920., 600.));
        let limits = layout::Limits::new(Size::ZERO, viewport.size());
        let mut element = divider(1920., 0.5, 1., colors, "Public divider", true, 17);
        let mut tree = Tree::new(element.as_widget());
        let node = element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let layout = Layout::new(&node);
        let mut focus = operation::focusable::focus::<()>(Id::new(DIVIDER_FOCUS));
        element
            .as_widget_mut()
            .operate(&mut tree, layout, &renderer, &mut focus);
        let mut inspect = Inspect::default();
        element
            .as_widget_mut()
            .operate(&mut tree, layout, &renderer, &mut inspect);
        assert!(inspect.focusable);
        let metadata = inspect.metadata.unwrap();
        assert_eq!(metadata.role, Role::Splitter);
        assert!(metadata.focused && !metadata.disabled);
        assert_eq!(inspect.reset.unwrap().epoch, 17);

        let mut messages = vec![];
        let mut clipboard = iced::advanced::clipboard::Null;
        for named in [Named::ArrowRight, Named::Home] {
            let event = Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(named),
                modified_key: Key::Named(named),
                physical_key: Physical::Unidentified(NativeCode::Unidentified),
                location: Location::Standard,
                text: None,
                modifiers: Modifiers::empty(),
                repeat: false,
                wayland_keyboard: None,
            });
            let mut shell = Shell::new(&mut messages);
            element.as_widget_mut().update(
                &mut tree,
                &event,
                layout,
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard,
                &mut shell,
                &viewport,
            );
            assert!(shell.is_event_captured());
        }
        assert!(matches!(
            messages.as_slice(),
            [SurfaceEvent::Divider(right), SurfaceEvent::Divider(reset)]
                if *right > 0.5 && *reset == 0.5
        ));

        element = divider(1920., 0.5, 1., colors, "Public divider", false, 17);
        tree.diff(element.as_widget());
        let node = element
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let mut inspect = Inspect::default();
        element
            .as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut inspect);
        assert!(!inspect.focusable);
        assert!(inspect.metadata.unwrap().disabled);
        assert!(inspect.reset.is_none());
    }

    #[test]
    fn divider_stays_centered_and_respects_limits_in_system_units() {
        assert_eq!(split_width(1110., 0.5, 1.), 552.);
        assert_eq!(split_width(1110., -2., 1.), 408.);
        assert_eq!(split_width(555., -2., 2.) * 2., 408.);
        assert!((split_width(1110., 2., 1.) - 717.6).abs() < 0.001);
        assert_eq!(split_width(1920., 2., 1.).round(), 1244.);
        assert_eq!(split_width(2560., 2., 1.), 1884.);
        assert_eq!(split_width(1280., 2., 2.) * 2., 1884.);
        assert_eq!(split_width(1110., f32::NAN, 1.), 552.);
        for scale in [0.75, 1., 1.25, 1.5, 2.] {
            for width in [0., 1., 5., 300., 600., 800., 1112., 1920., 2560.] {
                let total = width / scale;
                let usable = (total - divider_width(scale)).max(0.);
                let min = split_width(total, 0., scale);
                let max = split_width(total, 1., scale);
                let center = split_width(total, 0.5, scale);
                assert!(0. <= min && min <= center && center <= max && max <= usable);
                if width >= 800. {
                    assert!((min * scale - HISTORY_MIN_WIDTH).abs() < 0.01);
                    let right = (usable * BROWSER_COMPACT_FRACTION)
                        .clamp(BROWSER_COMPACT_MIN_WIDTH / scale, BROWSER_MIN_WIDTH / scale);
                    assert!((usable - max - right).abs() < 0.001);
                }
                if width >= 1112. {
                    assert!((center - usable / 2.).abs() < 0.001);
                }
            }
        }
    }
}
