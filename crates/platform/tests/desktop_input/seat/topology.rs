//! Drive Wayland capability changes only on the isolated outer compositor.
use super::*;
use radiance_platform::offscreen::FixtureTopology;
impl Seat {
    pub(crate) fn mixed_gesture(&self, point: [f32; 2], touch: bool) {
        self.ime.try_iter().for_each(drop);
        self.compositor
            .input(Input::FixtureTopology(FixtureTopology::AddSecondDevice {
                touch,
            }));
        let end = Instant::now() + WAIT;
        loop {
            let (send, recv) = mpsc::channel();
            self.compositor
                .input(Input::FixtureTopology(FixtureTopology::SecondGesture(
                    point, send,
                )));
            if recv
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("secondary compositor response")
            {
                return;
            }
            assert!(Instant::now() < end, "secondary gesture device not bound");
            thread::sleep(Duration::from_millis(5));
        }
    }
    pub(crate) fn remove_primary_pointer_after_client_release(&self) {
        let end = Instant::now() + WAIT;
        loop {
            let (send, recv) = mpsc::channel();
            self.compositor.input(Input::FixtureTopology(
                FixtureTopology::PrimaryPointerReleased(send),
            ));
            if recv
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("primary compositor response")
            {
                return;
            }
            assert!(Instant::now() < end, "primary pointer not released");
            thread::sleep(Duration::from_millis(5));
        }
    }
}
