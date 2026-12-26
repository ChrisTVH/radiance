//! End-to-end process demand, first-document protection and live-tab retention.
mod server;

use super::{SIZE, Session, history_field, open_browser, processes::Processes};
use std::{
    thread,
    time::{Duration, Instant},
};

fn assert_cold(processes: &Processes<'_>) {
    // Include several event-loop turns. After a cold-close/retire we separately
    // wait for reaping before sampling. Check diagnostics also at orderly quit.
    for _ in 0..8 {
        assert!(processes.helper().is_empty(), "empty pane created a helper");
        assert!(processes.webkit().is_empty(), "empty pane created WebKit");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "private outer Wayland seat, verified pair and synthetic filter cache"]
fn blank_stays_cold_and_first_local_document_is_protected() {
    let session = Session::with_startup_filter();
    let seat = &session.seat;
    let processes = Processes::for_session(&session);
    let (_, toolbar) = seat.wait("main history", history_field);
    open_browser(seat, toolbar);
    seat.capture("cold-home");
    seat.paste("draft only");
    seat.copy("draft only");
    assert_cold(&processes);
    let closed = |frame: &super::Frame| {
        history_field(frame).filter(|_| {
            frame.marker([255, 0, 255]).is_none()
                && frame.field(0, SIZE[0], 330, 650).is_none()
                && frame
                    .vertical_rule(SIZE[0] / 4, SIZE[0] * 3 / 4, &[[60, 51, 57], [90, 77, 86]])
                    .is_none()
        })
    };
    seat.shortcut(17); // Ctrl+W: even closing a never-navigated tab stays cold.
    let (_, toolbar) = seat.wait("cold pane closed", closed);
    assert_cold(&processes);

    let home_started = Instant::now();
    open_browser(seat, toolbar);
    println!("cold reopen → editable Home: {:?}", home_started.elapsed());
    let server = server::Server::start();
    seat.paste(&server.url);
    seat.copy(&server.url); // Never submit a fallback public search.
    assert_eq!(server.hits(), [0, 0, 0], "editing must not start a request");
    assert_cold(&processes);
    let started = Instant::now();
    seat.key(28);
    let field = seat.wait(
        "protected first document and allowed control response",
        |frame| frame.marker([255, 0, 255]),
    );
    println!(
        "submit → first protected rendered document: {:?}",
        started.elapsed()
    );
    assert_eq!(server.hits(), [1, 0, 1]);
    seat.capture("protected-web-page");
    let host = processes.helper();
    assert_eq!(host.len(), 1);
    seat.focus_field(field);
    seat.paste("retained form");
    seat.copy("retained form");

    // Home can coexist with a real page. Returning to the page must preserve
    // its WebView and form without resending the first request.
    seat.shortcut(20); // Ctrl+T
    seat.wait("warm Home hides the first document", |frame| {
        frame
            .marker([255, 0, 255])
            .is_none()
            .then(|| frame.field(SIZE[0] / 2, SIZE[0], 330, 650))
            .flatten()
    });
    seat.capture("warm-home-with-open-page");
    seat.paste("warm draft");
    seat.copy("warm draft");
    assert_eq!(processes.helper(), host);
    seat.shortcut(17);
    let field = seat.wait("return to existing form", |frame| {
        frame.marker([255, 0, 255])
    });
    seat.focus_field(field);
    seat.copy("retained form");
    assert_eq!(server.hits(), [1, 0, 1]);

    // The rightmost strip control, directly above the end of the loaded
    // address bar, hides but does not retire the document. Locate its glyph
    // by the private theme color instead of using the screen's outer edge.
    let hide = seat.wait("active strip Hide control", |f| {
        let [_, top, right, _] = f.field_bounds(SIZE[0] / 2, SIZE[0], 40, 260)?;
        (top.saturating_sub(74)..top.saturating_sub(10)).find_map(|y| {
            (right.saturating_sub(23)..right.saturating_sub(5)).find_map(|x| {
                let rgb = f.pixel(x, y);
                rgb.into_iter()
                    .zip([139, 176, 192])
                    .all(|(a, b)| a.abs_diff(b) <= 8)
                    .then_some([x as f32, y as f32])
            })
        })
    });
    seat.click(hide);
    let (_, toolbar) = seat.wait("live browser hidden", closed);
    assert_eq!(processes.helper(), host);
    seat.click([SIZE[0] as f32 - 50., toolbar]);
    let field = seat.wait("same document after showing hidden pane", |f| {
        f.marker([255, 0, 255])
    });
    seat.focus_field(field);
    seat.copy("retained form");
    assert_eq!(processes.helper(), host);
    assert_eq!(server.hits(), [1, 0, 1]);

    seat.shortcut(17);
    let (_, toolbar) = seat.wait("last live tab closed", closed);
    processes.wait_for("native session reaped", || {
        processes.helper().is_empty().then_some(())
    });
    assert_cold(&processes);
    open_browser(seat, toolbar);
    assert_cold(&processes);
    assert_eq!(server.hits(), [1, 0, 1]);
    session.quit_after_browser_sessions(1);
}
