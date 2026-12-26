//! The persistent Iced desktop owns the only application toplevel.
//! A temporary child supplies the browser pane as private pixel buffers.
mod chrome;
mod controller;
mod surface;
pub(crate) use controller::run;

/// Poll a single future on an existing native thread. Parking preserves wakeups
/// received before park, and does not enter a second async runtime.
pub(super) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::{
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread::{self, Thread},
    };
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(value) => return value,
            Poll::Pending => thread::park(),
        }
    }
}
