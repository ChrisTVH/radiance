#[path = "build/catalog.rs"]
mod catalog;
#[path = "build/palette.rs"]
mod palette;

use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR"));
    let mut catalogs = String::new();
    catalog::append_schema(&PathBuf::from("locales/en.toml"), &mut catalogs)
        .expect("english catalog schema");
    for (locale, name) in [("en", "EN"), ("es", "ES")] {
        let path = PathBuf::from(format!("locales/{locale}.toml"));
        println!("cargo:rerun-if-changed={}", path.display());
        catalog::append_catalog(&path, name, &mut catalogs)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }
    fs::write(out.join("catalogs.rs"), catalogs).expect("write generated catalogs");
    let mut palettes = String::new();
    for (theme, name) in [("dark", "DARK"), ("light", "LIGHT")] {
        let path = PathBuf::from(format!("themes/{theme}.toml"));
        println!("cargo:rerun-if-changed={}", path.display());
        palette::append_palette(&path, name, &mut palettes)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }
    fs::write(out.join("palettes.rs"), palettes).expect("write generated palettes");
}
