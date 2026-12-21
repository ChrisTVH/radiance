#![forbid(unsafe_code)]

mod confirmed;
mod file_identity;
mod partial;
mod recovery;

#[cfg(test)]
mod tests;

pub use confirmed::ConfirmedFile;
pub use partial::PartialFile;
pub use recovery::{
    RecoverablePartial, Recovery, SourceMismatch, discard_checkpoint, discard_confirmed_checkpoint,
    discard_empty_checkpoint,
};
