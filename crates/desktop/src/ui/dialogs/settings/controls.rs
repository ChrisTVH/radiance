#[cfg(test)]
use crate::color;
use crate::{
    app::Message,
    ui::{
        interaction::{Role, Semantic, control},
        views::{HEADING, control_style},
    },
};
use iced::{
    Element, Length, Pixels,
    widget::{Button, button, container, text},
};
#[cfg(test)]
use iced::{
    Event, Rectangle, Renderer, Theme,
    advanced::{
        Layout, Shell, layout, mouse,
        widget::{Operation, Tree},
    },
    keyboard,
};
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};

pub(super) fn back_button(
    catalog: &Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    control(
        button(
            text(catalog.settings_back.clone())
                .font(HEADING)
                .size(if compact { 16 } else { 32 })
                .line_height(Pixels(if compact { 22.0 } else { 39.0 }))
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .padding([3, 10])
        .style(move |_, state| control_style(colors, state, false)),
        Some(Message::CloseAdd),
        Semantic::new(
            "settings.back",
            Role::Button,
            catalog.settings_back.as_ref(),
        ),
        colors,
    )
}

pub(super) fn named_step_button(
    label: &'static str,
    name: &str,
    id: &'static str,
    action: Option<Message>,
    colors: Colors,
) -> Element<'static, Message> {
    control(
        button(text(label).size(19))
            .padding([2, 9])
            .height(29)
            .style(move |_, state| control_style(colors, state, false)),
        action,
        Semantic::new(id, Role::Button, name),
        colors,
    )
}

pub(super) fn heading(value: impl Into<LocalizedText>) -> iced::widget::Text<'static> {
    text(value.into())
        .font(HEADING)
        .size(24)
        .line_height(Pixels(31.0))
}

pub(super) fn label(value: impl Into<LocalizedText>) -> iced::widget::Text<'static> {
    text(value.into()).size(14).line_height(Pixels(20.0))
}

pub(super) fn choice(
    label: impl Into<LocalizedText>,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(label.into()).size(21).line_height(Pixels(26.0))).center_y(35))
        .width(Length::Fill)
        .padding([0, 15])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}

pub(super) fn item(
    value: impl Into<String>,
    selected: bool,
    message: Message,
    colors: Colors,
) -> Button<'static, Message> {
    button(container(text(value.into()).size(13).line_height(Pixels(18.0))).center_y(27))
        .padding([0, 9])
        .style(move |_, state| control_style(colors, state, selected))
        .on_press(message)
}

const RESOURCE_MIN_WIDTH: f32 = 200.0;
const RESOURCE_GAP: f32 = 6.0;

fn resource_columns(width: f32, count: usize) -> usize {
    let fit = ((width.max(0.0) + RESOURCE_GAP) / (RESOURCE_MIN_WIDTH + RESOURCE_GAP)) as usize;
    fit.clamp(1, 4).min(count.max(1))
}

pub(super) type ResourceChoice = (LocalizedText, bool, Message);

pub(super) struct ResourceGroups {
    pub preferred: Vec<ResourceChoice>,
    pub custom: Vec<ResourceChoice>,
}

impl ResourceGroups {
    pub(super) fn new(system: ResourceChoice) -> Self {
        Self {
            preferred: vec![system],
            custom: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, choice: ResourceChoice, builtin: bool) {
        if builtin {
            self.preferred.push(choice);
        } else {
            self.custom.push(choice);
        }
    }

    pub(super) fn view(self, width: f32, colors: Colors) -> Element<'static, Message> {
        // Keep the system and built-in choices above every custom choice,
        // including when the viewport fits additional columns.
        let mut groups = iced::widget::Column::new()
            .width(Length::Fill)
            .spacing(3)
            .push(resource_choices(self.preferred, width, colors));
        if !self.custom.is_empty() {
            groups = groups.push(resource_choices(self.custom, width, colors));
        }
        groups.into()
    }
}

/// Built-in resources keep their identifier order (English/Spanish, Dark/Light).
/// Custom resources sort separately by display name, breaking ties by ID.
pub(super) fn resource_order<I: Ord>(id: I, builtin: bool, name: &str) -> (bool, String, I) {
    (
        !builtin,
        if builtin {
            String::new()
        } else {
            name.to_lowercase()
        },
        id,
    )
}

pub(super) fn resource_choices(
    options: Vec<ResourceChoice>,
    width: f32,
    colors: Colors,
) -> Element<'static, Message> {
    use iced::{
        Alignment,
        widget::{Column, Row},
    };
    let columns = resource_columns(width, options.len());
    let mut result = Row::new().width(Length::Fill).spacing(RESOURCE_GAP);
    let mut offset = 0;
    for index in 0..columns {
        let count = options.len() / columns + usize::from(index < options.len() % columns);
        let chunk = &options[offset..offset + count];
        offset += count;
        let mut column = Column::new().width(Length::FillPortion(1)).spacing(3);
        for (label, selected, message) in chunk {
            let button = button(
                text(label.clone())
                    .size(17)
                    .line_height(Pixels(23.0))
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .align_x(Alignment::Start),
            )
            .padding([5, 15])
            .width(Length::Fill)
            .style({
                let selected = *selected;
                move |_, state| control_style(colors, state, selected)
            });
            let id = match message {
                Message::SettingsLanguage(Some(id)) => format!("settings.language.{}", id.as_ref()),
                Message::SettingsLanguage(None) => "settings.language.system".to_owned(),
                Message::SettingsTheme(Some(id)) => format!("settings.theme.{}", id.as_ref()),
                Message::SettingsTheme(None) => "settings.theme.system".to_owned(),
                _ => unreachable!("resource choices must carry language or theme identity"),
            };
            column = column.push(control(
                button,
                Some(message.clone()),
                Semantic::new(id, Role::RadioButton, label.as_ref()).checked(*selected),
                colors,
            ));
        }
        result = result.push(column);
    }
    result.into()
}

