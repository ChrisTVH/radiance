#![forbid(unsafe_code)]

mod auth;
mod client;
mod error;
mod pac;
mod protocol;
mod proxy;
mod response;

pub use auth::{BasicChallenge, SiteCredentials};
pub use client::{
    BUILD_VERSION, BrowserRequestContext, DEFAULT_USER_AGENT, MAX_USER_AGENT_BYTES, RangeClient,
    RenewalBody, RenewedQuery, UserAgent, get, get_once, get_range, get_range_with_browser_context,
    get_range_with_credentials, get_range_with_proxy, get_range_with_user_agent,
    get_with_browser_context, get_with_credentials, get_with_proxy, get_with_user_agent,
    probe_filename, probe_filename_with_credentials, probe_filename_with_proxy,
};
pub use error::Error;
pub use pac::{fetch_pac_script, validate_pac_url};
pub use protocol::{filename::suggested_filename, url::server_key};
pub use proxy::{ManualRoute, ProxyCredentials, ProxyPolicy};
pub use response::Response;
