//! Read explicitly annotated controls from the current Iced layout.
//! Widget text and text-input contents are deliberately never inspected.
use crate::ui::interaction::{Role, Semantic, SemanticCover};
use iced::widget::pick_list::AccessibilityState;
use iced::{
    Rectangle, Vector,
    advanced::widget::{
        Id, Operation,
        operation::{Focusable, Outcome, Scrollable},
    },
};
use radiance_platform::accessibility as native;
use std::{
    any::Any,
    collections::{HashMap, HashSet},
};

pub(super) const ROOT: &str = "radiance-accessible-window";

#[derive(Clone, Copy)]
pub(super) struct RootStamp(pub u64);
const MAX_NODES: usize = 16_384;

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub semantic: Semantic,
    pub bounds: Rectangle,
    pub focusable: bool,
    pub activation: bool,
}

impl Entry {
    pub fn equivalent(&self, other: &Self) -> bool {
        let a = &self.semantic;
        let b = &other.semantic;
        a.id == b.id
            && a.role == b.role
            && a.name == b.name
            && a.parent == b.parent
            && a.disabled == b.disabled
            && a.selected == b.selected
            && a.checked == b.checked
            && a.expanded == b.expanded
            && a.public_value == b.public_value
            && self.focusable == other.focusable
            && self.activation == other.activation
    }

    pub fn node(&self, id: u64, parent: u64, scale: f64) -> native::Node {
        let s = &self.semantic;
        let role = match s.role {
            Role::Button => native::Role::Button,
            Role::CheckBox => native::Role::CheckBox,
            Role::RadioButton => native::Role::RadioButton,
            Role::Tab => native::Role::Tab,
            Role::TabList => native::Role::TabList,
            Role::Region => native::Role::Pane,
            Role::Menu => native::Role::Menu,
            Role::MenuItem => native::Role::MenuItem,
            Role::StaticText => native::Role::Label,
            Role::TextInput => native::Role::TextInput,
            Role::PasswordInput => native::Role::PasswordInput,
            Role::SearchInput => native::Role::SearchInput,
            Role::ComboBox => native::Role::ComboBox,
            Role::Row => native::Role::Row,
            Role::Table => native::Role::Table,
            Role::ColumnHeader => native::Role::ColumnHeader,
            Role::ListBox => native::Role::ListBox,
            Role::ListBoxOption => native::Role::ListBoxOption,
            Role::Dialog => native::Role::Dialog,
            Role::ProgressBar => native::Role::ProgressIndicator,
            Role::Splitter => native::Role::Splitter,
        };
        let mut node =
            native::Node::new(id, parent, role, s.name.clone(), bounds(self.bounds, scale));
        node.disabled = s.disabled;
        node.modal = s.role == Role::Dialog;
        node.selected = s.selected;
        node.toggled = s.checked;
        node.expanded = s.expanded;
        if s.role == Role::ComboBox {
            node.value = s.public_value.clone();
            // AT-SPI exposes textual descriptions; its Value interface is numeric.
            node.description = s.public_value.clone();
        }
        if let Some(value) = s.numeric_percent {
            node.numeric = Some(native::NumericValue {
                value,
                min: 0.,
                max: 100.,
                step: None,
            });
        }
        if !node.disabled {
            if self.focusable {
                node.actions.push(native::Action::Focus);
            }
            if self.activation {
                node.actions.push(native::Action::Activate);
            }
        }
        node
    }
}

pub(super) fn bounds(rect: Rectangle, scale: f64) -> native::Bounds {
    native::Bounds {
        x: f64::from(rect.x) * scale,
        y: f64::from(rect.y) * scale,
        width: f64::from(rect.width) * scale,
        height: f64::from(rect.height) * scale,
    }
}

#[derive(Clone)]
pub(crate) struct Scan<M> {
    pub root: Option<Rectangle>,
    pub root_epoch: Option<u64>,
    pub entries: Vec<Entry>,
    pub action: Option<M>,
    pub valid: bool,
}

