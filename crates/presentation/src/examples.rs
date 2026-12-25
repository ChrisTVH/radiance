//! Editable examples generated directly from built-in presentation resources.

pub const ENGLISH: &str = include_str!("../locales/en.toml");
pub const DARK: &str = include_str!("../themes/dark.toml");
pub const LIGHT: &str = include_str!("../themes/light.toml");
pub const README: &str = include_str!("../customization.md");

/// A relative path and a renderer for an editable example.
pub type Template = (&'static str, fn() -> String);

/// The exporter can check each destination before constructing its contents.
pub const TEMPLATES: [Template; 4] = [
    ("locales/custom-en.toml", || {
        format!(
            "{}\n[meta]\nname = \"Custom English\"\ngroup_separator = \",\"\ndecimal_separator = \".\"\nhistory_date_pattern = \"%y-%m-%d %H:%M\"\n",
            ENGLISH.trim_end()
        )
    }),
    ("themes/custom-dark.toml", || {
        format!(
            "{}\n[meta]\nname = \"Custom Dark\"\nbase = \"dark\"\n",
            DARK.trim_end()
        )
    }),
    ("themes/custom-light.toml", || {
        format!(
            "{}\n[meta]\nname = \"Custom Light\"\nbase = \"light\"\n",
            LIGHT.trim_end()
        )
    }),
    ("README.md", || README.to_owned()),
];

pub fn files() -> [(&'static str, String); 4] {
    TEMPLATES.map(|(path, render)| (path, render()))
}
