//! Keep the profile lock until a normal unmount confirms that the vault closed.
use super::MountedVault;
use std::{
    fs::File,
    io,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

static ACTIVITIES: AtomicUsize = AtomicUsize::new(0);
static CLEANUP: Mutex<Cleanup> = Mutex::new(Cleanup {
    pending: Vec::new(),
    running: false,
});

/// A live lease or an in-flight operation which may create one. In the native
/// host, acquire this before scheduling a background profile-open worker.
#[derive(Debug)]
pub struct VaultActivity(());
impl Drop for VaultActivity {
    fn drop(&mut self) {
        ACTIVITIES.fetch_sub(1, Ordering::SeqCst);
    }
}
pub fn begin_vault_operation() -> VaultActivity {
    ACTIVITIES.fetch_add(1, Ordering::SeqCst);
    VaultActivity(())
}

struct Pending {
    vault: MountedVault,
    // Preserve the exclusive filesystem lock and the activity guard until
    // every native handle is released and an ordinary unmount succeeds.
    _lock: File,
    _activity: VaultActivity,
}
struct Cleanup {
    pending: Vec<Pending>,
    running: bool,
}
fn registry() -> std::sync::MutexGuard<'static, Cleanup> {
    CLEANUP
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(in super::super) fn retire(vault: MountedVault, lock: File, activity: VaultActivity) {
    let pending = Pending {
        vault,
        _lock: lock,
        _activity: activity,
    };
    if pending.vault.try_close().is_ok() {
        return;
    }
    registry().pending.push(pending);
    start_worker();
}

fn start_worker() {
    let mut state = registry();
    if state.running || state.pending.is_empty() {
        return;
    }
    state.running = true;
    if thread::Builder::new()
        .name("radiance-vault-retirement".into())
        .spawn(worker)
        .is_err()
    {
        // Never release locks on a spawn failure. The next status check will
        // retry starting the worker, and the host cannot report Drained yet.
        state.running = false;
    }
}
fn worker() {
    loop {
        let pending = {
            let mut state = registry();
            if state.pending.is_empty() {
                state.running = false;
                return;
            }
            state.pending.remove(0)
        };
        if pending.vault.try_close().is_err() {
            registry().pending.push(pending);
            thread::sleep(Duration::from_millis(150));
        }
        // Successful close drops Pending, releasing the lock only after the
        // mount disappeared. Failed closes are never forced or detached.
    }
}

/// Nonblocking host-drain predicate: catches both still-live WebKit leases and
/// mounts waiting for the native network process to close its files.
pub fn vaults_drained() -> bool {
    start_worker();
    ACTIVITIES.load(Ordering::SeqCst) == 0
}

/// For non-GTK callers and synthetic test cleanup after native refs are gone.
/// GTK presentation must poll `vaults_drained` in its own event loop instead.
pub fn drain_pending_vaults(timeout: Duration) -> io::Result<()> {
    let start = Instant::now();
    while !vaults_drained() {
        if start.elapsed() >= timeout {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Browser vaults are still closing; their exclusive locks remain held",
            ));
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}