pub(super) struct Collect<M> {
    result: Scan<M>,
    target: Option<Id>,
    action: fn(&mut dyn Any) -> Option<M>,
    focus: HashSet<Id>,
    focused: HashSet<Id>,
    active: HashSet<Id>,
    combos: HashMap<Id, AccessibilityState>,
    ids: HashSet<Id>,
    clip: Option<Rectangle>,
    translation: Vector,
    scroll: Option<(Rectangle, Vector)>,
    parent: Option<Id>,
    pending_parent: Option<Id>,
}
impl<M> Collect<M> {
    pub fn new(target: Option<Id>, action: fn(&mut dyn Any) -> Option<M>) -> Self {
        Self {
            result: Scan {
                root: None,
                root_epoch: None,
                entries: vec![],
                action: None,
                valid: true,
            },
            target,
            action,
            focus: HashSet::new(),
            focused: HashSet::new(),
            active: HashSet::new(),
            combos: HashMap::new(),
            ids: HashSet::new(),
            clip: None,
            translation: Vector::ZERO,
            scroll: None,
            parent: None,
            pending_parent: None,
        }
    }

    fn clipped(&self, mut rect: Rectangle) -> Option<Rectangle> {
        rect.x -= self.translation.x;
        rect.y -= self.translation.y;
        self.clip?
            .intersection(&rect)
            .filter(|b| b.width > 0. && b.height > 0.)
    }
}

