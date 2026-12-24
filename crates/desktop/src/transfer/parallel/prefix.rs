//! Byte stream for verifying the durable prefix against a replacement source.

use super::{
    CHECKPOINT_BYTES, RangeClient, RangeContext, Span, TransferOptions, Window, check_stop,
    emit_quota_warning, priority, probe_can_fall_back,
};
use crate::transfer::{TransferUpdate, source_error};
use std::{
    io::{self, Cursor, Read},
    sync::atomic::AtomicBool,
    thread,
};

/// Feed the same byte-for-byte verifier from bounded parallel HTTP spans.
pub(crate) struct PrefixRanges<'a> {
    context: RangeContext<'a>,
    client: RangeClient,
    offset: u64,
    next: u64,
    window: Window,
    queued: std::collections::VecDeque<Cursor<Vec<u8>>>,
}

impl<'a> PrefixRanges<'a> {
    pub(crate) fn probe(
        url: &'a str,
        etag: &'a str,
        total: u64,
        offset: u64,
        stop: &'a AtomicBool,
        options: &'a TransferOptions,
        notify: &mut impl FnMut(TransferUpdate<'_>),
    ) -> io::Result<Option<Self>> {
        let capacity = usize::from(options.limit.get());
        if capacity < 2 || offset <= 2 * CHECKPOINT_BYTES || !options.connection.can_cover(total) {
            return Ok(None);
        }
        let client = RangeClient::with_browser_context(
            &options.user_agent,
            options.credentials.as_ref(),
            &options.proxy,
            options.browser_context.as_ref(),
        )
        .map_err(source_error)?;
        let context = RangeContext {
            control: &options.connection,
            url,
            etag,
            total,
            stop,
        };
        let first = Span::next(0, offset);
        let bytes = match context.fetch(&client, first, |_| emit_quota_warning(options, notify)) {
            Ok(bytes) => bytes,
            Err(error) if probe_can_fall_back(&error, stop) => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(Some(Self {
            context,
            client,
            offset,
            next: first.end,
            // Reserve one connection for the admitted full response.
            window: Window::new(capacity - 1),
            queued: [Cursor::new(bytes)].into(),
        }))
    }

    fn fill(&mut self) -> io::Result<()> {
        let context = &self.context;
        let client = &self.client;
        let mut next = self.next;
        let mut spans = Vec::with_capacity(self.window.capacity);
        while spans.len() < self.window.capacity && next < self.offset {
            let span = Span::next(next, self.offset);
            spans.push(span);
            next = span.end;
        }
        let buffers = thread::scope(|scope| {
            let mut handles = Vec::with_capacity(spans.len());
            for span in spans {
                handles.push(
                    thread::Builder::new()
                        .name("radiance-verify-range".into())
                        .spawn_scoped(scope, move || context.fetch(client, span, |_| {}))?,
                );
            }
            let mut buffers = Vec::with_capacity(handles.len());
            let mut failure = None;
            for handle in handles {
                match handle
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("verification worker panicked")))
                {
                    Ok(bytes) => buffers.push(Cursor::new(bytes)),
                    Err(error)
                        if failure
                            .as_ref()
                            .is_none_or(|old| priority(&error) > priority(old)) =>
                    {
                        failure = Some(error)
                    }
                    Err(_) => {}
                }
            }
            failure.map_or(Ok(buffers), Err)
        })?;
        for _ in &buffers {
            self.window.completed(self.window.ceiling);
        }
        self.queued.extend(buffers);
        self.next = next;
        Ok(())
    }
}

impl Read for PrefixRanges<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        check_stop(self.context.stop)?;
        loop {
            if let Some(front) = self.queued.front_mut() {
                let n = front.read(bytes)?;
                if n > 0 {
                    return Ok(n);
                }
                self.queued.pop_front();
            } else if self.next == self.offset {
                return Ok(0);
            } else {
                self.fill()?;
            }
        }
    }
}
