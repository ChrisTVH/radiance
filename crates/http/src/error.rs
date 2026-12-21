use std::{error::Error as StdError, fmt, io};

use reqwest::{blocking::Response as HttpResponse, header};

use crate::auth::{self, BasicChallenge};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidUrl,
    ClientSetup,
    ProxyConfiguration,
    MissingProxyCredentials,
    RequestFailed,
    RequestInterrupted,
    RetryLater(u16),
    TimedOut,
    UnexpectedStatus(u16),
    BasicAuthenticationRequired(BasicChallenge),
    UnsupportedEncoding,
    InvalidFraming,
    RepresentationChanged,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => f.write_str("expected an HTTP(S) URL without credentials"),
            Self::ClientSetup => f.write_str("could not initialize HTTP client"),
            Self::ProxyConfiguration => f.write_str("invalid proxy configuration"),
            Self::MissingProxyCredentials => f.write_str("proxy credentials are required"),
            Self::RequestFailed => f.write_str("HTTP request failed"),
            Self::RequestInterrupted => f.write_str("HTTP request was interrupted"),
            Self::RetryLater(status) => write!(f, "HTTP server asked to retry later ({status})"),
            Self::TimedOut => f.write_str("HTTP operation timed out"),
            Self::UnexpectedStatus(status) => write!(f, "unexpected HTTP status {status}"),
            Self::BasicAuthenticationRequired(_) => {
                f.write_str("site requests Basic authentication")
            }
            Self::UnsupportedEncoding => f.write_str("unexpected response content encoding"),
            Self::InvalidFraming => f.write_str("invalid or ambiguous HTTP message framing"),
            Self::RepresentationChanged => f.write_str("HTTP representation changed"),
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn response_status(response: &HttpResponse) -> Error {
    let status = response.status().as_u16();
    if let Some(challenge) = auth::challenge(response) {
        return Error::BasicAuthenticationRequired(challenge);
    }
    // The desktop retry schedule does not interpret Retry-After. Do not retry
    // automatically when throttled or when the service asks us to wait.
    if status == 429 || (status == 503 && response.headers().contains_key(header::RETRY_AFTER)) {
        Error::RetryLater(status)
    } else {
        Error::UnexpectedStatus(status)
    }
}

pub(crate) fn request_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        return Error::TimedOut;
    }
    classify_request_cause(error.source(), error.is_connect())
}

fn classify_request_cause(mut source: Option<&(dyn StdError + 'static)>, connect: bool) -> Error {
    let mut interrupted = false;
    while let Some(cause) = source {
        if let Some(inner) = cause.downcast_ref::<io::Error>() {
            match inner.kind() {
                // A rejected TLS handshake is wrapped in an opaque connection error.
                // The explicit inner cause takes precedence over that wrapper.
                io::ErrorKind::InvalidData => return Error::RequestFailed,
                io::ErrorKind::TimedOut => return Error::TimedOut,
                io::ErrorKind::ConnectionRefused
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::UnexpectedEof
                | io::ErrorKind::NetworkDown
                | io::ErrorKind::NetworkUnreachable
                | io::ErrorKind::HostUnreachable => interrupted = true,
                io::ErrorKind::Other | io::ErrorKind::NotFound if connect => interrupted = true,
                _ => {}
            }
            // std::io::Error::source can skip the wrapped error itself.
            source = inner.get_ref().map(|error| error as &dyn StdError);
        } else {
            source = cause.source();
        }
    }
    if interrupted {
        Error::RequestInterrupted
    } else {
        Error::RequestFailed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_the_specific_cause_under_connection_wrappers() {
        for (kind, expected) in [
            (io::ErrorKind::InvalidData, Error::RequestFailed),
            (io::ErrorKind::TimedOut, Error::TimedOut),
            (io::ErrorKind::ConnectionRefused, Error::RequestInterrupted),
            (io::ErrorKind::ConnectionReset, Error::RequestInterrupted),
        ] {
            let nested = io::Error::other(io::Error::other(io::Error::from(kind)));
            assert_eq!(classify_request_cause(Some(&nested), true), expected);
        }
    }

    #[test]
    fn retains_retry_for_opaque_connector_errors_only() {
        let unknown = io::Error::other("private details");
        assert_eq!(
            classify_request_cause(Some(&unknown), true),
            Error::RequestInterrupted
        );
        assert_eq!(
            classify_request_cause(Some(&unknown), false),
            Error::RequestFailed
        );
    }
}
