//! Use the desktop's actual input method; the child paints preedit in its own
//! widget. No surrounding text is read from the browser or provided to the OS.
use super::*;
use iced::advanced::input_method::{Event as ImeEvent, InputMethod};
use std::sync::atomic::{AtomicU64, Ordering};

// Process-unique scope, distinct from the private compositor's field generation.
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);
const MAX_TEXT_BYTES: usize = 4000;
fn next_epoch() -> Option<u64> {
    let mut current = NEXT_EPOCH.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(1)?;
        match NEXT_EPOCH.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => return Some(current),
            Err(epoch) => current = epoch,
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    generation: Option<u64>,
    authority: Option<[u64; 3]>,
    epoch: Option<u64>,
    requested: bool,
    composing: bool,
}

impl Session {
    pub(super) fn selected(&self) -> bool {
        self.generation.is_some()
    }

    pub(super) fn composing(&self) -> bool {
        self.composing
    }

    pub(super) fn select(
        &mut self,
        next: Option<(u64, [u64; 3])>,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) {
        let next = next.filter(|(_, authority)| !authority.contains(&0));
        if self.generation.zip(self.authority) == next {
            return;
        }
        if let Some(generation) = self.generation {
            emit(shell, generation, ImeInput::Closed);
        }
        self.generation = next.map(|(generation, _)| generation);
        self.authority = next.map(|(_, authority)| authority);
        self.epoch = next.and_then(|_| next_epoch());
        self.requested = false;
        self.composing = false;
        shell.request_redraw();
    }

