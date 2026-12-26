//! Event-driven AT-SPI publication for a window's visible semantic tree.
//!
//! The application owns layout, node identity, focus and action policy. This
//! adapter has no access to widgets or application state.

pub mod broker;
mod foreign;
mod native;
mod snapshot;

pub use foreign::{
    ForeignAnchor, ForeignAttach, ForeignPrepare, ForeignPublicBus, ForeignPublicRef,
    ForeignRetirement,
};
pub use native::{Adapter, Events};
pub use snapshot::{Action, Bounds, Node, NumericValue, Role, Snapshot};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activation {
    pub generation: u64,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub generation: u64,
    pub epoch: u64,
    pub target: u64,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Activation(Activation),
    Action(Request),
}
