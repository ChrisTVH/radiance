#![forbid(unsafe_code)]

mod auth;
mod client;
mod error;
mod protocol;
mod response;

pub use auth::{BasicChallenge, SiteCredentials};
pub use client::{
    BUILD_VERSION, DEFAULT_USER_AGENT, MAX_USER_AGENT_BYTES, RangeClient, UserAgent, get,
    get_range, get_range_with_credentials, get_range_with_user_agent, get_with_credentials,
    get_with_user_agent, probe_filename, probe_filename_with_credentials,
};
pub use error::Error;
pub use protocol::{filename::suggested_filename, url::server_key};
pub use response::Response;
