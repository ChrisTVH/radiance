//! Present the disposable browser inside the existing Iced toplevel.
mod divider;
mod frame;
pub(crate) use frame::{DisplayedFrame, Slot, StreamFrame};
mod ime;
mod input;
mod keymap;
mod loading;
mod measurement;
pub(in crate::host) use measurement::MeasureOnly;
mod raw_keyboard;
mod selection;
pub(crate) use selection::Candidate as SelectionCandidate;
mod shortcuts;
pub(in crate::host) use shortcuts::resolve as resolve_shortcut;
mod sliding;
pub(crate) use sliding::{sliding_history, transition_divider};

pub(crate) use divider::{DividerReset, divider, split_width};
use iced::{
    ContentFit, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, clipboard, layout, mouse, renderer,
        widget::{Id, Operation, Tree, operation::Focusable, tree},
    },
    keyboard, window,
};
use radiance_browser::{ShortcutAction, ShortcutSet};
use radiance_desktop::{
    browser_bridge::{BrowserInput, FocusDirection, ImeInput, ImeSpec},
    theme::Colors,
};
use std::time::Instant;

use crate::ui::focus::{FocusArrival, PageFocusWitness, PageTravelStamp};

pub(in crate::host) const PAGE_FOCUS: &str = "radiance-browser-page";

#[derive(Debug, Clone)]
pub(crate) enum SurfaceEvent {
    Viewport {
        size: [u32; 2],
        history_search: Option<(i32, bool)>,
    },
    Input(BrowserInput),
    TraversalInput {
        input: BrowserInput,
        direction: FocusDirection,
    },
    FocusArrival {
        stamp: PageTravelStamp,
        direction: FocusDirection,
    },
    SelectionInput {
        input: BrowserInput,
        candidate: SelectionCandidate,
    },
    Shortcut(ShortcutAction),
    Divider(f32),
    FramePrepared {
        ticket: u64,
        success: bool,
    },
    #[cfg(feature = "browser-gpu")]
    DisplayedFrameLost {
        ticket: u64,
    },
}
pub(crate) fn divider_width(text_scale: f32) -> f32 {
    6.0 / safe_scale(text_scale)
}

fn safe_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

pub(crate) struct FrameView<'a> {
    pub allocation: Option<&'a DisplayedFrame>,
    pub pending: Option<&'a StreamFrame>,
    pub measure: bool,
    pub interactive: bool,
    pub focus_stamp: Option<PageTravelStamp>,
    pub ime_authority: Option<[u64; 3]>,
    pub shortcuts: &'a ShortcutSet,
    pub restore_focus: bool,
    pub revealed_at: Option<Instant>,
    pub loading_label: &'a str,
    pub transition: Option<TransitionView<'a>>,
}

pub(crate) struct TransitionView<'a> {
    pub old: &'a DisplayedFrame,
    pub progress: f32,
    pub old_size: Size,
    pub target_size: Size,
    pub animating: bool,
}