    pub(super) fn update(
        &mut self,
        event: &Event,
        spec: Option<&ImeSpec>,
        bounds: Rectangle,
        scale: f32,
        shell: &mut Shell<'_, SurfaceEvent>,
    ) -> bool {
        let active = spec
            .filter(|s| !s.secure && Some(s.generation) == self.generation)
            .zip(self.epoch.zip(self.authority));
        if let Some((spec, (epoch, authority))) = active {
            if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
                shell.request_input_method(&method(spec, bounds, scale, epoch, authority));
                self.requested = true;
                return false;
            }
            if self.requested
                && let Event::InputMethod(ImeEvent::ScopedBatch {
                    epoch: actual,
                    authority: actual_authority,
                    preedit,
                    selection,
                    commit,
                }) = event
                && *actual == epoch
                && *actual_authority == authority
                && let Some(input) = batch(preedit, *selection, commit.as_deref(), authority)
            {
                self.composing = !preedit.is_empty();
                emit(shell, spec.generation, input);
            }
        }
        // Never forward legacy/unscoped commits, or any external composition into
        // a hidden/secure/unknown field. Ordinary physical keys keep their route.
        if matches!(event, Event::InputMethod(ImeEvent::ScopedBatch { .. }))
            || (spec.is_some() && matches!(event, Event::InputMethod(_)))
        {
            shell.capture_event();
            return true;
        }
        false
    }
}
fn method(
    spec: &ImeSpec,
    bounds: Rectangle,
    scale: f32,
    epoch: u64,
    authority: [u64; 3],
) -> InputMethod<String> {
    let [x, y, w, h] = spec.cursor;
    let scale = safe_scale(scale);
    let shape = |offset: i32, length: i32, available: f32| {
        let available = available.max(1.);
        let length = (length.max(1) as f32 / scale).clamp(1., available);
        let offset = (offset as f32 / scale).clamp(0., available - length);
        (offset, length)
    };
    let (x, width) = shape(x, w, bounds.width);
    let (y, height) = shape(y, h, bounds.height);
    InputMethod::Scoped {
        cursor: Rectangle {
            x: bounds.x + x,
            y: bounds.y + y,
            width,
            height,
        },
        epoch,
        authority,
    }
}
fn emit(shell: &mut Shell<'_, SurfaceEvent>, generation: u64, input: ImeInput) {
    shell.publish(SurfaceEvent::Input(BrowserInput::Ime { generation, input }));
}
fn valid(text: &str) -> bool {
    text.len() <= MAX_TEXT_BYTES && !text.as_bytes().contains(&0)
}
fn batch(
    preedit: &str,
    selection: Option<(usize, usize)>,
    commit: Option<&str>,
    authority: [u64; 3],
) -> Option<ImeInput> {
    if authority.contains(&0)
        || !valid(preedit)
        || selection
            .is_some_and(|(a, b)| !preedit.is_char_boundary(a) || !preedit.is_char_boundary(b))
        || commit.is_some_and(|text| !valid(text))
    {
        return None;
    }
    Some(ImeInput::Batch {
        authority,
        preedit: preedit.to_owned(),
        selection,
        commit: commit.map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const GRANT: [u64; 3] = [1, 2, 3];
    fn spec(generation: u64) -> ImeSpec {
        ImeSpec {
            cursor: [30, 60, 2, 30],
            secure: false,
            generation,
            clipboard_scope: Some(generation),
        }
    }
    fn event(epoch: u64, commit: &str) -> Event {
        Event::InputMethod(ImeEvent::ScopedBatch {
            epoch,
            authority: GRANT,
            preedit: "語".into(),
            selection: Some((3, 0)),
            commit: Some(commit.into()),
        })
    }
    #[test]
    fn bounds_and_text_scale() {
        let bounds = Rectangle {
            x: 400.,
            y: 25.,
            width: 300.,
            height: 500.,
        };
        assert_eq!(
            method(&spec(3), bounds, 1.5, 42, GRANT),
            InputMethod::Scoped {
                cursor: Rectangle {
                    x: 420.,
                    y: 65.,
                    width: 2. / 1.5,
                    height: 20.,
                },
                epoch: 42,
                authority: GRANT,
            }
        );
    }
    #[test]
    fn validates_entire_batch_and_preserves_reversed_cursor() {
        assert!(batch("é", Some((1, 2)), Some("good"), GRANT).is_none());
        assert!(batch("é", Some((2, 0)), Some("a\0b"), GRANT).is_none());
        assert!(batch("é", Some((2, 0)), Some("한글"), GRANT).is_some());
        assert!(batch("", None, Some(&"a".repeat(4001)), GRANT).is_none());
    }
    #[test]
    fn handoff_and_same_generation_reopen_do_not_reuse_epoch() {
        let mut s = Session::default();
        let bounds = Rectangle::with_size(Size::new(300., 200.));
        let mut output = vec![];
        let mut shell = Shell::new(&mut output);
        let redraw = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        s.select(Some((1, GRANT)), &mut shell);
        let e1 = s.epoch.unwrap();
        s.update(&redraw, Some(&spec(1)), bounds, 1., &mut shell);
        s.update(&event(e1, "one"), Some(&spec(1)), bounds, 1., &mut shell);
        s.select(None, &mut shell);
        s.select(Some((1, GRANT)), &mut shell);
        let e2 = s.epoch.unwrap();
        assert_ne!(e1, e2);
        s.update(&redraw, Some(&spec(1)), bounds, 1., &mut shell);
        s.update(&event(e1, "stale"), Some(&spec(1)), bounds, 1., &mut shell);
        s.update(
            &Event::InputMethod(ImeEvent::ScopedBatch {
                epoch: e2,
                authority: [1, 2, 4],
                preedit: String::new(),
                selection: None,
                commit: Some("wrong grant".into()),
            }),
            Some(&spec(1)),
            bounds,
            1.,
            &mut shell,
        );
        s.update(&event(e2, "two"), Some(&spec(1)), bounds, 1., &mut shell);
        s.update(
            &Event::InputMethod(ImeEvent::Commit("legacy".into())),
            Some(&spec(1)),
            bounds,
            1.,
            &mut shell,
        );
        let secure = ImeSpec {
            secure: true,
            ..spec(1)
        };
        s.update(&event(e2, "secret"), Some(&secure), bounds, 1., &mut shell);
        let commits: Vec<_> = output
            .into_iter()
            .filter_map(|e| match e {
                SurfaceEvent::Input(BrowserInput::Ime {
                    input: ImeInput::Batch { commit, .. },
                    ..
                }) => commit,
                _ => None,
            })
            .collect();
        assert_eq!(commits, ["one", "two"]);
    }
    #[test]
    fn same_field_new_map_rotates_scope_and_secure_never_requests() {
        let mut s = Session::default();
        let bounds = Rectangle::with_size(Size::new(300., 200.));
        let mut output = vec![];
        let mut shell = Shell::new(&mut output);
        let redraw = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        s.select(Some((1, GRANT)), &mut shell);
        let old = s.epoch.unwrap();
        s.select(Some((1, [1, 2, 4])), &mut shell);
        assert_ne!(s.epoch, Some(old));
        let secure = ImeSpec {
            secure: true,
            ..spec(1)
        };
        s.update(&redraw, Some(&secure), bounds, 1., &mut shell);
        assert!(!shell.input_method().is_enabled());
        assert!(batch("", None, Some("x"), [0, 2, 4]).is_none());
    }
}
