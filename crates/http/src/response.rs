use std::{fmt, io, time::SystemTime};

use chrono::{DateTime, Datelike, NaiveDateTime, Utc};

use reqwest::blocking::Response as HttpResponse;

/// An uncompressed HTTP representation or one validated range. The transport's errors are
/// intentionally stripped of request details, which can include private URLs.
pub struct Response {
    inner: HttpResponse,
    total: Option<u64>,
    filename: Option<String>,
    strong_etag: Option<String>,
    range_remaining: Option<u64>,
    length_framed: bool,
    overrun: Overrun,
    first_byte: Option<u8>,
}

// A rejected range must stay rejected after the caller accounts for the extra byte.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Overrun {
    None,
    Unreported,
    Reported,
}

impl Response {
    pub(crate) fn full(
        inner: HttpResponse,
        total: Option<u64>,
        filename: Option<String>,
        strong_etag: Option<String>,
    ) -> Self {
        Self {
            inner,
            total,
            filename,
            strong_etag,
            range_remaining: None,
            length_framed: total.is_some(),
            overrun: Overrun::None,
            first_byte: None,
        }
    }

    pub(crate) fn range(
        inner: HttpResponse,
        remaining: u64,
        etag: String,
        length_framed: bool,
    ) -> Self {
        Self {
            inner,
            total: Some(remaining),
            filename: None,
            strong_etag: Some(etag),
            range_remaining: Some(remaining),
            length_framed,
            overrun: Overrun::None,
            first_byte: None,
        }
    }

    /// Body length, not the complete representation length for a range.
    pub fn total(&self) -> Option<u64> {
        self.total
    }

    /// Length fixed by the HTTP/1 decoder's Content-Length framing, not by
    /// Content-Range or a length assertion on a multiplexed transport.
    pub fn framed_length(&self) -> Option<u64> {
        self.total.filter(|_| {
            self.length_framed
                && matches!(
                    self.inner.version(),
                    reqwest::Version::HTTP_10 | reqwest::Version::HTTP_11
                )
        })
    }

    /// Account for the byte used to reject a range overrun, which Read does not
    /// return to the caller when it reports InvalidData.
    pub fn take_discarded_overrun(&mut self) -> bool {
        if self.overrun == Overrun::Unreported {
            self.overrun = Overrun::Reported;
            true
        } else {
            false
        }
    }

    pub fn filename(&self) -> Option<&str> {
        self.filename.as_deref()
    }

    /// Confirm that a nonempty full body has started, without consuming its
    /// first byte from the caller's perspective. An empty body is also valid.
    pub fn verify_body_start(&mut self) -> io::Result<()> {
        use std::io::Read;

        if self.first_byte.is_some() {
            return Ok(());
        }
        let mut byte = [0];
        if self.read(&mut byte)? == 1 {
            self.first_byte = Some(byte[0]);
        } else if self.total.is_some_and(|total| total > 0) && self.range_remaining.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "HTTP response body ended before its first byte",
            ));
        }
        Ok(())
    }

    /// The modification date declared by the final server response, if usable.
    /// This is optional filesystem metadata, never a resume validator.
    pub fn last_modified(&self) -> Option<SystemTime> {
        let mut values = self
            .inner
            .headers()
            .get_all(reqwest::header::LAST_MODIFIED)
            .iter();
        let value = values.next()?.to_str().ok()?;
        if values.next().is_some() {
            return None;
        }
        parse_http_date(value, SystemTime::now())
    }

    /// A strong validator for the exact URL requested without redirects.
    pub fn strong_etag(&self) -> Option<&str> {
        self.strong_etag.as_deref()
    }
}

