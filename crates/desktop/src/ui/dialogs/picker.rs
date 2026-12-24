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

fn localized(language: Language, en: &'static str, es: &'static str) -> &'static str {
    match language {
        Language::English => en,
        Language::Spanish => es,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Place(PathBuf);

impl fmt::Display for Place {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&display(self.0.as_os_str()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileType {
    category: Option<Category>,
    label: &'static str,
}

impl fmt::Display for FileType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label)
    }
}

fn picker_title(purpose: Purpose, language: Language) -> &'static str {
    match purpose {
        Purpose::NotificationSound(_) => {
            localized(language, "Choose a WAV sound", "Elegir sonido WAV")
        }
        Purpose::Save { .. } => localized(language, "Save download", "Guardar descarga"),
        Purpose::Upload { multiple: true, .. } => localized(
            language,
            "Choose files to upload",
            "Elegir archivos para subir",
        ),
        Purpose::Upload { .. } => localized(
            language,
            "Choose file to upload",
            "Elegir archivo para subir",
        ),
        _ => localized(language, "Choose folder", "Seleccionar carpeta"),
    }
}

fn upload_count(picker: &Picker, language: Language) -> String {
    let count = picker.upload_count();
    match language {
        Language::English => format!("{count} selected"),
        Language::Spanish => format!("{count} seleccionados"),
    }
}

fn confirm_label(purpose: Purpose, language: Language) -> &'static str {
    match purpose {
        Purpose::NotificationSound(_) => localized(language, "Choose WAV", "Elegir WAV"),
        Purpose::Save { .. } => localized(language, "Save here", "Guardar aquí"),
        Purpose::Upload { .. } => localized(language, "Upload", "Subir"),
        _ => localized(language, "Choose", "Elegir"),
    }
}

pub fn view(picker: &Picker, language: Language, colors: Colors) -> Element<'_, Message> {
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
    .placeholder(display(picker.current.as_os_str()))
    .handle(picker_icons::handle())
    .text_size(14)
    .width(Length::Fill)
    .style(move |_, status| list_style(colors, status))
    .menu_style(move |_| menu_style(colors))
}

fn file_type(
    picker: &Picker,
    language: Language,
    colors: Colors,
) -> pick_list::PickList<'static, FileType, Vec<FileType>, FileType, Message> {
    let label = |en, es| localized(language, en, es);
    let labels = language.catalog().categories;
    let options = [FileType {
        category: None,
        label: label("All formats", "Todos los formatos"),
    }]
    .into_iter()
    .chain(Category::ALL.into_iter().map(|category| FileType {
        category: Some(category),
        label: labels[category.index() + 1],
    }))
    .collect::<Vec<_>>();
    let selected = options
        .iter()
        .find(|item| item.category == picker.filter)
        .copied();
    pick_list(options, selected, |choice| {
        msg(Action::Filter(choice.category))
    })
    .text_size(14)
    .handle(picker_icons::handle())
    .style(move |_, status| list_style(colors, status))
    .menu_style(move |_| menu_style(colors))
}

fn problem_text(problem: Problem, language: Language) -> &'static str {
    let label = |en, es| localized(language, en, es);
    match problem {
        Problem::Missing => label(
            "The folder is no longer available.",
            "La carpeta ya no está disponible.",
        ),
        Problem::Permission => label(
            "You do not have permission to access this location.",
            "No tienes permiso para acceder a esta ubicación.",
        ),
        Problem::Exists => label(
            "That name already exists. Choose a different name.",
            "Ese nombre ya existe. Elige otro.",
        ),
        Problem::InvalidName => label(
            "Enter a single name, without slashes.",
            "Escribe un solo nombre, sin barras.",
        ),
        Problem::UnsupportedPath => label(
            "This path contains characters Radiance cannot save.",
            "La ruta contiene caracteres que Radiance no puede guardar.",
        ),
        Problem::UploadUnavailable => label(
            "The selected file is no longer available.",
            "El archivo seleccionado ya no está disponible.",
        ),
        Problem::SoundUnavailable => label(
            "The selected WAV file is no longer available.",
            "El archivo WAV seleccionado ya no está disponible.",
        ),
        Problem::Read => label(
            "Could not read this folder.",
            "No se pudo leer esta carpeta.",
        ),
        Problem::Create => label(
            "Could not create the folder.",
            "No se pudo crear la carpeta.",
        ),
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
