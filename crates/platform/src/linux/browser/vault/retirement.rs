//! Keep the profile lock until a normal unmount confirms that the vault closed.
use super::MountedVault;
use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

static OPERATIONS: AtomicUsize = AtomicUsize::new(0);
static LEASES: AtomicUsize = AtomicUsize::new(0);
static CLEANUP: Mutex<Cleanup> = Mutex::new(Cleanup {
    pending: Vec::new(),
    running: false,
    closing: 0,
    quiescing: false,
});

/// An activity guard for either opening a vault or owning its mounted lease.
/// Open operations may outlive a cancelled GTK future and must finish before
/// the native host can exit. A retained lease has a different drain policy.
#[derive(Debug)]
pub struct VaultActivity(&'static AtomicUsize);
impl Drop for VaultActivity {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
pub fn begin_vault_operation() -> VaultActivity {
    OPERATIONS.fetch_add(1, Ordering::SeqCst);
    VaultActivity(&OPERATIONS)
}
pub(in super::super) fn begin_vault_lease() -> VaultActivity {
    LEASES.fetch_add(1, Ordering::SeqCst);
    VaultActivity(&LEASES)
}
pub fn vault_operations_idle() -> bool {
    OPERATIONS.load(Ordering::SeqCst) == 0
}

struct Pending {
    vault: MountedVault,
    _activity: VaultActivity,
}
struct Cleanup {
    pending: Vec<Pending>,
    running: bool,
    closing: usize,
    quiescing: bool,
}
fn registry() -> std::sync::MutexGuard<'static, Cleanup> {
    CLEANUP
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// A normal unmount helper must finish while its exclusive lock is still
// held. Quiescing for process exit may not race a new unmount attempt.
struct Closing;
impl Closing {
    fn begin(state: &mut Cleanup) -> Option<Self> {
        if state.quiescing {
            return None;
        }
        state.closing += 1;
        Some(Self)
    }
}
impl Drop for Closing {
    fn drop(&mut self) {
        registry().closing -= 1;
    }
}

pub(in super::super) fn retire(vault: MountedVault, activity: VaultActivity) {
    let pending = Pending {
        vault,
        _activity: activity,
    };
    let closing = Closing::begin(&mut registry());
    if let Some(closing) = closing
        && pending.vault.try_close().is_ok()
    {
        drop(pending);
        drop(closing);
        return;
    }
    registry().pending.push(pending);
    start_worker();
}

fn start_worker() {
    let mut state = registry();
    if state.quiescing || state.running || state.pending.is_empty() {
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
        let (pending, closing) = {
            let mut state = registry();
            if state.pending.is_empty() || state.quiescing {
                state.running = false;
                return;
            }
            let closing = Closing::begin(&mut state).expect("retirement not quiescing");
            (state.pending.remove(0), closing)
        };
        if pending.vault.try_close().is_err() {
            registry().pending.push(pending);
            drop(closing);
            thread::sleep(Duration::from_millis(150));
        } else {
            // Successful close drops Pending, releasing the lock only after
            // the mount disappeared and the unmount helper has exited.
            drop(pending);
            drop(closing);
        }
    }
}

/// Used only by a permanently retiring native host after all downloads and
/// opening workers have stopped. The process is about to exit, but no
/// normal unmount helper may outlive the ownership of its exclusive lock.
/// Pending leases and locks remain held until process exit; no successful
/// drain is claimed. A later opener can recover the verified stale mount.
pub fn quiesce_vaults_for_process_exit() -> bool {
    let mut state = registry();
    if !vault_operations_idle() || state.closing != 0 {
        return false;
    }
    state.quiescing = true;
    true
}

/// Nonblocking host-drain predicate: catches both still-live WebKit leases and
/// mounts waiting for the native network process to close its files.
pub fn vaults_drained() -> bool {
    start_worker();
    vault_operations_idle() && LEASES.load(Ordering::SeqCst) == 0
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
