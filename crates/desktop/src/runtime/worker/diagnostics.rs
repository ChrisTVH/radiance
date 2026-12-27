//! Translate transport and storage failures into UI diagnostics.
use super::{Diagnostic, Failure};
use std::io;
pub(super) fn diagnostic(error: &io::Error, failure: Failure) -> Diagnostic {
    use radiance_http::Error as HttpError;
    if let Some(keyring) = error.get_ref().and_then(|source| {
        source.downcast_ref::<radiance_platform::browser_storage::KeyringError>()
    }) {
        return Diagnostic::BrowserStorage(crate::runtime::browser_issue::BrowserIssue::Keyring(
            *keyring,
        ));
    }

    if error
        .get_ref()
        .is_some_and(|source| source.is::<radiance_desktop::transfer::CredentialSourceChanged>())
    {
        return Diagnostic::Storage;
    }
    if let Some(source) = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<HttpError>())
    {
        return match source {
            HttpError::BasicAuthenticationRequired(_) => Diagnostic::HttpStatus(401),
            HttpError::UnexpectedStatus(code) | HttpError::RetryLater(code) => {
                Diagnostic::HttpStatus(*code)
            }
            HttpError::TimedOut => Diagnostic::Timeout,
            HttpError::RequestInterrupted => Diagnostic::ConnectionInterrupted,
            HttpError::RepresentationChanged => Diagnostic::SourceChanged,
            HttpError::InvalidUrl | HttpError::UnsupportedEncoding | HttpError::InvalidFraming => {
                Diagnostic::InvalidResponse
            }
            HttpError::ClientSetup => Diagnostic::Storage,
            HttpError::ProxyConfiguration => Diagnostic::ProxyConfiguration,
            HttpError::MissingProxyCredentials => Diagnostic::MissingProxyCredentials,
            HttpError::RequestFailed => Diagnostic::RequestFailed,
        };
    }
    match failure {
        Failure::TransientNetwork if error.kind() == io::ErrorKind::TimedOut => Diagnostic::Timeout,
        Failure::TransientNetwork => Diagnostic::ConnectionInterrupted,
        Failure::SourceUnavailable => Diagnostic::RequestFailed,
        Failure::SourceChanged => Diagnostic::SourceChanged,
        Failure::InvalidResponse => Diagnostic::InvalidResponse,
        _ => Diagnostic::Storage,
    }
}

pub(super) fn failure(error: &io::Error) -> Failure {
    if error
        .get_ref()
        .is_some_and(|source| source.is::<radiance_desktop::transfer::CredentialSourceChanged>())
    {
        return Failure::SourceUnavailable;
    }
    if error
        .get_ref()
        .and_then(|source| source.downcast_ref::<radiance_http::Error>())
        .is_some_and(|source| matches!(source, radiance_http::Error::RepresentationChanged))
    {
        return Failure::SourceChanged;
    }
    match error.kind() {
        io::ErrorKind::AlreadyExists => Failure::DestinationExists,
        io::ErrorKind::NotConnected => Failure::SourceUnavailable,
        io::ErrorKind::TimedOut
        | io::ErrorKind::ConnectionRefused
        | io::ErrorKind::NetworkDown
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::UnexpectedEof => Failure::TransientNetwork,
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => Failure::InvalidResponse,
        _ => Failure::Storage,
    }
}
