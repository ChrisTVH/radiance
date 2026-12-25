//! Export the built-in resources as editable examples without replacing user files.
use radiance_desktop::i18n::{Language, render};
use radiance_platform::{dirs, fs as native_fs};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(crate) fn export() -> io::Result<()> {
    let root = dirs::config_dir()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no absolute XDG configuration directory",
            )
        })?
        .join("radiance");
    let generated = export_to(&root)?;
    let language = Language::system();
    let catalog = language.catalog();
    for path in generated {
        println!(
            "{}",
            render(
                catalog.desktop_cli_example_created.as_ref(),
                &[("path", &path.to_string_lossy())]
            )
        );
    }
    println!(
        "{}",
        render(
            catalog.desktop_cli_example_location.as_ref(),
            &[("path", &root.to_string_lossy())]
        )
    );
    Ok(())
}

pub(crate) fn export_to(root: &Path) -> io::Result<Vec<PathBuf>> {
    native_fs::create_private_directories(root)?;
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "presentation root is not a directory",
        ));
    }
    let mut generated = Vec::new();
    let mut first_error = None;
    for (relative, source) in radiance_presentation::examples::TEMPLATES {
        let path = root.join(relative);
        let parent = path
            .parent()
            .expect("built-in example path has a directory");
        let result = (|| {
            native_fs::create_private_directories(parent)?;
            if !fs::symlink_metadata(parent)?.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "presentation directory is not a directory",
                ));
            }
            publish_new(&path, source)
        })();
        match result {
            Ok(true) => generated.push(path),
            Ok(false) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    first_error.map_or(Ok(generated), Err)
}

// Stage beside the target, then publish a complete file without replacement.
fn publish_new(path: &Path, source: fn() -> String) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => return Ok(false),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "example target is not a regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let parent = path.parent().expect("built-in example has directory");
    let (temp, mut file) = loop {
        let candidate = parent.join(format!(
            ".radiance-example-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        match native_fs::create_new_private(&candidate) {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let identity = native_fs::FileIdentity::from_metadata(&file.metadata()?);
    let result = (|| {
        file.write_all(source().as_bytes())?;
        file.sync_all()?;
        match fs::hard_link(&temp, path) {
            Ok(()) => Ok(true),
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    && fs::symlink_metadata(path)?.is_file() =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    })();
    drop(file);
    if identity.matches(&temp) {
        fs::remove_file(temp)?;
    }
    if result.is_ok() {
        native_fs::sync_directory(parent)?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_are_exact_sources_and_never_replace_user_files() {
        let root = std::env::temp_dir().join(format!(
            "radiance-presentation-examples-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Fixture(root);
        assert_eq!(export_to(&fixture.0).unwrap().len(), 4);
        for (relative, source) in radiance_presentation::examples::files() {
            assert_eq!(
                fs::read_to_string(fixture.0.join(relative)).unwrap(),
                source
            );
        }
        let selection = fixture.0.join("locales/custom-en.toml");
        fs::write(&selection, "user edited").unwrap();
        assert!(!publish_new(&selection, || panic!("existing files need no template")).unwrap());
        assert!(export_to(&fixture.0).unwrap().is_empty());
        assert_eq!(fs::read_to_string(&selection).unwrap(), "user edited");
        fs::remove_file(&selection).unwrap();
        let other = fixture.0.join("unrelated");
        fs::write(&other, "original").unwrap();
        std::os::unix::fs::symlink(&other, &selection).unwrap();
        assert!(export_to(&fixture.0).is_err());
        assert_eq!(fs::read_to_string(other).unwrap(), "original");
    }
}
