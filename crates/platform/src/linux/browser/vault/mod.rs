//! Key custody and encrypted browser storage on Linux.
mod keys;
mod record;
pub use record::{OVERHEAD, open_record, read_private_record, reject_legacy, seal_record};

mod filesystem;
pub(super) use filesystem::MountedVault;

mod retirement;
pub(super) use retirement::retire;
pub use retirement::{VaultActivity, begin_vault_operation, drain_pending_vaults, vaults_drained};
