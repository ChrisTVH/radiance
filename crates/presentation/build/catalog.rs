use std::{fmt::Write as _, fs, path::Path};

fn load(path: &Path) -> Result<toml::Table, Box<dyn std::error::Error>> {
    let table = toml::from_str::<toml::Table>(&fs::read_to_string(path)?)?;
    for (key, value) in &table {
        if !key.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(format!("invalid catalog key {key:?}").into());
        }
        match value {
            toml::Value::String(_) => {}
            toml::Value::Array(items)
                if !items.is_empty() && items.iter().all(|item| item.as_str().is_some()) => {}
            _ => return Err(format!("{key}: expected a string or nonempty string array").into()),
        }
    }
    Ok(table)
}

// The English source is the schema. Generate the typed fields, accepted keys,
// fallback loader and wire field iterator from that single source.
pub fn append_schema(path: &Path, out: &mut String) -> Result<(), Box<dyn std::error::Error>> {
    let table = load(path)?;
    writeln!(
        out,
        "#[derive(Clone, Debug, PartialEq, Eq)]\npub struct Catalog {{"
    )?;
    for (key, value) in &table {
        match value {
            toml::Value::String(_) => writeln!(out, "pub {key}: LocalizedText,")?,
            toml::Value::Array(items) => {
                writeln!(out, "pub {key}: [LocalizedText; {}],", items.len())?
            }
            _ => unreachable!(),
        }
    }
    let mut fields: Vec<_> = table
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_array().map_or(0, Vec::len)))
        .collect();
    fields.sort_unstable_by_key(|(name, _)| *name);
    writeln!(
        out,
        "}}\n#[cfg(feature = \"serde\")]\nconst FIELDS: &[(&str, usize)] = &{fields:?};"
    )?;
    // Populate a fully initialized catalog, so failures have a single cleanup
    // path rather than a different partially initialized value for every key.
    writeln!(
        out,
        "impl Catalog {{\nfn from_partial(table: &toml::Table) -> Result<Self, CatalogError> {{\nlet mut catalog = EN.clone();\nfor (key, value) in table {{\nmatch key.as_str() {{"
    )?;
    for (key, value) in &table {
        match value {
            toml::Value::String(_) => writeln!(
                out,
                "{key:?} => catalog.{key} = read_text(key, value, EN.{key}.as_ref())?,"
            )?,
            toml::Value::Array(_) => writeln!(
                out,
                "{key:?} => catalog.{key} = read_array(key, value, &EN.{key})?,"
            )?,
            _ => unreachable!(),
        }
    }
    writeln!(
        out,
        "_ => return Err(CatalogError::UnknownKey(key.clone())),\n}}\n}}\nOk(catalog)\n}}"
    )?;
    // A uniform iterator avoids generating a huge Serde struct visitor and
    // preserves the readable, keyed wire format in both hosts.
    writeln!(
        out,
        "#[cfg(feature = \"serde\")]\nfn wire_fields(&self) -> [(&'static str, WireValueRef<'_>); {}] {{\n[",
        table.len()
    )?;
    for (key, value) in &table {
        match value {
            toml::Value::String(_) => {
                writeln!(out, "({key:?}, WireValueRef::Text(self.{key}.as_ref())),")?
            }
            toml::Value::Array(_) => writeln!(out, "({key:?}, WireValueRef::Array(&self.{key})),")?,
            _ => unreachable!(),
        }
    }
    writeln!(out, "]\n}}\n}}")?;
    Ok(())
}

pub fn append_catalog(
    path: &Path,
    name: &str,
    output: &mut String,
) -> Result<(), Box<dyn std::error::Error>> {
    let table = load(path)?;
    writeln!(output, "static {name}: Catalog = Catalog {{")?;
    for (key, value) in table {
        match value {
            toml::Value::String(text) => writeln!(output, "{key}: Cow::Borrowed({text:?}),")?,
            toml::Value::Array(items) => {
                write!(output, "{key}: [")?;
                for item in items {
                    writeln!(
                        output,
                        "Cow::Borrowed({:?}),",
                        item.as_str().expect("checked string")
                    )?;
                }
                writeln!(output, "],")?;
            }
            _ => unreachable!(),
        }
    }
    // Rust checks keys, types and fixed array lengths against the English schema.
    writeln!(output, "}};")?;
    Ok(())
}
