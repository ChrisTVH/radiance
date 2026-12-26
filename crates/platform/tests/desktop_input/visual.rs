//! Capture the actual native renderer at the two representative window sizes.
use super::{Frame, Session, page, processes::Processes};

mod document;

/// Narrow settings/filter comboboxes sit above history search at compact
/// window sizes; the widest closed field is the actual search control.
fn history_search(frame: &Frame, xmax: u32) -> Option<[u32; 4]> {
    let mut y = 80;
    let mut widest: Option<[u32; 4]> = None;
    while y < 320 {
        let Some(bounds) = frame.field_bounds(0, xmax, y, 320) else {
            break;
        };
        if widest.is_none_or(|b| bounds[2] - bounds[0] > b[2] - b[0]) {
            widest = Some(bounds);
        }
        y = bounds[3] + 1;
    }
    widest
}

#[test]
#[ignore = "opt-in two-size private renderer screenshots; local HTML only"]
fn actual_responsive_browser() {
    let size = match std::env::var("RADIANCE_INPUT_VISUAL_SIZE").as_deref() {
        Ok("large") => [1920, 1080],
        Ok("compact") => [1112, 750],
        _ => panic!("choose RADIANCE_INPUT_VISUAL_SIZE=large or compact"),
    };
    let [width, height] = size;
    let session = Session::start_visual(size);
    let seat = &session.seat;
    let processes = Processes::for_session(&session);
    let (_, toolbar) = seat.wait("main history at requested window size", |f| {
        if (f.width, f.height) != (width, height) {
            return None;
        }
        let hist = history_search(f, width)?;
        let top = (0..100).find(|&y| f.pixel(width / 2, y) == [30, 24, 28])?;
        Some((hist, top as f32 + 46.))
    });
    seat.click([width as f32 - 50., toolbar]);
    // Leave toolbar hover immediately; subsequent captures show the
    // application without a tooltip carried over from the opening click.
    seat.move_pointer([width as f32 * 0.75, height as f32 * 0.25]);
    let home = |f: &Frame, xmin, xmax| f.field_bounds(xmin, xmax, height / 4, height * 4 / 5);
    let (hist, split_home) = seat.wait("split Home and history fields", |f| {
        Some((history_search(f, width / 2)?, home(f, width / 2, width)?))
    });
    println!("size={size:?} split history={hist:?} split Home={split_home:?}");
    let field_width = |r: [u32; 4]| r[2] - r[0] + 1;
    let history_width = field_width(hist);
    let home_width = field_width(split_home);
    // Home aligns to the measured history field, unless the pane's physical
    // insets explicitly clamp it. A narrower split cannot exceed history.
    let divider = seat.wait("split browser divider", |f| {
        f.vertical_rule(width / 4, width * 3 / 4, &[[60, 51, 57], [90, 77, 86]])
    });
    // The six-pixel divider's visible rule is at its center, not at
    // the left edge of the right pane.
    let pane_width = width - divider - 3;
    let (outer, inner) = if pane_width < 640 { (8, 3) } else { (26, 19) };
    let available = pane_width.saturating_sub(2 * (outer + inner) + 4);
    assert!(
        home_width <= history_width + 4,
        "Home width exceeds measured history"
    );
    assert!(
        home_width.abs_diff(history_width) <= 4
            || (available < history_width && home_width.abs_diff(available) <= 4),
        "split width expected {history_width} or physical clamp {available}, got {home_width}"
    );
    assert!(processes.helper().is_empty());
    seat.capture("split-home");

    seat.key(87); // F11
    let expanded_home = seat.wait("expanded Home centered", |f| {
        home(f, 0, width).filter(|[left, _, right, _]| {
            ((*left + *right) as f32 / 2. - width as f32 / 2.).abs() < 30.
        })
    });
    println!("expanded Home={expanded_home:?}");
    assert!(
        field_width(expanded_home).abs_diff(history_width) <= 4,
        "expanded Home keeps split history width"
    );
    assert!(processes.helper().is_empty());
    seat.capture("expanded-home");

    let (url, server) = page::serve_visual(document::HTML);
    seat.paste(&url);
    seat.copy(&url);
    seat.key(28);
    let bounds = seat.wait("expanded document and actual viewport edges", |f| {
        f.marker_bounds([32, 138, 140])
            .filter(|b| b[2] - b[0] > width * 3 / 4)
    });
    server.join().unwrap();
    assert_eq!(processes.helper().len(), 1);
    println!("expanded viewport witness={bounds:?}");
    assert!(
        (30..=65).contains(&bounds[0]) && (30..=65).contains(&(width - 1 - bounds[2])),
        "expanded page fills inset regular card: {bounds:?}"
    );
    seat.capture("expanded-page");
    // The document loaded after submitting the Iced Home address. Its
    // contents, not the toolbar shortcut scope, must own the keyboard
    // before using a page-focused F11. Use a local input color witness.
    let query = seat.wait("native document query field", |f| f.marker([231, 245, 246]));
    seat.focus_field(query);
    seat.paste("Consulta de prueba");
    seat.copy("Consulta de prueba");
    seat.resize_shortcut("F11 visual document collapse");
    let side_inset = if pane_width < 640 { 10..=34 } else { 30..=65 };
    let split = seat.wait("split document reflow", |f| {
        f.marker_bounds([32, 138, 140]).filter(|b| {
            // During the transition one old marker can remain visible.
            // Require both edges in the expected, fully restored viewport.
            b[2] - b[0] > pane_width / 2
                && b[2] - b[0] < width * 3 / 4
                && side_inset.contains(&b[0].saturating_sub(divider))
                && side_inset.contains(&(width - 1 - b[2]))
        })
    });
    println!("split viewport witness={split:?}");
    assert!(
        side_inset.contains(&split[0].saturating_sub(divider))
            && side_inset.contains(&(width - 1 - split[2])),
        "split page fills inset card at pane width {pane_width}: {split:?}"
    );
    seat.copy("Consulta de prueba");
    seat.capture("split-page");
    session.quit();
}

