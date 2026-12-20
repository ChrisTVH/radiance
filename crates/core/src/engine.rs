use std::io::{self, ErrorKind, Read, Write};

/// Copy a transfer using a fixed-size buffer. When a length is known, check it
/// against EOF and never write more than that length. On error, bytes already
/// written remain in the output: the caller owns staging and publication.
pub fn copy_transfer(input: impl Read, output: impl Write, total: Option<u64>) -> io::Result<u64> {
    copy_observed(input, output, total, |_| {})
}

/// Report the cumulative count only after bytes are successfully written.
pub fn copy_observed(
    mut input: impl Read,
    mut output: impl Write,
    total: Option<u64>,
    mut received: impl FnMut(u64),
) -> io::Result<u64> {
    let mut buffer = [0; 32 * 1024];
    let mut written = 0_u64;

    loop {
        let limit = match total {
            Some(expected) => (expected - written).min(buffer.len() as u64) as usize,
            None => buffer.len(),
        };

        if limit == 0 {
            return match read_retry(&mut input, &mut buffer[..1])? {
                0 => Ok(written),
                _ => Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "transfer exceeded the expected length",
                )),
            };
        }

        let count = read_retry(&mut input, &mut buffer[..limit])?;
        if count == 0 {
            return if total.is_some() {
                Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "transfer ended before the expected length",
                ))
            } else {
                Ok(written)
            };
        }

        // Check the reported count against the slice supplied to Read, not
        // the backing buffer, so an invalid adapter result cannot cross the limit.
        let chunk = buffer[..limit].get(..count).ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidData,
                "reader exceeded the supplied buffer",
            )
        })?;
        let next = written
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "transfer length overflow"))?;
        output.write_all(chunk)?;
        written = next;
        received(written);
    }
}

fn read_retry(input: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    loop {
        match input.read(buffer) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers_known_length_unknown_length_and_empty() {
        let content = vec![0x5a; 70_000];
        for total in [Some(70_000), None] {
            let mut output = Vec::new();
            assert_eq!(
                copy_transfer(content.as_slice(), &mut output, total).unwrap(),
                70_000
            );
            assert_eq!(output, content);
        }
        assert_eq!(copy_transfer(io::empty(), io::sink(), Some(0)).unwrap(), 0);
    }

    #[test]
    fn detects_short_transfers() {
        let mut output = Vec::new();
        let error = copy_transfer(&b"abc"[..], &mut output, Some(4)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(output, b"abc");
    }

    #[test]
    fn detects_long_transfers_without_writing_past_boundary() {
        for expected in [0, 2] {
            let mut output = Vec::new();
            let error = copy_transfer(&b"abc"[..], &mut output, Some(expected)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData);
            assert_eq!(output, &b"abc"[..expected as usize]);
        }
    }

    #[test]
    fn observes_each_chunk_only_after_all_its_bytes_are_written() {
        #[derive(Default)]
        struct ShortWriter(Vec<u8>);

        impl Write for ShortWriter {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                self.0.write(&buffer[..buffer.len().min(3_000)])
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let expected = vec![0x5a; 33_000];
        let mut output = ShortWriter::default();
        let mut updates = Vec::new();
        let total = copy_observed(expected.as_slice(), &mut output, Some(33_000), |count| {
            updates.push(count);
        })
        .unwrap();

        assert_eq!(total, 33_000);
        assert_eq!(output.0, expected);
        assert_eq!(updates, [32_768, 33_000]);
    }

    #[test]
    fn retries_interrupted_reads() {
        struct InterruptedOnce(bool);

        impl Read for InterruptedOnce {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.0 {
                    self.0 = true;
                    return Err(ErrorKind::Interrupted.into());
                }
                let mut data = &b"abc"[..];
                data.read(buffer)
            }
        }

        let mut output = Vec::new();
        let count = copy_transfer(InterruptedOnce(false).take(3), &mut output, Some(3)).unwrap();
        assert_eq!(count, 3);
        assert_eq!(output, b"abc");
    }
}
