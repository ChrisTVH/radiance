//! Key custody and encrypted browser storage on Linux.
mod keys;
mod record;
pub use keys::{KeyringError, check_keyring};
#[cfg(feature = "desktop")]
pub use record::check_record_key_presence;
pub use record::{
    OVERHEAD, RecordCipher, open_record, read_private_record, reject_legacy, seal_record,
};

mod filesystem;
pub(super) use filesystem::MountedVault;
#[cfg(feature = "desktop")]
pub(super) use filesystem::NATIVE_KEY_SCOPE;
#[cfg(all(feature = "browser-storage", feature = "desktop"))]
pub(super) use keys::delete_scoped;

mod retirement;
pub use retirement::{
    VaultActivity, begin_vault_operation, drain_pending_vaults, quiesce_vaults_for_process_exit,
    vault_operations_idle, vaults_drained,
};
pub(super) use retirement::{begin_vault_lease, retire};
