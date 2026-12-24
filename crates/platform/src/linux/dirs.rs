//! Directory discovery and file name conventions for Linux.
use std::{
    env,
    ffi::{OsStr, OsString},
    path::PathBuf,
};

/// The current user's home directory, if absolute.
pub fn home_dir() -> Option<PathBuf> {
    env::home_dir().filter(|path| path.is_absolute())
}

/// The top of the Linux directory hierarchy.
pub fn root_dir() -> PathBuf {
    PathBuf::from("/")
}

/// The per-user XDG configuration base directory, without an application suffix.
pub fn config_dir() -> Option<PathBuf> {
    config_dir_from(env::var_os("XDG_CONFIG_HOME"), || env::var_os("HOME"))
}

pub(super) fn config_dir_from(
    xdg: Option<OsString>,
    home: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    xdg_base(xdg, home, ".config")
}

/// The per-user XDG persistent state base directory, without an application suffix.
pub fn state_dir() -> Option<PathBuf> {
    state_dir_from(env::var_os("XDG_STATE_HOME"), || env::var_os("HOME"))
}

fn state_dir_from(
    xdg: Option<OsString>,
    home: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    xdg_base(xdg, home, ".local/state")
}

fn xdg_base(
    xdg: Option<OsString>,
    home: impl FnOnce() -> Option<OsString>,
    suffix: &str,
) -> Option<PathBuf> {
    xdg.map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(suffix))
        })
}

/// Whether Linux file browsers normally hide a name by convention.
pub fn is_hidden_name(name: &OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_base_prefers_absolute_xdg_and_falls_back_to_absolute_home() {
        assert_eq!(
            state_dir_from(Some("/data/state".into()), || unreachable!()),
            Some(PathBuf::from("/data/state"))
        );
        assert_eq!(
            state_dir_from(Some("relative".into()), || Some("/users/example".into())),
            Some(PathBuf::from("/users/example/.local/state"))
        );
        assert_eq!(state_dir_from(None, || Some("relative".into())), None);
    }

    #[test]
    fn treats_only_leading_dot_as_hidden() {
        assert!(is_hidden_name(OsStr::new(".hidden")));
        assert!(!is_hidden_name(OsStr::new("name.ext")));
    }
}