impl<M: Clone + Send + 'static> Operation<Scan<M>> for Collect<M> {
    fn container(&mut self, id: Option<&Id>, rect: Rectangle) {
        if id == Some(&Id::new(ROOT)) {
            if self.result.root.is_some() {
                self.result.valid = false;
            }
            self.result.root = Some(rect);
            self.clip = Some(rect);
        }
    }
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<Scan<M>>)) {
        let previous = (self.clip, self.translation, self.parent.clone());
        if let Some(parent) = self.pending_parent.take() {
            self.parent = Some(parent);
        }
        if let Some((rect, translation)) = self.scroll.take() {
            self.clip = self.clipped(rect);
            self.translation += translation;
        }
        visit(self);
        (self.clip, self.translation, self.parent) = previous;
    }
    fn scrollable(
        &mut self,
        _: Option<&Id>,
        rect: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.scroll = Some((rect, translation));
    }
    fn focusable(&mut self, id: Option<&Id>, rect: Rectangle, state: &mut dyn Focusable) {
        if let Some(id) = id.filter(|_| self.clipped(rect).is_some()) {
            self.focus.insert(id.clone());
            if state.is_focused() {
                self.focused.insert(id.clone());
            }
        }
    }
    fn custom(&mut self, id: Option<&Id>, rect: Rectangle, state: &mut dyn Any) {
        if let Some(stamp) = state.downcast_ref::<RootStamp>() {
            if id != Some(&Id::new(ROOT)) || self.result.root_epoch.replace(stamp.0).is_some() {
                self.result.valid = false;
            }
            return;
        }
        if state.is::<SemanticCover>() {
            // The overlay's popup may remain visible independently of its
            // owner's clipped bounds. Retire background authority until the
            // live owner stops reporting the cover.
            self.result.valid = false;
            return;
        }
        // An expanded menu covers the underlying actions even when its
        // anchor is scrolled out of a visible rect. Do not ignore its live
        // state merely because the associated control will be clipped.
        if let Some(combo) = state.downcast_ref::<AccessibilityState>() {
            match id {
                Some(id) if self.combos.insert(id.clone(), *combo).is_none() => {}
                _ => self.result.valid = false,
            }
            return;
        }
        let (Some(id), Some(rect)) = (id, self.clipped(rect)) else {
            return;
        };
        if let Some(semantic) = state.downcast_ref::<Semantic>() {
            if &semantic.id != id
                || !self.ids.insert(id.clone())
                || self.result.entries.len() >= MAX_NODES
            {
                self.result.valid = false;
                return;
            }
            let mut semantic = semantic.clone();
            if semantic.parent.is_none() {
                semantic.parent = self.parent.clone();
            }
            if semantic.role == Role::Dialog {
                self.pending_parent = Some(id.clone());
            }
            self.result.entries.push(Entry {
                semantic,
                bounds: rect,
                focusable: false,
                activation: false,
            });
        } else if let Some(action) = (self.action)(state) {
            self.active.insert(id.clone());
            if self.target.as_ref() == Some(id) {
                // More than one activation for an ID is ambiguous.
                if self.result.action.is_some() {
                    self.result.valid = false;
                }
                self.result.action = Some(action);
            }
        }
    }
    fn finish(&self) -> Outcome<Scan<M>> {
        let mut result = self.result.clone();
        for item in &mut result.entries {
            let id = &item.semantic.id;
            item.focusable = self.focus.contains(id);
            item.semantic.focused = self.focused.contains(id);
            item.activation = self.active.contains(id);
            if item.semantic.disabled {
                item.focusable = false;
                item.semantic.focused = false;
                item.activation = false;
            }
        }
        for item in &mut result.entries {
            if item.semantic.role == Role::ComboBox {
                if let Some(state) = self.combos.get(&item.semantic.id) {
                    item.semantic.expanded = Some(state.expanded);
                    item.semantic.disabled |= state.disabled;
                    if item.semantic.disabled {
                        item.focusable = false;
                        item.semantic.focused = false;
                        item.activation = false;
                    }
                } else {
                    // Never claim a generated combo if its live state has
                    // not been confirmed by the patched widget.
                    result.valid = false;
                }
            }
        }
        let mut expanded = self.combos.iter().filter(|(_, state)| state.expanded);
        if let Some((id, state)) = expanded.next() {
            result.action = None;
            if state.disabled || expanded.next().is_some() {
                result.valid = false;
            }
            let mut scope = HashSet::new();
            let mut current = Some(id.clone());
            for _ in 0..64 {
                let Some(owner) = current.take() else {
                    break;
                };
                if !scope.insert(owner.clone()) {
                    result.valid = false;
                    break;
                }
                let Some(entry) = result
                    .entries
                    .iter()
                    .find(|entry| entry.semantic.id == owner)
                else {
                    result.valid = false;
                    break;
                };
                if owner == *id && entry.semantic.role != Role::ComboBox {
                    result.valid = false;
                }
                current = entry.semantic.parent.clone();
            }
            if current.is_some() {
                result.valid = false;
            }
            // Until the actual overlay options are represented as accessible
            // nodes, preserve only the expanded combo and its structural
            // ancestors. No stale activation can escape the popup.
            result
                .entries
                .retain(|entry| scope.contains(&entry.semantic.id));
            for entry in &mut result.entries {
                entry.activation = false;
                if &entry.semantic.id != id {
                    entry.focusable = false;
                    entry.semantic.focused = false;
                }
            }
        }
        // If a relationship points into an occluded or absent subtree, do not
        // publish that child as a misleading stand-alone node.
        let parents: HashMap<_, _> = result
            .entries
            .iter()
            .map(|entry| (entry.semantic.id.clone(), entry.semantic.parent.clone()))
            .collect();
        result.entries.retain(|entry| {
            let mut parent = entry.semantic.parent.as_ref();
            for _ in 0..64 {
                match parent {
                    None => return true,
                    Some(id) => match parents.get(id) {
                        Some(next) => parent = next.as_ref(),
                        None => return false,
                    },
                }
            }
            false
        });
        Outcome::Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, RelativeOffset};

    #[derive(Default)]
    struct Scroll;
    impl Scrollable for Scroll {
        fn snap_to(&mut self, _: RelativeOffset<Option<f32>>) {}
        fn scroll_to(&mut self, _: AbsoluteOffset<Option<f32>>) {}
        fn scroll_by(&mut self, _: AbsoluteOffset, _: Rectangle, _: Rectangle) {}
    }

    struct Focus(bool);
    impl Focusable for Focus {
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

    fn action(state: &mut dyn Any) -> Option<u32> {
        state
            .downcast_ref::<crate::ui::interaction::Activation<u32>>()
            .map(|a| a.0)
    }

    #[test]
    fn collection_uses_current_layout_clipping_and_actual_focus() {
        let id = Id::new("field");
        let mut collector = Collect::new(Some(id.clone()), action);
        let root = rect(0., 0., 300., 200.);
        collector.container(Some(&Id::new(ROOT)), root);
        collector.scrollable(
            None,
            rect(10., 10., 120., 80.),
            root,
            Vector::new(0., 100.),
            &mut Scroll,
        );
        collector.traverse(&mut |op| {
            let original = rect(10., 175., 100., 40.);
            op.focusable(Some(&id), original, &mut Focus(true));
            op.custom(
                Some(&id),
                original,
                &mut Semantic::new(id.clone(), Role::Button, "Public label"),
            );
            op.custom(
                Some(&id),
                original,
                &mut crate::ui::interaction::Activation(7_u32),
            );
            let hidden = Id::new("hidden");
            op.custom(
                Some(&hidden),
                rect(10., 0., 100., 20.),
                &mut Semantic::new(hidden.clone(), Role::Button, "Hidden"),
            );
        });
        let Outcome::Some(scan) = collector.finish() else {
            panic!("expected scan")
        };
        assert!(scan.valid);
        assert_eq!(scan.entries.len(), 1);
        let visible = &scan.entries[0];
        assert_eq!(visible.bounds, rect(10., 75., 100., 15.));
        assert!(visible.focusable && visible.semantic.focused && visible.activation);
        assert_eq!(scan.action, Some(7));
        assert_eq!(
            visible.node(1, 0, 2.).bounds,
            native::Bounds {
                x: 20.,
                y: 150.,
                width: 200.,
                height: 30.
            }
        );
    }

    #[test]
    fn live_root_stamp_cannot_be_ambiguous() {
        let mut collector = Collect::new(None, action);
        let root = rect(0., 0., 300., 200.);
        collector.container(Some(&Id::new(ROOT)), root);
        collector.custom(Some(&Id::new(ROOT)), root, &mut RootStamp(7));
        let Outcome::Some(scan) = collector.finish() else {
            panic!("expected scan")
        };
        assert!(scan.valid);
        assert_eq!(scan.root_epoch, Some(7));
        collector.custom(Some(&Id::new(ROOT)), root, &mut RootStamp(8));
        let Outcome::Some(duplicate) = collector.finish() else {
            panic!("expected scan")
        };
        assert!(!duplicate.valid);
    }

    #[test]
    fn private_text_overlay_retires_underlying_routes() {
        let root = rect(0., 0., 300., 200.);
        // A visible overlay remains authoritative even if a resize or scroll
        // clips the input that owns it.
        for owner in [root, rect(400., 0., 30., 20.)] {
            let mut collector = Collect::new(None, action);
            collector.container(Some(&Id::new(ROOT)), root);
            collector.custom(None, owner, &mut SemanticCover);
            let Outcome::Some(scan) = collector.finish() else {
                panic!("expected scan")
            };
            assert!(!scan.valid);
        }
    }

    #[test]
    fn action_identity_changes_when_a_control_is_repurposed() {
        let entry = Entry {
            semantic: Semantic::new("action", Role::Button, "Cancel"),
            bounds: rect(0., 0., 20., 20.),
            focusable: true,
            activation: true,
        };
        let mut moved = entry.clone();
        moved.bounds.x = 10.;
        moved.semantic.focused = true;
        assert!(entry.equivalent(&moved));
        moved.semantic.name = String::from("Delete");
        assert!(!entry.equivalent(&moved));
        moved = entry.clone();
        moved.semantic.disabled = true;
        assert!(!entry.equivalent(&moved));
    }

    #[test]
    fn duplicate_ids_and_unavailable_parents_never_authorize_an_action() {
        let mut collector = Collect::new(None, action);
        let root = rect(0., 0., 300., 200.);
        collector.container(Some(&Id::new(ROOT)), root);
        let id = Id::new("child");
        collector.custom(
            Some(&id),
            root,
            &mut Semantic::new(id.clone(), Role::Tab, "Child").parent("not-mounted"),
        );
        collector.custom(
            Some(&id),
            root,
            &mut Semantic::new(id.clone(), Role::Tab, "Other"),
        );
        let Outcome::Some(scan) = collector.finish() else {
            panic!("expected scan")
        };
        assert!(!scan.valid);
        assert!(scan.entries.is_empty());
    }
}

