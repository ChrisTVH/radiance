//! Preserve the split-view geometry and live browser session across Settings.
use super::{SIZE, frame::Frame, seat::Seat};

const REFOCUS_MARKER: [u8; 3] = [11, 207, 167];
const ACCENT: [[u8; 3]; 1] = [[139, 176, 192]];
const DIVIDER: [[u8; 3]; 2] = [[60, 51, 57], [90, 77, 86]];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Geometry {
    divider: u32,
    browser_edge: u32,
    history: [u32; 4],
    address: [u32; 4],
    web_field: Option<[u32; 4]>,
}

impl Geometry {
    fn restored(self, after: Self) -> bool {
        if self.web_field.is_some() || after.web_field.is_some() {
            return self == after;
        }
        // Iced draws the same Home input with its separate focused accent
        // and unfocused rule colors. Pixel detection of a blended corner
        // can move by one horizontal pixel on each end. All other geometry
        // remains exact, and native WebKit retains its stricter comparison.
        self.divider == after.divider
            && self.browser_edge == after.browser_edge
            && self.history == after.history
            && self.address[1] == after.address[1]
            && self.address[3] == after.address[3]
            && self.address[0].abs_diff(after.address[0]) <= 1
            && self.address[2].abs_diff(after.address[2]) <= 1
    }
}

fn geometry(frame: &Frame, web: bool) -> Option<Geometry> {
    let divider = frame.vertical_rule(SIZE[0] / 4, SIZE[0] * 3 / 4, &DIVIDER)?;
    let browser_edge = frame.vertical_rule(divider + 1, divider + 40, &ACCENT)?;
    let (top, bottom) = if web { (80, 200) } else { (330, 650) };
    Some(Geometry {
        divider,
        browser_edge,
        history: frame.field_bounds(0, divider, 100, 300)?,
        address: frame.field_bounds(browser_edge + 4, SIZE[0], top, bottom)?,
        web_field: if web {
            Some(frame.marker_bounds([255, 0, 255])?)
        } else {
            None
        },
    })
}

#[derive(Clone, Copy)]
pub(super) enum Refocus {
    Immediate,
    AfterWebClick,
}

pub(super) fn exercise(seat: &Seat) {
    exercise_settings(
        seat,
        false,
        "first tab",
        "settings-home",
        Refocus::Immediate,
    );
}

pub(super) fn exercise_web(seat: &Seat, refocus: Refocus) {
    exercise_settings(seat, true, "東京é", "settings-web", refocus);
}

fn exercise_settings(seat: &Seat, web: bool, text: &str, capture: &str, refocus: Refocus) {
    let geometry = |frame: &Frame| geometry(frame, web);
    let before = seat.wait("initial split geometry", |frame| {
        let initial = geometry(frame)?;
        if let Refocus::AfterWebClick = refocus {
            assert!(
                frame.marker(REFOCUS_MARKER).is_none(),
                "refocus marker must not precede opening Settings"
            );
        }
        Some(initial)
    });
    seat.capture(&format!("{capture}-before"));

    // Settings is the rightmost footer control of the history pane, and its
    // own full-window view has a distinctive left accent rule.
    seat.click([before.divider as f32 - 45., SIZE[1] as f32 - 19.]);
    seat.wait("Settings replaces both panes", |frame| {
        (frame.vertical_rule(15, 45, &ACCENT).is_some() && geometry(frame).is_none()).then_some(())
    });
    seat.capture(&format!("{capture}-open"));

    // Click Back in the real settings footer rather than invoking a message.
    seat.click([70., SIZE[1] as f32 - 42.]);
    seat.wait("Settings restores original split geometry", |frame| {
        geometry(frame)
            .filter(|after| before.restored(*after))
            .map(|_| ())
    });
    seat.capture(&format!("{capture}-restored"));

    let [x, y, right, bottom] = before.web_field.unwrap_or(before.address);
    let point = [(x + right) as f32 / 2., (y + bottom) as f32 / 2.];
    // Matching a retained allocation proves geometry, not readiness. The outer
    // pane advertises a Wait cursor until a new live frame is accepted.
    seat.wait_text_cursor(point);
    if web {
        seat.focus_field(point);
    } else {
        // A native Iced field may already have been focused by the restore
        // action. Its exact restored text and copy below prove actual input.
        seat.click(point);
    }
    if let Refocus::AfterWebClick = refocus {
        // The IME may be enabled while the original click is still queued
        // inside WebKit. Check the restored document itself before asking
        // whether a subsequent selection, copy and paste work.
        seat.wait(
            "restored WebKit field receives its trusted click",
            |frame| frame.marker(REFOCUS_MARKER),
        );
    }
    seat.copy(text);
    // A live pointer and keyboard mapping must work after resuming the pane.
    seat.paste("text after Settings");
    seat.copy("text after Settings");
    seat.paste(text);
    seat.copy(text);
    // The restored dimensions must still be correct after native input,
    // rather than merely matching a retained image during presentation.
    seat.wait("interactive geometry after Settings", |frame| {
        geometry(frame)
            .filter(|after| before.restored(*after))
            .map(|_| ())
    });
    seat.capture(&format!("{capture}-restored-edited"));
    println!("PASS {capture} restores browser geometry, content and native input");
}
