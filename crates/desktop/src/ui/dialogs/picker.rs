mod compact;
mod label;
mod roomy;
mod viewport;

use super::picker_icons;
use crate::{
    app::Message,
    color,
    profile::formats::Category,
    ui::{
        interaction::{Role, Semantic},
        picker::{Action, Picker, Problem, Purpose, display},
        style::control_border,
    },
};
use iced::{
    Border, Element, Length,
    widget::{container, pick_list, responsive},
};
use radiance_desktop::{i18n::Language, theme::Colors};
use std::{fmt, path::PathBuf};

pub const NAME_FIELD: &str = "destination-picker-filename";
pub const NEW_FOLDER_FIELD: &str = "destination-picker-new-folder";
pub const SCROLL: &str = "destination-picker-entries";
const RECENT_PICKLIST: &str = "picker.recent-locations";
const TYPE_PICKLIST: &str = "picker.file-types";

fn recent_metadata(language: &Language) -> Semantic {
    Semantic::new(
        RECENT_PICKLIST,
        Role::ComboBox,
        language.catalog().dialog_picker_recent_locations.as_ref(),
    )
}

fn file_type_metadata(picker: &Picker, language: &Language) -> Semantic {
    let catalog = language.catalog();
    let value = picker.filter.map_or_else(
        || catalog.dialog_picker_all_formats.to_string(),
        |category| catalog.categories[category.index() + 1].to_string(),
    );
    Semantic::new(
        TYPE_PICKLIST,
        Role::ComboBox,
        catalog.dialog_picker_file_type.as_ref(),
    )
    .public_value(Some(value))
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Place(PathBuf);

impl fmt::Display for Place {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&display(self.0.as_os_str()))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileType {
    category: Option<Category>,
    label: std::borrow::Cow<'static, str>,
}

impl fmt::Display for FileType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.label)
    }
}

fn picker_title(purpose: Purpose, language: &Language) -> &str {
    match purpose {
        Purpose::NotificationSound(_) => {
            language.catalog().dialog_picker_choose_a_wav_sound.as_ref()
        }
        Purpose::Save { .. } => language.catalog().dialog_picker_save_download.as_ref(),
        Purpose::Upload { multiple: true, .. } => language
            .catalog()
            .dialog_picker_choose_files_to_upload
            .as_ref(),
        Purpose::Upload { .. } => language
            .catalog()
            .dialog_picker_choose_file_to_upload
            .as_ref(),
        _ => language.catalog().dialog_picker_choose_folder.as_ref(),
    }
}

fn upload_count(picker: &Picker, language: &Language) -> String {
    let count = picker.upload_count();
    radiance_desktop::i18n::render(
        language.catalog().dialog_picker_upload_count.as_ref(),
        &[("count", &count.to_string())],
    )
}

fn confirm_label(purpose: Purpose, language: &Language) -> &str {
    match purpose {
        Purpose::NotificationSound(_) => language.catalog().dialog_picker_choose_wav.as_ref(),
        Purpose::Save { .. } => language.catalog().dialog_picker_save_here.as_ref(),
        Purpose::Upload { .. } => language.catalog().dialog_picker_upload.as_ref(),
        _ => language.catalog().dialog_picker_choose.as_ref(),
    }
}

pub fn view<'a>(
    picker: &'a Picker,
    language: &'a Language,
    colors: Colors,
) -> Element<'a, Message> {
    responsive(move |size| {
        if size.width < 550.0 || size.height < 350.0 {
            compact::view(picker, language, colors, size)
        } else {
            roomy::view(picker, language, colors)
        }
    })
    .into()
}

fn recent_path(
    picker: &Picker,
    colors: Colors,
) -> pick_list::PickList<'static, Place, Vec<Place>, Place, Message> {
    pick_list(
        picker.known.iter().cloned().map(Place).collect::<Vec<_>>(),
        None::<Place>,
        |place| msg(Action::Recent(place.0)),
    )
    .id(RECENT_PICKLIST)
    .placeholder(display(picker.current.as_os_str()))
    .handle(picker_icons::handle())
    .text_size(14)
    .width(Length::Fill)
    .style(move |_, status| list_style(colors, status))
    .menu_style(move |_| menu_style(colors))
}

fn file_type(
    picker: &Picker,
    language: &Language,
    colors: Colors,
) -> pick_list::PickList<'static, FileType, Vec<FileType>, FileType, Message> {
    let labels = &language.catalog().categories;
    let options = [FileType {
        category: None,
        label: language.catalog().dialog_picker_all_formats.clone(),
    }]
    .into_iter()
    .chain(Category::ALL.into_iter().map(|category| FileType {
        category: Some(category),
        label: labels[category.index() + 1].clone(),
    }))
    .collect::<Vec<_>>();
    let selected = options
        .iter()
        .find(|item| item.category == picker.filter)
        .cloned();
    pick_list(options, selected, |choice| {
        msg(Action::Filter(choice.category))
    })
    .id(TYPE_PICKLIST)
    .text_size(14)
    .handle(picker_icons::handle())
    .style(move |_, status| list_style(colors, status))
    .menu_style(move |_| menu_style(colors))
}

fn problem_text(problem: Problem, language: &Language) -> &str {
    match problem {
        Problem::Missing => language
            .catalog()
            .dialog_picker_the_folder_is_no_longer_available
            .as_ref(),
        Problem::Permission => language
            .catalog()
            .dialog_picker_you_do_not_have_permission_to_access_this_location
            .as_ref(),
        Problem::Exists => language
            .catalog()
            .dialog_picker_that_name_already_exists_choose_a_different_name
            .as_ref(),
        Problem::InvalidName => language
            .catalog()
            .dialog_picker_enter_a_single_name_without_slashes
            .as_ref(),
        Problem::UnsupportedPath => language
            .catalog()
            .dialog_picker_this_path_contains_characters_radiance_cannot_save
            .as_ref(),
        Problem::UploadUnavailable => language
            .catalog()
            .dialog_picker_the_selected_file_is_no_longer_available
            .as_ref(),
        Problem::SoundUnavailable => language
            .catalog()
            .dialog_picker_the_selected_wav_file_is_no_longer_available
            .as_ref(),
        Problem::Read => language
            .catalog()
            .dialog_picker_could_not_read_this_folder
            .as_ref(),
        Problem::Create => language
            .catalog()
            .dialog_picker_could_not_create_the_folder
            .as_ref(),
    }
}

fn msg(action: Action) -> Message {
    Message::Picker(action)
}

fn border(rgb: radiance_desktop::theme::Rgb) -> Border {
    control_border(color(rgb), 1.0)
}

fn surface(colors: Colors) -> container::Style {
    container::Style {
        background: Some(color(colors.background).into()),
        border: border(colors.rule),
        snap: true,
        ..container::Style::default()
    }
}

pub(super) fn list_style(colors: Colors, status: pick_list::Status) -> pick_list::Style {
    pick_list::Style {
        text_color: color(colors.text),
        placeholder_color: color(colors.text),
        handle_color: color(colors.action),
        background: color(colors.background).into(),
        border: border(match status {
            pick_list::Status::Active => colors.rule,
            _ => colors.bar,
        }),
    }
}

pub(super) fn menu_style(colors: Colors) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: color(colors.background).into(),
        border: border(colors.rule),
        text_color: color(colors.text),
        selected_text_color: color(colors.on_selected),
        selected_background: color(colors.selected).into(),
        shadow: iced::Shadow::default(),
    }
}