pub(crate) fn view<'a>(
    frame: FrameView<'a>,
    cursor_name: &'a str,
    ime: Option<&'a ImeSpec>,
    text_scale: f32,
    colors: Colors,
    generation: u64,
) -> Element<'a, SurfaceEvent> {
    Element::new(Surface {
        frame,
        cursor_name,
        ime,
        scale: safe_scale(text_scale),
        colors,
        generation,
    })
}
struct Surface<'a> {
    frame: FrameView<'a>,
    cursor_name: &'a str,
    ime: Option<&'a ImeSpec>,
    scale: f32,
    colors: Colors,
    generation: u64,
}
#[derive(Default)]
struct State {
    generation: Option<u64>,
    size: Option<[u32; 2]>,
    reported_frame: Option<u64>,
    focused: bool,
    keyboard_focus: bool,
    arrival: FocusArrival,
    reported_focus: bool,
    ime: ime::Session,
    pointer: Option<[f32; 2]>,
    keys: Vec<u32>,
    outer_modifiers: keyboard::Modifiers,
    raw_keyboard: bool,
    raw_snapshot: Option<iced_runtime::core::keyboard::WaylandKeyboardSnapshot>,
    raw_installed: Option<[u64; 3]>,
    alt_graph_keys: Vec<u32>,
    buttons: Vec<u16>,
    finger: Option<iced::touch::Finger>,
}
impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }
    fn focus(&mut self) {
        self.focused = true;
        self.keyboard_focus = true;
    }
    fn unfocus(&mut self) {
        self.focused = false;
        self.keyboard_focus = false;
        self.arrival.0 = None;
    }
}
impl Widget<SurfaceEvent, Theme, Renderer> for Surface<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, Length::Fill, Size::ZERO))
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.frame.transition.is_none() && self.frame.interactive {
            let id = Id::new(PAGE_FOCUS);
            let state = tree.state.downcast_mut::<State>();
            operation.focusable(Some(&id), layout.bounds(), state);
            if let Some(stamp) = self.frame.focus_stamp {
                operation.custom(
                    Some(&id),
                    layout.bounds(),
                    &mut PageFocusWitness {
                        stamp,
                        focused: state.generation == Some(self.generation) && state.focused,
                    },
                );
                operation.custom(Some(&id), layout.bounds(), &mut state.arrival);
            }
        }
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, SurfaceEvent>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        if state.generation != Some(self.generation) {
            let raw_keyboard = state.raw_keyboard;
            let raw_snapshot = state.raw_snapshot.take();
            *state = State {
                raw_keyboard,
                raw_snapshot,
                generation: Some(self.generation),
                focused: self.frame.restore_focus,
                keyboard_focus: self.frame.restore_focus && state.keyboard_focus,
                ..Default::default()
            };
        }
        if !self.frame.interactive || self.frame.transition.is_some() || !self.frame.measure {
            state.cache_raw_while_hidden(event);
        }
        if !self.frame.measure {
            state.ime.select(None, shell);
            // A covered pane cannot publish geometry. Force a fresh sample
            // the first time the browser becomes visible again.
            state.size = None;
            return;
        }
        // A displayed direct frame is one-shot. A changed device/layout can
        // invalidate it without another native frame being produced. Do not
        // forward input to a pane that can no longer draw that frame.
        #[cfg(feature = "browser-gpu")]
        if let Some(frame) = self.frame.allocation {
            let lost = frame.failed_direct_ticket().or_else(|| {
                matches!(_renderer, iced_renderer::fallback::Renderer::Secondary(_))
                    .then(|| frame.direct_ticket())
                    .flatten()
            });
            if let Some(ticket) = lost {
                state.ime.select(None, shell);
                shell.publish(SurfaceEvent::DisplayedFrameLost { ticket });
                return;
            }
        }
        let size = self
            .frame
            .transition
            .as_ref()
            .map_or(bounds.size(), |t| t.target_size);
        let dimensions =
            [size.width, size.height].map(|v| (v * self.scale).round().clamp(0., 32768.) as u32);
        if !dimensions.contains(&0)
            && (state.size != Some(dimensions)
                || matches!(event, Event::Window(window::Event::Rescaled(_))))
        {
            state.size = Some(dimensions);
            shell.publish(SurfaceEvent::Viewport {
                size: dimensions,
                history_search: None,
            });
        }
        if let Some(pending) = self.frame.pending {
            if pending.is_direct() {
                if pending.needs_prepare() && bounds.intersection(viewport).is_some() {
                    shell.request_redraw();
                }
            } else if let Some(success) = pending.status() {
                let ticket = pending.ticket();
                if state.reported_frame != Some(ticket) {
                    state.reported_frame = Some(ticket);
                    shell.publish(SurfaceEvent::FramePrepared { ticket, success });
                }
            } else if bounds.intersection(viewport).is_some() {
                // The Iced renderer prepares primitives after widget update.
                // One subsequent redraw reports the result to the controller.
                // An entirely clipped pane cannot prepare a frame yet.
                shell.request_redraw();
            }
        }
        if let Some(t) = &self.frame.transition {
            state.ime.select(None, shell);
            if t.animating {
                shell.request_redraw();
            }
            return;
        }
        if !self.frame.interactive {
            state.ime.select(None, shell);
            return;
        }
        if let Some(start) = self.frame.revealed_at
            && loading::opacity(start, Instant::now()) < 1.
        {
            shell.request_redraw();
        }
        state.raw_observe_event(event, shell);
        state.sync_focus(shell);
        if self.frame.focus_stamp.is_none() || !state.focused {
            state.arrival.0 = None;
        } else if state.reported_focus
            && let Some(previous) = state.arrival.0.take()
            && let Some(stamp) = self.frame.focus_stamp
        {
            shell.publish(SurfaceEvent::FocusArrival {
                stamp,
                direction: if previous {
                    FocusDirection::Backward
                } else {
                    FocusDirection::Forward
                },
            });
        }
        let spec = self.ime.filter(|_| state.focused);
        let authority = if matches!(event, Event::Window(window::Event::Unfocused)) {
            None
        } else {
            state
                .scoped_ime_authority()
                .filter(|id| Some(*id) == self.frame.ime_authority)
        };
        state.ime.select(
            spec.filter(|s| !s.secure)
                .map(|s| s.generation)
                .zip(authority),
            shell,
        );
        if state.shortcut(event, self.frame.shortcuts, shell) {
            return;
        }
        if state.ime.update(event, spec, bounds, self.scale, shell) {
            return;
        }
        state.input(
            event, bounds, cursor, *viewport, self.scale, clipboard, shell,
        );
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let Some(clipped) = layout.bounds().intersection(viewport) else {
            return;
        };
        r.fill_quad(
            renderer::Quad {
                bounds: clipped,
                ..Default::default()
            },
            crate::color(self.colors.background),
        );
        if let Some(t) = &self.frame.transition {
            let bounds = layout.bounds();
            let draw = |r: &mut Renderer, image: &DisplayedFrame, size: Size, opacity, cover| {
                // Keep the allocated frame's aspect ratio. Let the base frame
                // grow only when needed to cover the moving page slot (its
                // margins can change at the responsive breakpoint).
                let factor = if cover {
                    (bounds.width / size.width.max(1.))
                        .max(bounds.height / size.height.max(1.))
                        .max(1.)
                } else {
                    1.
                };
                let width = size.width.max(1.) * factor;
                let height = size.height.max(1.) * factor;
                let rect = Rectangle {
                    x: bounds.x + bounds.width - width,
                    y: bounds.y,
                    width,
                    height,
                };
                r.with_layer(clipped, |r| image.draw(r, rect, clipped, opacity));
            };
            r.with_layer(clipped, |r| {
                // Freeze the old surface during resize. Prepare the new
                // rectangle without revealing it before transition begins.
                if let Some(pending) = self.frame.pending
                    && (!t.animating || (pending.is_direct() && pending.needs_prepare()))
                {
                    r.with_layer(clipped, |r| pending.draw(r, bounds, clipped, 1., true));
                }
                let pending = self
                    .frame
                    .pending
                    .filter(|frame| {
                        t.animating && !frame.is_direct() && frame.status() != Some(false)
                    })
                    .map(|f| DisplayedFrame::Stream(f.clone()));
                if let Some(target) = pending
                    .as_ref()
                    .or(self.frame.allocation)
                    .filter(|_| t.animating)
                {
                    let p = t.progress * t.progress * (3. - 2. * t.progress);
                    // Always draw the wider surface first, so no gap is exposed
                    // while the narrower surface is revealed or dissolved.
                    if t.target_size.width >= t.old_size.width {
                        draw(r, target, t.target_size, 1., true);
                        draw(r, t.old, t.old_size, 1. - p, false);
                    } else {
                        draw(r, t.old, t.old_size, 1., true);
                        draw(r, target, t.target_size, p, false);
                    }
                } else {
                    draw(r, t.old, t.old_size, 1., true);
                }
            });
            return;
        }
        let opacity = self
            .frame
            .revealed_at
            .map_or(0., |start| loading::opacity(start, Instant::now()));
        if opacity < 1. || self.frame.allocation.is_none() {
            loading::draw(
                r,
                layout.bounds(),
                clipped,
                self.colors,
                self.frame.loading_label,
            );
        }
        if let Some(pending) = self
            .frame
            .pending
            .filter(|p| p.is_direct() && p.needs_prepare())
        {
            let bounds = layout.bounds();
            pending.draw(r, bounds, clipped, opacity, true);
        }
        let pending = self
            .frame
            .pending
            .filter(|frame| !frame.is_direct() && frame.status() != Some(false))
            .map(|frame| DisplayedFrame::Stream(frame.clone()));
        if let Some(frame) = pending.as_ref().or(self.frame.allocation) {
            let bounds = layout.bounds();
            let size = frame.size();
            let fit = ContentFit::Contain.fit(
                Size::new(size.width as f32, size.height as f32),
                bounds.size(),
            );
            let rect = Rectangle {
                x: bounds.center_x() - fit.width / 2.,
                y: bounds.center_y() - fit.height / 2.,
                width: fit.width,
                height: fit.height,
            };
            r.with_layer(clipped, |r| frame.draw(r, rect, clipped, opacity));
        }
        let state = tree.state.downcast_ref::<State>();
        if self.frame.interactive && state.focused && state.keyboard_focus {
            r.with_layer(clipped, |r| {
                r.fill_quad(
                    renderer::Quad {
                        bounds: layout.bounds(),
                        border: crate::ui::style::control_border(crate::color(self.colors.bar), 1.),
                        snap: true,
                        ..renderer::Quad::default()
                    },
                    iced::Color::TRANSPARENT,
                );
            });
        }
    }
    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) || !cursor.is_over(*viewport) {
            return mouse::Interaction::None;
        }
        use mouse::Interaction::*;
        if !self.frame.interactive || self.frame.transition.is_some() {
            return Wait;
        }
        match self.cursor_name {
            "none" => Hidden,
            "text" | "vertical-text" | "xterm" => Text,
            "pointer" | "hand2" => Pointer,
            "crosshair" => Crosshair,
            "grab" | "openhand" => Grab,
            "grabbing" | "closedhand" => Grabbing,
            "move" | "fleur" => Move,
            "ew-resize" | "e-resize" | "w-resize" | "sb_h_double_arrow" => ResizingHorizontally,
            "col-resize" => ResizingColumn,
            "ns-resize" | "n-resize" | "s-resize" | "sb_v_double_arrow" => ResizingVertically,
            "row-resize" => ResizingRow,
            "ne-resize" | "sw-resize" | "nesw-resize" => ResizingDiagonallyUp,
            "nw-resize" | "se-resize" | "nwse-resize" => ResizingDiagonallyDown,
            "wait" | "watch" => Wait,
            "progress" => Progress,
            "help" => Help,
            "copy" => Copy,
            "alias" => Alias,
            "not-allowed" => NotAllowed,
            "no-drop" => NoDrop,
            "context-menu" => ContextMenu,
            "all-scroll" => AllScroll,
            "cell" => Cell,
            "zoom-in" => ZoomIn,
            "zoom-out" => ZoomOut,
            _ => Idle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Color, Font, Pixels,
        advanced::{Renderer as _, renderer::Headless},
        futures::FutureExt,
    };

    #[test]
    fn page_draws_a_focus_outline_only_for_keyboard_or_assistive_focus() {
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .unwrap();
        let shortcuts = ShortcutSet::default();
        let mut element = view(
            FrameView {
                allocation: None,
                pending: None,
                measure: true,
                interactive: true,
                focus_stamp: None,
                ime_authority: None,
                shortcuts: &shortcuts,
                restore_focus: false,
                revealed_at: None,
                loading_label: "",
                transition: None,
            },
            "",
            None,
            1.,
            Colors {
                background: [0, 0, 0],
                bar: [255, 0, 0],
                ..*radiance_desktop::theme::Appearance::Dark.colors()
            },
            1,
        );
        let viewport = Rectangle::with_size(Size::new(128., 96.));
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(viewport.size(), viewport.size()),
        );
        let layout = Layout::new(&node);
        let draw = |element: &Element<'_, SurfaceEvent>, renderer: &mut Renderer, tree: &Tree| {
            renderer.reset(viewport);
            element.as_widget().draw(
                tree,
                renderer,
                &Theme::Dark,
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                layout,
                mouse::Cursor::Unavailable,
                &viewport,
            );
            renderer.screenshot(Size::new(128u32, 96u32), 1., Color::TRANSPARENT)
        };
        let idle = draw(&element, &mut renderer, &tree);
        tree.state.downcast_mut::<State>().focus();
        let keyboard = draw(&element, &mut renderer, &tree);
        assert!(
            keyboard
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 200 && p[1] < 50)
        );
        assert_ne!(idle, keyboard);

        let mut events = Vec::new();
        element.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            layout,
            mouse::Cursor::Available(Point::new(64., 48.)),
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut events),
            &viewport,
        );
        assert!(tree.state.downcast_ref::<State>().is_focused());
        assert_eq!(draw(&element, &mut renderer, &tree), idle);
    }
}
