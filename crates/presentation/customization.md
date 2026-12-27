# Customize Radiance

Radiance reads custom presentation resources from this configuration directory:

- locales/ — translation files (.toml)
- themes/ — color themes (.toml)

Built-in resources are always available. Radiance never replaces an existing custom file. Examples are derived directly from the built-in English translation and dark and light palettes. To generate missing examples, run radiance --export-presentation-examples.

Radiance also checks its managed examples at these three fixed paths for new schema keys. It only adds previously unoffered keys as commented assignments, without rewriting any existing value, whitespace or comments. Missing or commented keys continue to inherit the currently built-in defaults. To override a new option, copy its assignment to the document root (before the [meta] table) and uncomment it. Keep the generated schema inventory comments so Radiance remembers which keys have already been offered, even if you remove an override or hint. Files created by the user at other paths are not modified; old examples are adopted only if their exact shipped content can be verified. Otherwise they remain read-only to the automatic updater and inherit missing values as usual. To adopt an edited, valid example at one of the three fixed paths, explicitly run radiance --export-presentation-examples --adopt-existing. This advertises its currently missing keys once, without changing active overrides; future updates only advertise newly introduced keys. Remove a managed example to regenerate it from the current defaults.

## Create a language

1. Copy or rename locales/custom-en.toml to a unique filename, such as fr.toml or pt-br.toml. Use lowercase ASCII letters, digits, hyphens or underscores; do not use en, es or system.
2. Edit the translated values, not the keys. Preserve named placeholders such as {count} and {path}, and the number of entries in each array. Missing keys use English. Unknown keys or invalid values are rejected.
3. Optionally add or edit the metadata table at the end of the file:

    [meta]
    name = "Français"
    group_separator = " "
    decimal_separator = ","
    history_date_pattern = "%d/%m/%y %H:%M"

The filename stem is the stable identifier; meta.name only changes the displayed name. Without a name, Radiance uses the filename stem. The date_pattern translation key controls the full date format. Use strftime directives suitable for formatting: for example, `%:z` displays the UTC offset. Parsing-only directives such as `%#z` are not supported.

## Create a theme

1. Copy themes/custom-dark.toml or themes/custom-light.toml to a unique lowercase filename, such as ocean.toml. Do not use dark, light or system.
2. Edit the flat semantic color roles using #RRGGBB values (for example, background = "#1e181c"). Missing roles inherit the base palette.
3. Optionally include metadata after the color roles:

    [meta]
    name = "Ocean"
    base = "dark"

The base is dark or light. If absent, the background color determines the base when supplied; otherwise Radiance uses the system appearance. The System choice follows the operating system; an explicit theme remains selected.

## Apply changes

Open Settings, choose the language under General or the palette under Theme, and use the refresh control to load newly created or edited files. The lists display their names, while preferences retain stable filename identifiers. Radiance validates resources and ignores invalid files without replacing the built-ins or editing your files.
