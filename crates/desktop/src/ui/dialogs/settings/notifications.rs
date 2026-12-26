use super::{Editor, controls::heading};
use crate::{
    app::Message,
    color,
    profile::notification_sounds::{BundledSound, Choice},
    runtime::notifications::{NotificationKind, PreviewResult},
    ui::{
        dialogs::{checkbox, disclosure},
        interaction::{Role, Semantic, control},
        style::{control_border, control_frame},
        views::{control_style, line},
    },
};
use iced::{
    Alignment, Element, Length,
    widget::{button, column, container, row, text, tooltip},
};
use radiance_desktop::{
    i18n::{Catalog, LocalizedText},
    theme::Colors,
};
use radiance_platform::notifications::Delivery;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) const SOUND_EDITOR: &str = "radiance.notifications.sound.editor";
pub(crate) const SOUND_CHOICES: &str = "radiance.notifications.sound.choices";

#[derive(Clone, Default)]
pub(crate) struct SoundEditor {
    expanded: Option<NotificationKind>,
    choices_open: bool,
}

impl SoundEditor {
    pub(crate) fn toggle(&mut self, kind: NotificationKind) -> bool {
        let opening = !self.is_expanded(kind);
        self.expanded = opening.then_some(kind);
        self.choices_open = false;
        opening
    }

    pub(crate) fn is_expanded(&self, kind: NotificationKind) -> bool {
        self.expanded == Some(kind)
    }

    pub(crate) fn toggle_choices(&mut self, kind: NotificationKind) -> bool {
        if !self.is_expanded(kind) {
            return false;
        }
        self.choices_open = !self.choices_open;
        self.choices_open
    }

    pub(crate) fn choices_visible(&self, kind: NotificationKind) -> bool {
        self.is_expanded(kind) && self.choices_open
    }

    pub(crate) fn close_choices(&mut self, kind: NotificationKind) -> bool {
        if !self.choices_visible(kind) {
            return false;
        }
        self.choices_open = false;
        true
    }
}

