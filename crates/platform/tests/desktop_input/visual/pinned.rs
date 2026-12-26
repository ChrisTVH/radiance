//! Opt-in real tab pinning and its visible compact strip geometry.
use super::{document, history_search};
use crate::{Frame, Session, page, processes::Processes};

/// Two consecutive rows of the actual accent rule, not text glyphs.
fn tab_accents(f: &Frame) -> Vec<[u32; 3]> {
    let accent = |x, y| {
        f.pixel(x, y)
            .into_iter()
            .zip([139, 176, 192])
            .all(|(a, b)| a.abs_diff(b) <= 8)
    };
    for y in 35..130.min(f.height.saturating_sub(1)) {
        let mut runs = vec![];
        let mut x = 0;
        let end = f.width.min(500);
        while x < end {
            if !(accent(x, y) && accent(x, y + 1)) {
                x += 1;
                continue;
            }
            let start = x;
            while x < end && accent(x, y) && accent(x, y + 1) {
                x += 1;
            }
            if x - start >= 32 {
                runs.push([start, x - 1, y]);
            }
        }
        if runs.first().is_some_and(|r| r[0] < 45) {
            return runs;
        }
    }
    vec![]
}

#[test]
#[ignore = "opt-in real pin menu, synthetic private profile/keyring and loopback document"]
fn actual_pinned_tab_visual() {
    let [width, height] = [1920, 1080];
    let session = Session::start_visual([width, height]);
    let seat = &session.seat;
    let processes = Processes::for_session(&session);
    let toolbar = seat.wait("private history", |f| {
        if (f.width, f.height) != (width, height) {
            return None;
        }
        history_search(f, width)?;
        (0..100)
            .find(|&y| f.pixel(width / 2, y) == [30, 24, 28])
            .map(|v| v as f32 + 46.)
    });
    seat.click([width as f32 - 50., toolbar]);
    seat.move_pointer([width as f32 * 0.75, height as f32 * 0.25]);
    seat.wait("split Home", |f| {
        f.field(width / 2, width, height / 4, height * 4 / 5)
    });
    seat.key(87);
    seat.wait("expanded Home", |f| {
        f.field(0, width, height / 4, height * 4 / 5)
            .filter(|p| (p[0] - width as f32 / 2.).abs() < 30.)
    });
    let (url, server) = page::serve_visual(document::HTML);
    seat.paste(&url);
    seat.copy(&url);
    seat.key(28);
    seat.wait("real local page", |f| f.marker([231, 245, 246]));
    server.join().unwrap();
    assert_eq!(processes.helper().len(), 1);

    let normal = seat.wait("ordinary selected tab accent", |f| {
        let r = tab_accents(f);
        r.first().copied().filter(|r| r[1] - r[0] >= 90)
    });
    // Exercise the actual tab context menu. The top card border is wider
    // than a tab and remains a continuous rule below the strip.
    let point = [(normal[0] + 20) as f32, normal[2] as f32 - 17.];
    seat.button_at(3, point);
    seat.wait("actual pin context menu", |f| {
        let rule = |x, y| {
            f.pixel(x, y)
                .into_iter()
                .zip([90, 77, 86])
                .all(|(a, b)| a.abs_diff(b) <= 10)
        };
        (normal[2]..normal[2] + 30)
            .any(|y| (normal[0]..normal[0] + 35).any(|x| (x..x + 205).all(|xx| rule(xx, y))))
            .then_some(())
    });
    seat.capture("pin-menu");
    // Last enabled item is Pin for an ordinary committed single tab. If
    // the capability is denied, the following 40px pin assertion fails.
    seat.key(103); // ArrowUp
    seat.key(28);
    let pin = seat.wait("compact pinned accent on real selected page", |f| {
        tab_accents(f)
            .first()
            .copied()
            .filter(|r| (38..=42).contains(&(r[1] - r[0] + 1)))
    });
    println!("ordinary={normal:?}; pinned={pin:?}");
    seat.move_pointer([width as f32 * 0.75, height as f32 * 0.25]);
    seat.capture("pinned-page");

    // Leave the real document alive while opening a blank, ordinary tab.
    // Its underline must remain visible even though it is no longer active.
    let field = seat.wait("local native input", |f| f.marker([231, 245, 246]));
    seat.focus_field(field);
    seat.paste("Consulta fijada");
    seat.copy("Consulta fijada");
    seat.key(107);
    seat.shortcut(20);
    let accents = seat.wait("inactive pin beside selected Home", |f| {
        let r = tab_accents(f);
        (r.len() >= 2
            && (38..=42).contains(&(r[0][1] - r[0][0] + 1))
            && r[1][1] - r[1][0] >= 90
            && f.field(0, width, height / 4, height * 4 / 5).is_some())
        .then_some(r)
    });
    assert_eq!(
        accents[0], pin,
        "inactive pin retains the exact accent geometry"
    );
    assert_eq!(processes.helper().len(), 1);
    seat.move_pointer([width as f32 * 0.75, height as f32 * 0.25]);
    seat.capture("pinned-with-home");
    seat.shortcut(17); // Return to the actual pinned document.
    let field = seat.wait("same pinned page retained", |f| f.marker([231, 245, 246]));
    seat.focus_field(field);
    seat.copy("Consulta fijada");
    session.quit();
}