#[cfg(test)]
mod combo_tests {
    use super::*;
    use iced::{
        Element, Event, Font, Pixels, Renderer, Size,
        advanced::{
            Layout, Shell, clipboard, layout, mouse,
            renderer::Headless,
            widget::{Tree, operation::focusable},
        },
        futures::FutureExt,
        keyboard::{
            self, Key,
            key::{Code, Named, Physical},
        },
        widget::pick_list,
    };

    fn action(state: &mut dyn Any) -> Option<u32> {
        state
            .downcast_ref::<crate::ui::interaction::Activation<u32>>()
            .map(|a| a.0)
    }

    #[test]
    fn expanded_combo_revokes_background_actions_but_exposes_its_live_state() {
        let id = Id::new("combo");
        let behind = Id::new("behind");
        let mut op = Collect::new(Some(behind.clone()), action);
        let bounds = Rectangle::with_size(Size::new(200.0, 100.0));
        op.container(Some(&Id::new(ROOT)), bounds);
        op.custom(
            Some(&behind),
            bounds,
            &mut Semantic::new(behind.clone(), Role::Button, "Behind"),
        );
        op.custom(
            Some(&behind),
            bounds,
            &mut crate::ui::interaction::Activation(77_u32),
        );
        op.custom(
            Some(&id),
            bounds,
            &mut Semantic::new(id.clone(), Role::ComboBox, "Sort by")
                .public_value(Some("Date".to_owned())),
        );
        op.custom(
            Some(&id),
            bounds,
            &mut AccessibilityState {
                expanded: true,
                disabled: false,
            },
        );
        let Outcome::Some(scan) = op.finish() else {
            panic!("scan")
        };
        assert!(scan.valid);
        assert!(scan.action.is_none());
        assert_eq!(scan.entries.len(), 1);
        assert_eq!(scan.entries[0].semantic.id, id);
        let node = scan.entries[0].node(1, 0, 1.0);
        assert_eq!(node.expanded, Some(true));
        assert_eq!(node.value.as_deref(), Some("Date"));
        assert!(node.actions.is_empty());
    }

