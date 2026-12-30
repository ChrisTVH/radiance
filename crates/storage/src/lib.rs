#![forbid(unsafe_code)]

mod confirmed;
mod file_identity;
#[cfg(all(feature = "protected-journals", target_os = "linux"))]
mod native_publication;
mod partial;
mod recovery;
mod unverified;

#[cfg(test)]
mod tests;

pub use confirmed::ConfirmedFile;
#[cfg(all(feature = "protected-journals", target_os = "linux"))]
pub use native_publication::{
    NativePublication, discard_missing_native_publication, discard_native_publication,
    publish_native_response, recover_native_publication, verify_completed_native_publication,
};
pub use partial::PartialFile;
pub use recovery::{
    PartsVerification, PreparedCheckpoint, RecoverablePartial, Recovery, RecoveryHint,
    RenewalSample, SampledRenewal, SourceMismatch, StorageMode, authenticate_protected_checkpoint,
    checkpoint_is_protected, checkpoint_requires_authentication, discard_checkpoint,
    discard_confirmed_checkpoint, discard_confirmed_protected_publication,
    discard_empty_checkpoint, discard_missing_protected_publication, inspect_protected_checkpoint,
    inspect_storage_mode,
};
pub use unverified::discard_recorded_partial;
