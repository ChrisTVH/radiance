pub(crate) mod browser_issue;
pub(crate) mod files;
pub(crate) mod notifications;
pub(crate) mod tray;
pub(crate) mod tray_icons;
pub(crate) mod worker;

/// Redacted reason for the last attempt; contains no remote response data
/// except an HTTP status code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Diagnostic {
    HttpStatus(u16),
    Timeout,
    ConnectionInterrupted,
    RequestFailed,
    ProxyConfiguration,
    MissingProxyCredentials,
    SourceChanged,
    InvalidResponse,
    Storage,
    LocalState,
    BrowserStorage(browser_issue::BrowserIssue),
    QuotaWarning,
    QuotaReached,
}