#[cfg(test)]
mod resource_tests {
    use super::*;

    #[test]
    fn resource_grid_reduces_columns_for_compact_and_scaled_widths() {
        assert_eq!(resource_columns(900.0, 8), 4);
        assert_eq!(resource_columns(634.0, 3), 3);
        assert_eq!(resource_columns(600.0, 8), 2);
        assert_eq!(resource_columns(430.0, 8), 2);
        assert_eq!(resource_columns(300.0, 8), 1);
        assert_eq!(resource_columns(160.0, 8), 1);
        assert_eq!(resource_columns(900.0, 1), 1);
    }
    #[test]
    fn custom_resource_grid_renders_and_selects_at_wide_compact_and_two_hundred_percent() {
        use iced::{
            Font, Size,
            advanced::{
                renderer::Renderer as _,
                renderer::{Headless, Style},
                widget::operation::Focusable,
            },
            futures::FutureExt,
        };
        use radiance_desktop::theme::{Appearance, ThemeId};

        #[derive(Default)]
        struct Rows {
            bounds: Vec<Rectangle>,
        }
        impl Operation for Rows {
            fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
                visit(self);
            }
            fn focusable(
                &mut self,
                _id: Option<&iced::advanced::widget::Id>,
                bounds: Rectangle,
                state: &mut dyn Focusable,
            ) {
                if self.bounds.len() == 1 {
                    state.focus();
                }
                self.bounds.push(bounds);
            }
        }

        let colors = *Appearance::Dark.colors();
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
                .now_or_never()
                .flatten()
                .expect("headless renderer");
        let enter = keyboard::Key::Named(keyboard::key::Named::Enter);
        let event = Event::Keyboard(keyboard::Event::KeyPressed {
            wayland_keyboard: None,
            key: enter.clone(),
            modified_key: enter,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });

        for (width, scale, expected_columns, tag) in [
            (900u32, 1.0f32, 4, "wide"),
            (450, 1.0, 2, "compact"),
            (330, 2.0, 1, "200-percent"),
        ] {
            let selected = ThemeId::parse("custom-1").unwrap();
            let options = (0..9)
                .map(|i| {
                    let id = ThemeId::parse(&format!("custom-{i}")).unwrap();
                    let caption = if i == 8 {
                        "A deliberately longer custom theme display name".to_owned()
                    } else {
                        format!("Custom theme {i}")
                    };
                    let is_selected = id == selected;
                    (
                        caption.into(),
                        is_selected,
                        Message::SettingsTheme(Some(id)),
                    )
                })
                .collect();
            let mut grid = resource_choices(options, width as f32, colors);
            let mut tree = Tree::new(grid.as_widget());
            let dimensions = Size::new(width as f32, 500.0);
            let viewport = Rectangle::with_size(dimensions);
            let widget = grid.as_widget_mut();
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, dimensions),
            );
            let layout = Layout::new(&node);
            let mut rows = Rows::default();
            widget.operate(&mut tree, layout, &renderer, &mut rows);
            assert_eq!(rows.bounds.len(), 9);
            let mut columns = std::collections::BTreeSet::new();
            for bounds in &rows.bounds {
                assert!(bounds.width > 0.0 && bounds.height > 0.0);
                assert!(bounds.x >= 0.0 && bounds.x + bounds.width <= dimensions.width + 0.5);
                assert!(bounds.y >= 0.0 && bounds.y + bounds.height <= dimensions.height);
                columns.insert(bounds.x.round() as u32);
            }
            assert_eq!(columns.len(), expected_columns);

            renderer.reset(viewport);
            widget.draw(
                &tree,
                &mut renderer,
                &Theme::Dark,
                &Style {
                    text_color: color(colors.text),
                },
                layout,
                mouse::Cursor::Unavailable,
                &viewport,
            );
            let pixels = Size::new(
                (dimensions.width * scale) as u32,
                (dimensions.height * scale) as u32,
            );
            let image = renderer.screenshot(pixels, scale, color(colors.background));
            assert!(
                image
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3] == colors.selected)
            );
            if let Some(folder) = std::env::var_os("RADIANCE_TEST_SETTINGS_SNAPSHOTS") {
                let path = std::path::PathBuf::from(folder).join(format!(
                    "settings-resource-grid-{tag}-{}x{}.rgba",
                    pixels.width, pixels.height
                ));
                std::fs::write(path, &image).unwrap();
            }

            let mut messages = Vec::new();
            widget.update(
                &mut tree,
                &event,
                layout,
                mouse::Cursor::Unavailable,
                &renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
            assert!(
                matches!(messages.as_slice(), [Message::SettingsTheme(Some(id))] if *id == selected)
            );
        }
    }
}
