pub(crate) mod files;
pub(crate) mod worker;

/// Redacted reason for the last attempt; contains no remote response data
/// except an HTTP status code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Diagnostic {
    HttpStatus(u16),
    Timeout,
    ConnectionInterrupted,
    RequestFailed,
    SourceChanged,
    InvalidResponse,
    Storage,
    QuotaWarning,
    QuotaReached,
}