#[test]
#[ignore = "opt-in real pointer drag with isolated renderer"]
fn browser_divider_respects_both_minimums() {
    let size = match std::env::var("RADIANCE_INPUT_VISUAL_SIZE").as_deref() {
        Ok("large") => [1920, 1080],
        Ok("compact") => [1112, 750],
        _ => panic!("choose RADIANCE_INPUT_VISUAL_SIZE=large or compact"),
    };
    let [width, height] = size;
    let session = Session::start_visual(size);
    let seat = &session.seat;
    let processes = Processes::for_session(&session);
    let toolbar = seat.wait("history before opening browser", |f| {
        if (f.width, f.height) != (width, height) {
            return None;
        }
        history_search(f, width)?;
        (0..100)
            .find(|&y| f.pixel(width / 2, y) == [30, 24, 28])
            .map(|top| top as f32 + 46.)
    });
    seat.click([width as f32 - 50., toolbar]);
    let rule = |expected: u32| {
        seat.wait("divider at expected limit", |f| {
            f.vertical_rule(
                expected.saturating_sub(3),
                expected + 4,
                &[[60, 51, 57], [90, 77, 86]],
            )
        })
    };
    let center = rule(width / 2);
    let y = height as f32 / 2.;
    let right_min = if width == 1920 { 1247 } else { 722 };
    seat.drag([center as f32, y], [width as f32 - 10., y]);
    let right = rule(right_min);
    println!("divider at browser minimum: x={right}");
    seat.move_pointer([width as f32 - 100., y]);
    seat.capture("browser-at-minimum");
    // Consecutive presses must not be interpreted as a double-click.
    std::thread::sleep(std::time::Duration::from_millis(450));
    seat.drag([right as f32, y], [10., y]);
    let left = rule(411);
    println!("divider at history minimum: x={left}");
    seat.move_pointer([100., y]);
    seat.capture("history-at-minimum");
    std::thread::sleep(std::time::Duration::from_millis(450));
    seat.click([left as f32, y]);
    seat.click([left as f32, y]);
    rule(width / 2);
    assert!(processes.helper().is_empty());
    seat.capture("divider-reset");
    session.quit_closed_only();
}

#[cfg(feature = "clipboard-fixture")]
mod pinned;