    #[test]
    fn state_of_expanded_menu_with_clipped_anchor_fails_closed() {
        let mut op = Collect::new(None, action);
        let bounds = Rectangle::with_size(Size::new(100.0, 100.0));
        op.container(Some(&Id::new(ROOT)), bounds);
        op.custom(
            Some(&Id::new("absent")),
            Rectangle { x: 200., ..bounds },
            &mut AccessibilityState {
                expanded: true,
                disabled: false,
            },
        );
        let Outcome::Some(scan) = op.finish() else {
            panic!("scan")
        };
        assert!(!scan.valid);
    }

    fn press(key: Named, code: Code, modifiers: keyboard::Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key),
            modified_key: Key::Named(key),
            physical_key: Physical::Code(code),
            modifiers,
            location: keyboard::Location::Standard,
            text: None,
            repeat: false,
            wayland_keyboard: None,
        })
    }

    #[test]
    fn identified_picklist_outline_follows_keyboard_and_pointer_even_in_overlay() {
        use iced::{
            Color, Length, Point, Theme,
            advanced::{Renderer as _, renderer::Style},
        };
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("software renderer");
        let id = Id::new("test.combo.modality");
        let mut element: Element<'_, u32> = pick_list(vec![1_u32, 2, 3], Some(1), |value| value)
            .id(id.clone())
            .width(Length::Fixed(180.))
            .style(|_, _| pick_list::Style {
                text_color: Color::WHITE,
                placeholder_color: Color::WHITE,
                handle_color: Color::from_rgb(1., 0., 0.),
                background: Color::BLACK.into(),
                border: crate::ui::style::control_border(Color::WHITE, 1.),
            })
            .into();
        let viewport = Rectangle::with_size(Size::new(240., 160.));
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let layout = Layout::new(&node);
        let cursor = mouse::Cursor::Available(Point::new(
            layout.bounds().center_x(),
            layout.bounds().center_y(),
        ));
        let outlined = |widget: &dyn iced::advanced::Widget<u32, Theme, Renderer>,
                        tree: &Tree,
                        renderer: &mut Renderer| {
            renderer.reset(viewport);
            widget.draw(
                tree,
                renderer,
                &Theme::Dark,
                &Style {
                    text_color: Color::WHITE,
                },
                layout,
                mouse::Cursor::Unavailable,
                &viewport,
            );
            let bytes = renderer.screenshot(Size::new(240, 160), 1., Color::TRANSPARENT);
            let top = (layout.bounds().center_x() as usize) * 4;
            bytes[top] > 220 && bytes[top + 1] < 35 && bytes[top + 2] < 35
        };
        assert!(!outlined(widget, &tree, &mut renderer));
        widget.operate(
            &mut tree,
            layout,
            &renderer,
            &mut focusable::focus::<()>(id),
        );
        assert!(outlined(widget, &tree, &mut renderer));
        let mut messages = Vec::new();
        let mut clipboard = clipboard::Null;
        widget.update(
            &mut tree,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            layout,
            cursor,
            &renderer,
            &mut clipboard,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        assert!(!outlined(widget, &tree, &mut renderer));
        {
            let mut overlay = widget
                .overlay(&mut tree, layout, &renderer, &viewport, Vector::ZERO)
                .expect("pointer opened overlay");
            let menu = overlay.as_overlay_mut().layout(&renderer, viewport.size());
            overlay.as_overlay_mut().update(
                &press(Named::Escape, Code::Escape, keyboard::Modifiers::empty()),
                Layout::new(&menu),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard,
                &mut Shell::new(&mut messages),
            );
        }
        assert!(outlined(widget, &tree, &mut renderer));
        widget.update(
            &mut tree,
            &press(Named::Enter, Code::Enter, keyboard::Modifiers::empty()),
            layout,
            mouse::Cursor::Unavailable,
            &renderer,
            &mut clipboard,
            &mut Shell::new(&mut messages),
            &viewport,
        );
        assert!(outlined(widget, &tree, &mut renderer));
        {
            let mut overlay = widget
                .overlay(&mut tree, layout, &renderer, &viewport, Vector::ZERO)
                .expect("keyboard opened overlay");
            let menu = overlay.as_overlay_mut().layout(&renderer, viewport.size());
            let bounds = Layout::new(&menu).bounds();
            overlay.as_overlay_mut().update(
                &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Layout::new(&menu),
                mouse::Cursor::Available(Point::new(bounds.center_x(), bounds.y + 8.)),
                &renderer,
                &mut clipboard,
                &mut Shell::new(&mut messages),
            );
        }
        assert!(!outlined(widget, &tree, &mut renderer));
        assert_eq!(messages.len(), 1);
    }

    #[test]
    fn identified_picklist_opens_selects_and_dismisses_using_actual_keyboard_overlay() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let id = Id::new("keyboard.combo");
        let viewport = Rectangle::with_size(Size::new(240.0, 100.0));
        let mut element: Element<'_, u32> = crate::ui::interaction::describe(
            pick_list((1..=20_u32).collect::<Vec<_>>(), Some(3), |value| value)
                .id(id.clone())
                .on_open(0)
                .on_close(99),
            Semantic::new(id.clone(), Role::ComboBox, "Number"),
        );
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, viewport.size()),
        );
        let layout = Layout::new(&node);
        widget.operate(
            &mut tree,
            layout,
            &renderer,
            &mut focusable::focus::<()>(id.clone()),
        );
        let mut messages = Vec::new();
        let mut clipboard = clipboard::Null;
        let scan = |widget: &mut dyn iced::advanced::Widget<u32, iced::Theme, Renderer>,
                    tree: &mut Tree| {
            let mut op = Collect::new(None, action);
            op.container(Some(&Id::new(ROOT)), viewport);
            widget.operate(
                tree,
                layout,
                &renderer,
                &mut iced::advanced::widget::operation::black_box(&mut op),
            );
            let Outcome::Some(scan) = op.finish() else {
                panic!("scan")
            };
            assert!(scan.valid);
            assert_eq!(scan.entries.len(), 1);
            scan.entries[0].semantic.expanded
        };
        assert_eq!(scan(widget, &mut tree), Some(false));
        for (opening, closing, expected) in [
            ((Named::Enter, Code::Enter), (Named::Space, Code::Space), 20),
            (
                (Named::Space, Code::Space),
                (Named::Escape, Code::Escape),
                99,
            ),
            ((Named::Enter, Code::Enter), (Named::Tab, Code::Tab), 99),
        ] {
            messages.clear();
            let mut shell = Shell::new(&mut messages);
            widget.update(
                &mut tree,
                &press(opening.0, opening.1, keyboard::Modifiers::empty()),
                layout,
                mouse::Cursor::Unavailable,
                &renderer,
                &mut clipboard,
                &mut shell,
                &viewport,
            );
            assert!(shell.is_event_captured());
            assert_eq!(messages, [0]);
            assert_eq!(scan(widget, &mut tree), Some(true));
            {
                let mut overlay = widget
                    .overlay(&mut tree, layout, &renderer, &viewport, Vector::ZERO)
                    .expect("keyboard opened the genuine overlay");
                let menu_node = overlay.as_overlay_mut().layout(&renderer, viewport.size());
                for (key, code) in [(Named::End, Code::End), closing] {
                    let mut shell = Shell::new(&mut messages);
                    overlay.as_overlay_mut().update(
                        &press(key, code, keyboard::Modifiers::empty()),
                        Layout::new(&menu_node),
                        mouse::Cursor::Unavailable,
                        &renderer,
                        &mut clipboard,
                        &mut shell,
                    );
                    assert!(shell.is_event_captured());
                }
            }
            assert_eq!(messages, [0, expected]);
            assert_eq!(scan(widget, &mut tree), Some(false));
        }
    }
}

