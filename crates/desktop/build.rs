use std::{
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

fn main() {
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    let mut generated = String::new();
    for (locale, name) in [("en", "EN"), ("es", "ES")] {
        let path = PathBuf::from(format!("locales/{locale}.toml"));
        println!("cargo:rerun-if-changed={}", path.display());
        append_catalog(&path, name, &mut generated)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }
    fs::write(out_dir.join("catalogs.rs"), generated).expect("write generated catalogs");
}

fn append_catalog(
    path: &Path,
    name: &str,
    output: &mut String,
) -> Result<(), Box<dyn std::error::Error>> {
    let table = toml::from_str::<toml::Table>(&fs::read_to_string(path)?)?;
    writeln!(output, "static {name}: Catalog = Catalog {{")?;
    for (key, value) in table {
        // A key becomes a Rust field name. Values are always emitted as escaped literals.
        if !key.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err(format!("invalid catalog key {key:?}").into());
        }
        match value {
            toml::Value::String(text) => writeln!(output, "{key}: {text:?},")?,
            toml::Value::Array(items) => {
                let strings = items
                    .iter()
                    .map(toml::Value::as_str)
                    .collect::<Option<Vec<_>>>();
                let strings = strings.ok_or_else(|| format!("{key}: expected a string array"))?;
                writeln!(output, "{key}: {strings:?},")?;
            }
            _ => return Err(format!("{key}: expected a string or string array").into()),
        }
    }
    // Rust checks the keys, types and fixed array lengths against Catalog.
    writeln!(output, "}};")?;
    Ok(())
}
