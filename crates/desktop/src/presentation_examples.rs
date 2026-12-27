//! Publish editable examples and append new options without replacing user files.
use radiance_desktop::i18n::{Language, render};
use radiance_platform::{dirs, fs as native_fs};
use radiance_presentation::examples::Example;
use std::{
    io,
    path::{Path, PathBuf},
};

pub(crate) fn export(adopt_existing: bool) -> io::Result<()> {
    let root = dirs::config_dir()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no absolute XDG configuration directory",
            )
        })?
        .join("radiance");
    let report = export_to_mode(&root, adopt_existing)?;
    let language = Language::system();
    let catalog = language.catalog();
    for path in report.created {
        println!(
            "{}",
            render(
                catalog.desktop_cli_example_created.as_ref(),
                &[("path", &path.to_string_lossy())]
            )
        );
    }
    for path in report.updated {
        println!(
            "{}",
            render(
                catalog.desktop_cli_example_updated.as_ref(),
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

fn exact_seed_prefix(example: Example, source: &str) -> Option<usize> {
    let seed = example.seed();
    if source.starts_with(&seed) {
        return Some(seed.len());
    }
    let (length, digest) = example.prior_seed();
    let prefix = source.get(..length)?;
    (native_fs::sha256_hex(prefix.as_bytes()) == digest).then_some(length)
}

pub(crate) fn export_to(root: &Path) -> io::Result<Vec<PathBuf>> {
    export_to_mode(root, false).map(|report| report.created)
}

#[derive(Default)]
struct ExportReport {
    created: Vec<PathBuf>,
    updated: Vec<PathBuf>,
}

fn export_to_mode(root: &Path, adopt_existing: bool) -> io::Result<ExportReport> {
    native_fs::create_private_directories(root)?;
    let directory = native_fs::OwnedDirectory::open(root)?;
    let mut report = ExportReport::default();
    let mut first_error = None;
    for (relative, source) in radiance_presentation::examples::TEMPLATES {
        let path = root.join(relative);
        let result = (|| {
            let (child, name) = relative
                .split_once('/')
                .map_or((None, relative), |(child, name)| (Some(child), name));
            let child = child.map(|name| directory.child(name)).transpose()?;
            let parent = child.as_ref().unwrap_or(&directory);
            if parent.publish_new(name, source)? {
                report.created.push(path.clone());
                return Ok::<_, io::Error>(());
            }
            if let Some(example) = Example::at(relative)
                && parent.append_if(name, example.limit(), |text| {
                    example
                        .additions(text, || exact_seed_prefix(example, text))
                        .or_else(|| {
                            adopt_existing
                                .then(|| example.adopt_existing(text))
                                .flatten()
                        })
                })?
            {
                report.updated.push(path.clone());
            }
            Ok(())
        })();
        if let Err(error) = result {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(report), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "radiance-presentation-examples-{}-{}",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn examples_are_exact_sources_and_never_replace_user_files() {
        let fixture = Fixture::new();
        assert_eq!(export_to(&fixture.0).unwrap().len(), 4);
        for (relative, source) in radiance_presentation::examples::files() {
            assert_eq!(
                fs::read_to_string(fixture.0.join(relative)).unwrap(),
                source
            );
        }
        let selection = fixture.0.join("locales/custom-en.toml");
        fs::write(&selection, "user edited").unwrap();
        assert!(
            !native_fs::OwnedDirectory::open(&fixture.0.join("locales"))
                .unwrap()
                .publish_new("custom-en.toml", || panic!(
                    "existing files need no template"
                ))
                .unwrap()
        );
        assert!(export_to(&fixture.0).unwrap().is_empty());
        assert_eq!(fs::read_to_string(&selection).unwrap(), "user edited");
        fs::remove_file(&selection).unwrap();
        let other = fixture.0.join("unrelated");
        fs::write(&other, "original").unwrap();
        std::os::unix::fs::symlink(&other, &selection).unwrap();
        assert!(export_to(&fixture.0).is_err());
        assert_eq!(fs::read_to_string(other).unwrap(), "original");
    }

    #[test]
    fn managed_example_adopts_exact_seed_but_never_follows_hardlinks() {
        let fixture = Fixture::new();
        export_to(&fixture.0).unwrap();
        let selection = fixture.0.join("themes/custom-dark.toml");
        let seed = Example::Dark.seed();
        fs::write(&selection, &seed).unwrap();
        let other = fixture.0.join("other.toml");
        fs::hard_link(&selection, &other).unwrap();
        assert!(export_to(&fixture.0).unwrap().is_empty());
        assert_eq!(fs::read_to_string(&other).unwrap(), seed);
        fs::remove_file(other).unwrap();
        assert!(export_to(&fixture.0).unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(&selection).unwrap(),
            Example::Dark.generated()
        );
        let edited = seed.replace("Custom Dark", "My Dark");
        fs::write(&selection, &edited).unwrap();
        assert!(export_to(&fixture.0).unwrap().is_empty());
        assert_eq!(fs::read_to_string(&selection).unwrap(), edited);
    }
    #[test]
    fn no_op_is_idempotent_and_adoption_only_touches_fixed_examples() {
        let fixture = Fixture::new();
        export_to(&fixture.0).unwrap();
        let baseline = radiance_presentation::examples::files();
        let started = std::time::Instant::now();
        for _ in 0..16 {
            let report = export_to_mode(&fixture.0, false).unwrap();
            assert!(report.created.is_empty() && report.updated.is_empty());
        }
        eprintln!(
            "Mean no-op presentation export: {:?}",
            started.elapsed() / 16
        );
        for (relative, source) in baseline {
            assert_eq!(
                fs::read_to_string(fixture.0.join(relative)).unwrap(),
                source
            );
        }

        let managed = fixture.0.join("themes/custom-dark.toml");
        let independent = fixture.0.join("themes/ocean.toml");
        let user = "# A sparse theme\n[meta]\nname = \"Ocean\"\nbase = \"dark\"\n";
        fs::write(&managed, user).unwrap();
        fs::write(&independent, user).unwrap();
        assert!(
            export_to_mode(&fixture.0, false)
                .unwrap()
                .updated
                .is_empty()
        );
        assert_eq!(fs::read_to_string(&managed).unwrap(), user);
        let report = export_to_mode(&fixture.0, true).unwrap();
        assert_eq!(report.updated.as_slice(), std::slice::from_ref(&managed));
        let adopted = fs::read_to_string(&managed).unwrap();
        assert!(adopted.starts_with(user) && adopted.contains("# background = "));
        assert_eq!(fs::read_to_string(&independent).unwrap(), user);
        assert!(export_to_mode(&fixture.0, true).unwrap().updated.is_empty());
    }

    #[test]
    fn publication_preserves_a_destination_created_during_render() {
        let fixture = Fixture::new();
        let dir = native_fs::OwnedDirectory::open(&fixture.0).unwrap();
        let path = fixture.0.join("shared.toml");
        assert!(
            !dir.publish_new("shared.toml", || {
                fs::write(&path, "editor version").unwrap();
                "new example".into()
            })
            .unwrap()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "editor version");
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
        assert!(dir.publish_new("fresh.toml", || "new".into()).unwrap());
        let file = fs::metadata(fixture.0.join("fresh.toml")).unwrap();
        assert_eq!(native_fs::link_count(&file), 1);
        assert_eq!(native_fs::unix_mode(&file) & 0o777, 0o600);
    }

    #[test]
    fn append_skips_an_already_locked_file() {
        let fixture = Fixture::new();
        let dir = native_fs::OwnedDirectory::open(&fixture.0).unwrap();
        let path = fixture.0.join("file.toml");
        fs::write(&path, "original").unwrap();
        let lock = fs::File::open(&path).unwrap();
        lock.lock().unwrap();
        assert!(
            !dir.append_if("file.toml", 1024, |_| panic!("must not plan while locked"))
                .unwrap()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        drop(lock);
        assert!(
            dir.append_if("file.toml", 1024, |_| Some("\n# update".into()))
                .unwrap()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "original\n# update");
    }

    #[test]
    fn append_rechecks_file_identity_and_editor_changes() {
        let fixture = Fixture::new();
        let dir = native_fs::OwnedDirectory::open(&fixture.0).unwrap();
        let path = fixture.0.join("file.toml");
        let renamed = fixture.0.join("old.toml");
        fs::write(&path, "old").unwrap();
        assert!(
            !dir.append_if("file.toml", 1024, |_| {
                fs::rename(&path, &renamed).unwrap();
                fs::write(&path, "new").unwrap();
                Some("\n# append".into())
            })
            .unwrap()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "old");
        assert!(
            !dir.append_if("file.toml", 1024, |_| {
                fs::write(&path, "editor").unwrap();
                Some("\n# append".into())
            })
            .unwrap()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "editor");
    }
}