#[cfg(test)]
mod add_modal_scan_tests {
    use super::*;
    use crate::{
        app::{App, Message},
        runtime::worker::{Demo, Engine},
        ui::interaction::Activation,
    };
    use iced::{
        Font, Pixels, Renderer, Size,
        advanced::{
            Layout, layout,
            renderer::Headless,
            widget::{Tree, operation::black_box},
        },
        futures::FutureExt,
    };

    fn action(state: &mut dyn Any) -> Option<Message> {
        state
            .downcast_ref::<Activation<Message>>()
            .map(|a| a.0.clone())
    }

    #[test]
    fn real_add_modal_collects_live_category_without_exposing_history() {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let mut app = App::new(Engine::Demo(Demo::Complete));
        let _ = app.update(Message::ShowAdd);
        if let Some(draft) = app.draft.as_mut() {
            draft.direct_available = true;
            draft.schedule_available = true;
        }
        assert!(app.has_modal());
        let mut element = crate::accessibility::root(crate::ui::views::view(&app));
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, Size::new(1100., 714.)),
        );
        let mut collector = Collect::new(None, action);
        widget.operate(
            &mut tree,
            Layout::new(&node),
            &renderer,
            &mut black_box(&mut collector),
        );
        let entries: Vec<_> = collector
            .result
            .entries
            .iter()
            .map(|entry| {
                (
                    &entry.semantic.id,
                    entry.semantic.role,
                    &entry.semantic.parent,
                )
            })
            .collect();
        let combos: Vec<_> = collector
            .combos
            .iter()
            .map(|(id, s)| (id, s.expanded, s.disabled))
            .collect();
        assert!(
            collector.result.valid,
            "raw collect invalid: IDs/roles/parents {entries:?}; combo states {combos:?}"
        );
        let Outcome::Some(scan) = collector.finish() else {
            panic!("missing scan")
        };
        assert!(
            scan.valid,
            "finished collect invalid: IDs/roles/parents {entries:?}; combo states {combos:?}"
        );
        assert!(scan.root.is_some());
        let category = scan
            .entries
            .iter()
            .find(|entry| entry.semantic.id == Id::new("add.category"))
            .expect("visible category");
        assert_eq!(category.semantic.role, Role::ComboBox);
        assert_eq!(category.semantic.expanded, Some(false));
        assert!(category.focusable);
        assert_eq!(category.semantic.parent, Some(Id::new("dialog.add")));
        assert!(
            scan.entries
                .iter()
                .all(|entry| entry.semantic.id != Id::new(crate::ui::views::HISTORY_SEARCH))
        );
    }
}
