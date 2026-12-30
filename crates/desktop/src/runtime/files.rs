use radiance_storage::{ConfirmedFile, discard_checkpoint, discard_confirmed_checkpoint};
use std::path::Path;

/// Absence is the only filesystem observation that authorizes a metadata-only
/// removal. In particular, unreadable paths and broken symlinks are not absent.
pub(crate) fn require_absent(path: &Path) -> std::io::Result<()> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(std::io::Error::other("download data still exists")),
    }
}

pub(crate) fn discard_data(
    journal: Option<&Path>,
    target: &Path,
    retained: Option<&Path>,
    published: bool,
    confirmed: Option<ConfirmedFile>,
) -> std::io::Result<()> {
    if published && confirmed.is_none() {
        require_absent(target)?;
        if let Some(path) = retained {
            require_absent(path)?;
        }
    }
    if let Some(journal) = journal {
        // Explicit removal may migrate a legacy protected journal, but a
        // missing/wrong credential cannot authorize deletion of its data.
        if radiance_desktop::resume::Profile::protected_journal(journal)? {
            radiance_storage::authenticate_protected_checkpoint(journal)?;
        }
        let discarded = if published {
            discard_confirmed_checkpoint(journal, target, confirmed.as_ref())?
        } else {
            discard_checkpoint(journal, target, false)?
        };
        if discarded {
            return Ok(());
        }
    }
    if published {
        if let Some(file) = confirmed {
            file.remove()?;
        } else {
            // Never remove a completed file that was not present when the dialog opened.
            require_absent(target)?;
        }
    } else if let Some(path) = retained {
        if let Some(journal) = journal
            && radiance_storage::discard_recorded_partial(journal, target, path)?
        {
            return Ok(());
        }
        let same_directory = path.parent().zip(target.parent()).is_some_and(|(a, b)| {
            a == b
                || a.canonicalize()
                    .ok()
                    .zip(b.canonicalize().ok())
                    .is_some_and(|(a, b)| a == b)
        });
        let is_owned_partial = path != target
            && same_directory
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".radiance-") && name.ends_with(".part"));
        if !is_owned_partial {
            return Err(std::io::Error::other("unrecognized partial path"));
        }
        if let Some(file) = ConfirmedFile::capture(path)? {
            file.remove()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use radiance_desktop::resume::Profile;
    use radiance_storage::PartialFile;
    use std::{fs, io::Write, time::SystemTime};

    #[test]
    fn a_completed_download_with_a_journal_still_needs_confirmation() {
        let suffix = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder = std::env::temp_dir().join(format!(
            "radiance-confirm-delete-{}-{suffix}",
            std::process::id()
        ));
        let profile = Profile::open(&folder).unwrap();
        let target = folder.join("fixture.bin");
        let journal = profile.journal(1);
        let mut transfer = PartialFile::create(&target)
            .unwrap()
            .enroll(&journal, "https://example.test/file", "\"stable\"", 3)
            .unwrap();
        transfer.write_all(b"abc").unwrap();
        transfer.publish().unwrap();

        assert!(discard_data(Some(&journal), &target, None, true, None).is_err());
        assert!(journal.is_file());
        assert_eq!(fs::read(&target).unwrap(), b"abc");

        let confirmed = ConfirmedFile::capture(&target).unwrap();
        discard_data(Some(&journal), &target, None, true, confirmed).unwrap();
        assert!(!journal.exists());
        assert!(!target.exists());
        fs::remove_dir_all(folder).unwrap();
    }
}