fn parse_http_date(value: &str, now: SystemTime) -> Option<SystemTime> {
    let date = match value.len() {
        // IMF-fixdate and the obsolete asctime form, both explicitly UTC.
        29 => NaiveDateTime::parse_from_str(value, "%a, %d %b %Y %H:%M:%S GMT").ok(),
        24 => NaiveDateTime::parse_from_str(value, "%a %b %e %H:%M:%S %Y").ok(),
        _ => {
            // RFC 850: expand the two-digit year before validating the weekday.
            let (weekday, rest) = value.split_once(", ")?;
            let digits = rest.get(7..9)?;
            if !digits.bytes().all(|byte| byte.is_ascii_digit()) || rest.len() != 22 {
                return None;
            }
            let now = DateTime::<Utc>::from(now).naive_utc();
            let year = now.year() + 50;
            let mut candidate = year.div_euclid(100) * 100 + digits.parse::<i32>().ok()?;
            if candidate > year {
                candidate -= 100;
            }
            let prefix = rest.get(..7)?;
            let suffix = rest.get(9..)?;
            let expand = |candidate| format!("{prefix}{candidate:04}{suffix}");
            if candidate == year {
                // Compare month/day/time before validating the chosen century:
                // 29 February may exist in the prior century only.
                let calendar =
                    NaiveDateTime::parse_from_str(&expand(2000), "%d-%b-%Y %H:%M:%S GMT").ok()?;
                if (calendar.month(), calendar.day(), calendar.time())
                    > (now.month(), now.day(), now.time())
                {
                    candidate -= 100;
                }
            }
            let expanded = format!("{weekday}, {}", expand(candidate));
            NaiveDateTime::parse_from_str(&expanded, "%A, %d-%b-%Y %H:%M:%S GMT").ok()
        }
    }?;
    (1..=9999)
        .contains(&date.year())
        .then(|| SystemTime::from(date.and_utc()))
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("total", &self.total)
            .finish_non_exhaustive()
    }
}

impl io::Read for Response {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(byte) = self.first_byte.take() {
            buf[0] = byte;
            return Ok(1);
        }
        let Some(remaining) = self.range_remaining else {
            return self.inner.read(buf).map_err(body_read_error);
        };
        if remaining == 0 {
            if self.overrun == Overrun::None {
                if self.inner.read(&mut [0]).map_err(body_read_error)? == 0 {
                    return Ok(0);
                }
                self.overrun = Overrun::Unreported;
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP range exceeded its declared length",
            ));
        }
        let limit = remaining.min(buf.len() as u64) as usize;
        let count = self
            .inner
            .read(&mut buf[..limit])
            .map_err(body_read_error)?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "HTTP range ended early",
            ));
        }
        self.range_remaining = Some(remaining - count as u64);
        Ok(count)
    }
}

// The blocking client wraps transport failures in io::ErrorKind::Other. Recover
// the meaningful category without propagating its request URL or inner error.
fn body_read_error(error: io::Error) -> io::Error {
    use std::error::Error as StdError;

    let mut kind = error.kind();
    let mut source = error.get_ref().map(|inner| inner as &dyn StdError);
    while let Some(cause) = source {
        if cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_timeout)
        {
            kind = io::ErrorKind::TimedOut;
            break;
        }
        if let Some(inner) = cause.downcast_ref::<io::Error>() {
            if inner.kind() != io::ErrorKind::Other {
                kind = inner.kind();
                break;
            }
            // io::Error::source may skip the wrapped error itself. Inspect
            // the payload so nested transport errors retain their category.
            source = inner.get_ref().map(|error| error as &dyn StdError);
        } else {
            source = cause.source();
        }
    }
    if kind == io::ErrorKind::Other {
        // This is a response body read, not a local destination write error.
        kind = io::ErrorKind::InvalidData;
    }
    io::Error::new(kind, "HTTP response body read failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_dates_resolve_the_century_before_leap_day_and_weekday_checks() {
        let at = |value| {
            SystemTime::from(
                NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
                    .unwrap()
                    .and_utc(),
            )
        };
        let date = "Tuesday, 29-Feb-00 08:49:37 GMT";
        assert_eq!(
            parse_http_date(date, at("2050-02-28 08:49:37")),
            Some(at("2000-02-29 08:49:37"))
        );
        assert_eq!(parse_http_date(date, at("2050-03-01 08:49:37")), None);
        assert_eq!(
            parse_http_date("Sunday, 06-Nov-94 08:49:37 GMT", at("2026-12-20 08:49:37")),
            Some(at("1994-11-06 08:49:37"))
        );
    }

    #[test]
    fn body_errors_preserve_categories_but_not_transport_details() {
        for kind in [
            io::ErrorKind::TimedOut,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::UnexpectedEof,
        ] {
            let nested = io::Error::other(io::Error::other(io::Error::new(
                kind,
                "private response details",
            )));
            let sanitized = body_read_error(nested);
            assert_eq!(sanitized.kind(), kind);
            assert_eq!(sanitized.to_string(), "HTTP response body read failed");
        }
        assert_eq!(
            body_read_error(io::Error::other("body error")).kind(),
            io::ErrorKind::InvalidData
        );
    }
}
