use std::{fmt::Write as _, fs, path::Path};

pub fn append_palette(
    path: &Path,
    name: &str,
    output: &mut String,
) -> Result<(), Box<dyn std::error::Error>> {
    let table = toml::from_str::<toml::Table>(&fs::read_to_string(path)?)?;
    writeln!(output, "pub(super) const {name}: Colors = Colors {{")?;
    for (role, value) in table {
        if !role.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            || !role
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(format!("invalid color role {role:?}").into());
        }
        let hex = value
            .as_str()
            .and_then(|s| s.strip_prefix('#'))
            .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| format!("{role}: expected #RRGGBB"))?;
        let color = u32::from_str_radix(hex, 16)?;
        writeln!(output, "{role}: rgb(0x{color:06x}),")?;
    }
    // Rust checks the exact role names and completeness against Colors.
    writeln!(output, "}};")?;
    Ok(())
}