pub(super) fn notifications(
    editor: &Editor,
    catalog: &Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    let mut events = column![].width(Length::Fill);
    for kind in NotificationKind::ALL {
        events = events
            .push(event(editor, kind, catalog, colors, compact))
            .push(line(colors));
    }

    let mut footer = row![].spacing(8).align_y(Alignment::Center);
    if editor.notification_sounds_available {
        footer = footer.push(
            text(catalog.notification_sound_hint.clone())
                .size(13)
                .color(color(colors.muted))
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    footer = footer.push(action_button(
        "settings.notifications.test".to_owned(),
        catalog.notification_test.clone(),
        Some(Message::TestNotification),
        colors,
    ));
    let mut form = column![
        heading(catalog.settings_notifications.clone()),
        text(catalog.settings_notifications_hint.clone())
            .size(14)
            .color(color(colors.muted)),
        events,
        footer.wrap(),
    ]
    .spacing(10);
    if editor.sound_editor.expanded.is_none() && editor.notification_sound_busy {
        form = form.push(
            text(catalog.notification_sound_busy.clone())
                .size(14)
                .color(color(colors.muted)),
        );
    }
    if editor.sound_editor.expanded.is_none() && editor.notification_sound_failed {
        form = form.push(
            text(catalog.notification_sound_failed.clone())
                .size(14)
                .color(color(colors.error)),
        );
    }
    let feedback = match editor.notification_test_feedback {
        Some(PreviewResult::SoundUnavailable) => Some((
            catalog.notification_test_sound_unavailable.clone(),
            colors.error,
        )),
        Some(PreviewResult::Delivery(Delivery::SenderMissing)) => Some((
            catalog.notification_test_sender_missing.clone(),
            colors.error,
        )),
        Some(PreviewResult::Delivery(Delivery::Unconfirmed)) => {
            Some((catalog.notification_test_unconfirmed.clone(), colors.muted))
        }
        Some(PreviewResult::Delivery(Delivery::Accepted)) | None => None,
    };
    if let Some((label, ink)) = feedback {
        form = form.push(
            text(label)
                .size(14)
                .color(color(ink))
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    form.into()
}

fn event(
    editor: &Editor,
    kind: NotificationKind,
    catalog: &Catalog,
    colors: Colors,
    compact: bool,
) -> Element<'static, Message> {
    let name = match kind {
        NotificationKind::Completed => catalog.notification_completed_setting.clone(),
        NotificationKind::NetworkFailed => catalog.notification_network_failed_setting.clone(),
        NotificationKind::Restarted => catalog.notification_restarted_setting.clone(),
        NotificationKind::ActionRequired => catalog.notification_action_required_setting.clone(),
        NotificationKind::Started => catalog.notification_started_setting.clone(),
    };
    let enabled = if kind == NotificationKind::Started {
        editor.values.notification_started
    } else {
        editor.values.notifications[kind.index()]
    };
    let toggle = Message::SettingsNotification(kind, !enabled);
    let toggle_semantic = Semantic::new(
        format!("settings.notifications.{kind:?}.enabled"),
        Role::CheckBox,
        name.as_ref(),
    )
    .checked(enabled);
    if !editor.notification_sounds_available {
        return control(
            checkbox(name, enabled, toggle.clone(), colors),
            Some(toggle),
            toggle_semantic,
            colors,
        );
    }

    let expanded = editor.sound_editor.is_expanded(kind);
    let selected = editor.notification_sounds.get(kind.index());
    let custom = editor.notification_sounds.custom_name(kind.index());
    // Keep long custom names from squeezing out the event label. The editor shows the full name.
    let summary = if selected == Choice::Custom {
        custom.map_or_else(
            || choice_label(selected, catalog).into_owned(),
            |name| short_name(name, 24),
        )
    } else {
        choice_label(selected, catalog).into_owned()
    };
    let toggle = tooltip(
        control(
            checkbox("", enabled, toggle.clone(), colors),
            Some(toggle),
            toggle_semantic,
            colors,
        ),
        text(catalog.notification_toggle_hint.clone()).size(13),
        tooltip::Position::Top,
    )
    .padding(5)
    .style(move |_| tooltip_surface(colors));
    let title = text(name.clone())
        .size(14)
        .color(color(colors.text))
        .wrapping(text::Wrapping::WordOrGlyph);
    let summary = text(summary)
        .size(13)
        .color(color(if expanded {
            colors.action
        } else {
            colors.muted
        }))
        .wrapping(text::Wrapping::WordOrGlyph);
    let show = Message::ToggleNotificationSoundEditor(kind);
    let labels: Element<'static, Message> = if compact {
        column![title, summary].width(Length::Fill).into()
    } else {
        row![
            title.width(Length::FillPortion(3)),
            summary
                .width(Length::FillPortion(2))
                .align_x(Alignment::End),
        ]
        .align_y(Alignment::Center)
        .spacing(8)
        .into()
    };
    let expand = (!editor.notification_sound_busy).then_some(show);
    let header = row![
        toggle,
        control(
            button(
                row![labels, disclosure(expanded)]
                    .spacing(10)
                    .align_y(Alignment::Center),
            )
            .padding([5, 7])
            .width(Length::Fill)
            .style(move |_, state| control_style(colors, state, false)),
            expand,
            Semantic::new(
                format!("settings.notifications.{kind:?}.editor"),
                Role::Button,
                name.as_ref()
            )
            .expanded(expanded),
            colors,
        )
    ]
    .align_y(Alignment::Center)
    .spacing(3)
    .width(Length::Fill);

    // Keep the header at the same tree position when toggling the accordion.
    // Replacing its parent would discard keyboard focus after the first Enter.
    let mut contents = column![header].spacing(4);
    if expanded {
        contents = contents.push(line(colors)).push(sound_controls(
            editor, kind, selected, custom, catalog, colors,
        ));
    }
    let frame = control_frame(
        container(contents).width(Length::Fill).padding([4, 10]),
        color(colors.panel),
        color(if expanded { colors.bar } else { colors.panel }),
    );
    if expanded {
        frame.id(SOUND_EDITOR)
    } else {
        frame
    }
    .into()
}

fn sound_controls(
    editor: &Editor,
    kind: NotificationKind,
    selected: Choice,
    custom: Option<&str>,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let open = editor.sound_editor.choices_open;
    let available = !editor.notification_sound_busy;
    let toggle = available.then_some(Message::ToggleNotificationSoundChoices(kind));
    let choice = control(
        button(
            row![
                text(choice_label(selected, catalog))
                    .width(Length::Fill)
                    .size(14)
                    .wrapping(text::Wrapping::WordOrGlyph),
                disclosure(open),
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        )
        .width(178)
        .padding([4, 8])
        .style(move |_, state| outlined_button(colors, state, open)),
        toggle,
        Semantic::new(
            format!("settings.notifications.{kind:?}.sound"),
            Role::Button,
            format!(
                "{}: {}",
                catalog.notification_sound_label.as_ref(),
                choice_label(selected, catalog).as_ref()
            ),
        )
        .expanded(open),
        colors,
    );
    let top = row![
        text(catalog.notification_sound_label.clone())
            .size(13)
            .color(color(colors.muted)),
        choice,
        action_button(
            format!("settings.notifications.{kind:?}.preview"),
            catalog.notification_sound_test.clone(),
            (available && selected != Choice::Silent)
                .then_some(Message::TestNotificationSound(kind)),
            colors
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .wrap();
    let mut body = column![top].spacing(8).padding([6, 4]);
    if open {
        body = body.push(sound_choices(
            kind,
            selected,
            custom.is_some(),
            available,
            catalog,
            colors,
        ));
    }
    if selected == Choice::Custom
        && let Some(name) = custom
    {
        body = body.push(
            text(name.to_owned())
                .size(13)
                .color(color(colors.muted))
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    if editor.notification_sound_busy {
        body = body.push(
            text(catalog.notification_sound_busy.clone())
                .size(13)
                .color(color(colors.muted)),
        );
    }
    if editor.notification_sound_failed {
        body = body.push(
            text(catalog.notification_sound_failed.clone())
                .size(13)
                .wrapping(text::Wrapping::WordOrGlyph)
                .color(color(colors.error)),
        );
    }
    body.into()
}

fn sound_choices(
    kind: NotificationKind,
    selected: Choice,
    has_custom: bool,
    available: bool,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let options = [Choice::Desktop, Choice::Silent]
        .into_iter()
        .chain(
            BundledSound::ALL
                .into_iter()
                .filter(|&sound| kind.bundled_bytes(sound).is_some())
                .map(Choice::Bundled),
        )
        .chain(has_custom.then_some(Choice::Custom));
    let mut list = column![].spacing(2);
    for option in options {
        let change = available.then_some(Message::SettingsNotificationSound(kind, option));
        list = list.push(control(
            button(text(choice_label(option, catalog)).size(14))
                .padding([5, 8])
                .width(Length::Fill)
                .style(move |_, state| control_style(colors, state, selected == option)),
            change,
            Semantic::new(
                format!("settings.notifications.{kind:?}.choice.{option:?}"),
                Role::RadioButton,
                choice_label(option, catalog).as_ref(),
            )
            .checked(selected == option),
            colors,
        ));
    }
    list = list.push(line(colors)).push(
        container(
            column![
                action_button(
                    format!("settings.notifications.{kind:?}.browse"),
                    catalog.notification_sound_browse.clone(),
                    available.then_some(Message::BrowseNotificationSound(kind)),
                    colors,
                ),
                text(catalog.notification_sound_file_hint.clone())
                    .size(12)
                    .color(color(colors.muted))
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(5),
        )
        .padding([5, 7]),
    );
    control_frame(
        container(list).padding([6, 8]).width(Length::Fill),
        color(colors.background),
        color(colors.rule),
    )
    .id(SOUND_CHOICES)
    .into()
}

fn choice_label(choice: Choice, catalog: &Catalog) -> LocalizedText {
    match choice {
        Choice::Desktop => catalog.notification_sound_desktop.clone(),
        Choice::Silent => catalog.notification_sound_silent.clone(),
        Choice::Bundled(BundledSound::Crystal) => catalog.notification_sound_crystal.clone(),
        Choice::Bundled(BundledSound::Pulse) => catalog.notification_sound_pulse.clone(),
        Choice::Custom => catalog.notification_sound_custom.clone(),
    }
}

fn short_name(name: &str, limit: usize) -> String {
    if let Some((end, _)) = name.grapheme_indices(true).nth(limit) {
        format!("{}…", &name[..end])
    } else {
        name.to_owned()
    }
}

fn tooltip_surface(colors: Colors) -> container::Style {
    container::Style {
        background: Some(color(colors.background).into()),
        border: control_border(color(colors.rule), 1.0),
        snap: true,
        ..container::Style::default()
    }
}

fn outlined_button(colors: Colors, state: button::Status, open: bool) -> button::Style {
    let mut style = control_style(colors, state, false);
    style.border = control_border(color(if open { colors.bar } else { colors.rule }), 1.0);
    style
}

fn action_button(
    id: String,
    label: LocalizedText,
    action: Option<Message>,
    colors: Colors,
) -> Element<'static, Message> {
    control(
        button(
            text(label.clone())
                .size(13)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .padding([6, 10])
        .style(move |_, state| outlined_button(colors, state, false)),
        action,
        Semantic::new(id, Role::Button, label.as_ref()),
        colors,
    )
}

#[cfg(test)]
mod tests {
    static SPANISH: radiance_desktop::i18n::Language = radiance_desktop::i18n::Language::Spanish;
    use super::*;

    #[test]
    fn only_one_event_can_own_the_sound_editor_and_its_choices() {
        let mut editor = SoundEditor::default();
        let first = NotificationKind::Completed;
        let other = NotificationKind::NetworkFailed;
        assert!(!editor.toggle_choices(first));
        assert!(editor.toggle(first));
        assert!(editor.toggle_choices(first));
        assert!(editor.choices_visible(first));
        assert!(!editor.choices_visible(other));
        assert!(!editor.close_choices(other));
        assert!(editor.toggle(other));
        assert!(!editor.is_expanded(first));
        assert!(!editor.choices_open);
        assert!(!editor.close_choices(other));
        assert!(editor.toggle_choices(other));
        assert!(editor.close_choices(other));
        assert!(editor.is_expanded(other));
        assert!(!editor.toggle(other));
        assert!(!editor.is_expanded(other));
    }

    #[test]
    fn enter_opens_and_closes_the_same_focused_event() {
        use crate::{
            graphics::Backend,
            profile::{formats::Category, preferences::Preferences},
        };
        use iced::{
            Event, Font, Pixels, Rectangle, Renderer, Size,
            advanced::{
                Layout, Shell, clipboard, layout, mouse,
                renderer::Headless,
                widget::{Id, Operation, Tree, operation::Focusable},
            },
            futures::FutureExt,
            keyboard,
        };
        use radiance_desktop::theme::Appearance;

        #[derive(Default)]
        struct FocusHeader(usize);
        impl Operation for FocusHeader {
            fn traverse(&mut self, walk: &mut dyn FnMut(&mut dyn Operation)) {
                walk(self);
            }
            fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
                // The event checkbox precedes the disclosure button.
                if self.0 == 1 {
                    state.focus();
                }
                self.0 += 1;
            }
        }

        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(16.0), Some("tiny-skia"))
            .now_or_never()
            .flatten()
            .expect("CPU renderer");
        let kind = NotificationKind::Completed;
        let key = keyboard::Key::Named(keyboard::key::Named::Enter);
        let enter = Event::Keyboard(keyboard::Event::KeyPressed {
            wayland_keyboard: None,
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        for (compact, width) in [(false, 610.0), (true, 285.0)] {
            let size = Size::new(width, 230.0);
            let mut editor =
                Editor::new(Preferences::default(), Backend::Vulkan, Category::Document);
            editor.notification_sounds_available = true;
            let view = |editor: &Editor| {
                event(
                    editor,
                    kind,
                    SPANISH.catalog(),
                    *Appearance::Dark.colors(),
                    compact,
                )
            };
            let mut tree = Tree::new(view(&editor).as_widget());
            for first in [true, false] {
                let mut view = view(&editor);
                tree.diff(view.as_widget());
                let widget = view.as_widget_mut();
                let node =
                    widget.layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
                if first {
                    widget.operate(
                        &mut tree,
                        Layout::new(&node),
                        &renderer,
                        &mut FocusHeader::default(),
                    );
                }
                let mut messages = Vec::new();
                widget.update(
                    &mut tree,
                    &enter,
                    Layout::new(&node),
                    mouse::Cursor::Unavailable,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
                assert!(
                    matches!(messages.as_slice(), [Message::ToggleNotificationSoundEditor(target)] if *target == kind)
                );
                assert_eq!(editor.sound_editor.toggle(kind), first);
            }
        }
    }

    #[test]
    fn abbreviated_custom_names_preserve_grapheme_clusters() {
        assert_eq!(short_name("Árbol.wav", 12), "Árbol.wav");
        assert_eq!(short_name("警報音.wav", 2), "警報…");
        assert_eq!(short_name("Cafe\u{301} suave.wav", 4), "Cafe\u{301}…");
        assert_eq!(short_name("👩‍🚀.wav", 1), "👩‍🚀…");
    }
}
