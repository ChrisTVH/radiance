//! Unix in-place application handoff used by the Linux desktop backend.
pub mod ipc;

use std::{env, io, os::unix::process::CommandExt, path::Path, process::Command};

/// Replace this process with a command for the current executable, returning only on error.
pub fn exec_current(command_for: impl FnOnce(&Path) -> Command) -> io::Error {
    match env::current_exe() {
        Ok(program) => command_for(&program).exec(),
        Err(error) => error,
    }
}
