use super::*;
use radiance_browser::{PIN_ICON_BYTES, ProfileMode};

fn row(id: u64) -> ChromeTab {
    ChromeTab {
        id,
        profile_id: None,
        mode: ProfileMode::Ephemeral,
        pin_id: None,
        dormant: false,
        restorable: false,
        title: "private title".into(),
        uri: "https://example.test/private-query".into(),
        icon: None,
        loading: false,
        has_page: true,
        can_back: false,
        can_forward: false,
        can_pin: true,
        can_hibernate: false,
    }
}
fn packet<T: serde::Serialize>(msg: &T) -> Vec<u8> {
    let data = serde_json::to_vec(msg).unwrap();
    let mut wire = (data.len() as u32).to_be_bytes().to_vec();
    wire.extend(data);
    wire
}
fn rejects_command(command: HostCommand) {
    let mut wire = Vec::new();
    assert!(write_command(&mut wire, &command).is_err());
    assert!(wire.is_empty());
    assert!(read_command(&packet(&command)[..]).is_err());
}

#[test]
fn seed_is_metadata_only_and_uses_exact_high_water_and_unique_identities() {
    let mut tabs = vec![row(14).seed(), row(7).seed()];
    tabs[0].pin_id = Some(4);
    let seed = ChromeBootstrap {
        active: Some(7),
        tabs: tabs.clone(),
        next_id: 20,
    };
    let mut wire = Vec::new();
    write_command(&mut wire, &HostCommand::ChromeBootstrap(seed.clone())).unwrap();
    let HostCommand::ChromeBootstrap(decoded) = read_command(&wire[..]).unwrap() else {
        panic!()
    };
    assert_eq!(seed, decoded);
    for bad in [
        ChromeBootstrap {
            active: Some(1),
            ..seed.clone()
        },
        ChromeBootstrap {
            active: None,
            ..seed.clone()
        },
        ChromeBootstrap {
            next_id: 14,
            ..seed.clone()
        },
        ChromeBootstrap {
            next_id: u64::MAX,
            ..seed.clone()
        },
        ChromeBootstrap {
            tabs: vec![tabs[0], tabs[0]],
            ..seed.clone()
        },
        ChromeBootstrap {
            tabs: vec![
                tabs[0],
                ChromeSeed {
                    pin_id: Some(4),
                    ..tabs[1]
                },
            ],
            ..seed.clone()
        },
        ChromeBootstrap {
            tabs: vec![
                tabs[0],
                ChromeSeed {
                    mode: ProfileMode::Persistent,
                    ..tabs[1]
                },
            ],
            ..seed.clone()
        },
    ] {
        rejects_command(HostCommand::ChromeBootstrap(bad));
    }
    assert!(
        ChromeBootstrap {
            tabs: vec![],
            active: None,
            next_id: 1
        }
        .valid()
    );
}

#[test]
fn navigation_and_projection_reject_invalid_sizes_on_read_and_write_and_redact_debug() {
    let action = ChromeActionRequest {
        serial: 1,
        action: ChromeAction::Navigate {
            id: 1,
            text: "secret-words".into(),
        },
    };
    let mut wire = Vec::new();
    write_command(&mut wire, &HostCommand::ChromeAction(action.clone())).unwrap();
    let HostCommand::ChromeAction(again) = read_command(&wire[..]).unwrap() else {
        panic!()
    };
    assert_eq!(action, again);
    assert!(!format!("{:?}", HostCommand::ChromeAction(action)).contains("secret"));
    for text in [
        String::new(),
        "   ".into(),
        "a\n".into(),
        "x".repeat(CHROME_ADDRESS_LIMIT + 1),
    ] {
        rejects_command(HostCommand::ChromeAction(ChromeActionRequest {
            serial: 1,
            action: ChromeAction::Navigate { id: 1, text },
        }));
    }
    rejects_command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 1,
        action: ChromeAction::Stop(0),
    }));
    rejects_command(HostCommand::ChromeAction(ChromeActionRequest {
        serial: 0,
        action: ChromeAction::Stop(1),
    }));
    let snap = ChromeSnapshot {
        revision: 1,
        last_action_serial: 0,
        tabs: vec![row(1)],
        active: Some(1),
    };
    let event = HostEvent::ChromeState(snap.clone());
    assert!(!format!("{event:?}").contains("private"));
    let mut wire = Vec::new();
    write_event(&mut wire, &event).unwrap();
    let HostEvent::ChromeState(again) = read_event(&wire[..]).unwrap() else {
        panic!()
    };
    assert_eq!(snap, again);
    for bad in [
        ChromeSnapshot {
            revision: 0,
            ..snap.clone()
        },
        ChromeSnapshot {
            tabs: vec![ChromeTab {
                icon: Some(vec![0; PIN_ICON_BYTES + 1]),
                ..row(1)
            }],
            ..snap.clone()
        },
        ChromeSnapshot {
            tabs: vec![ChromeTab {
                title: "a".repeat(CHROME_TITLE_LIMIT + 1),
                ..row(1)
            }],
            ..snap.clone()
        },
        ChromeSnapshot {
            tabs: vec![row(1); CHROME_TAB_LIMIT + 1],
            ..snap.clone()
        },
    ] {
        let event = HostEvent::ChromeState(bad);
        assert!(write_event(Vec::new(), &event).is_err());
        assert!(read_event(&packet(&event)[..]).is_err());
    }
}

#[test]
fn expensive_inventory_never_drops_active_address_or_produces_partial_background_urls() {
    let mut base = row(1);
    base.uri = "\\".repeat(CHROME_ADDRESS_LIMIT);
    base.title = "\"".repeat(CHROME_TITLE_LIMIT);
    base.icon = Some(vec![255; PIN_ICON_BYTES]);
    let active = CHROME_TAB_LIMIT as u64 / 2;
    let mut snap = ChromeSnapshot {
        revision: 9,
        last_action_serial: 0,
        active: Some(active),
        tabs: (1..=CHROME_TAB_LIMIT as u64)
            .map(|id| ChromeTab { id, ..base.clone() })
            .collect(),
    };
    assert!(!snap.valid());
    assert!(write_event(Vec::new(), &HostEvent::ChromeState(snap.clone())).is_err());
    assert!(snap.fit_wire_budget() && snap.valid());
    let selected = snap.tabs.iter().find(|t| t.id == active).unwrap();
    assert_eq!(selected.uri, base.uri);
    assert_eq!(selected.icon, base.icon);
    assert!(
        snap.tabs
            .iter()
            .all(|t| t.uri.is_empty() || t.uri == base.uri)
    );
    let conservative = snap.byte_cost();
    let mut wire = Vec::new();
    write_event(&mut wire, &HostEvent::ChromeState(snap)).unwrap();
    assert!(wire.len() <= conservative);
    assert!(read_event(&wire[..]).is_ok());
}

#[test]
fn a_generation_never_resurrects_a_retired_id_or_reassigns_a_live_principal() {
    let blank = |id| ChromeTab {
        has_page: false,
        can_pin: false,
        ..row(id)
    };
    let first = ChromeSnapshot {
        revision: 1,
        last_action_serial: 0,
        tabs: vec![
            ChromeTab {
                pin_id: Some(17),
                dormant: true,
                ..blank(4)
            },
            blank(2),
        ],
        active: Some(2),
    };
    let boot = ChromeBootstrap {
        tabs: first.tabs.iter().map(|t| t.seed()).collect(),
        active: Some(2),
        next_id: 9,
    };
    let mut bad_first = first.clone();
    bad_first.tabs[0].dormant = false;
    assert!(ChromeSequence::start(&boot, &bad_first).is_none());
    let mut seq = ChromeSequence::start(&boot, &first).unwrap();
    let step = |ids: &[u64], revision| ChromeSnapshot {
        tabs: ids.iter().copied().map(blank).collect(),
        revision,
        last_action_serial: 0,
        active: ids.first().copied(),
    };
    let mut moved_pin = step(&[11, 2], 2);
    moved_pin.tabs[0].pin_id = Some(17);
    assert!(!seq.accept(&moved_pin));
    assert!(!seq.accept(&step(&[5, 2], 2))); // Retired even before bootstrap.
    assert!(seq.accept(&step(&[12, 9, 2], 4))); // Reordered, skipped revisions and allocations.
    let mut reassigned = step(&[12, 9, 2], 5);
    reassigned.tabs[0].profile_id = Some(1);
    assert!(!seq.accept(&reassigned));
    assert!(!seq.accept(&step(&[12, 9, 2], 4)));
    assert!(seq.accept(&step(&[12, 2], 6)));
    assert!(!seq.accept(&step(&[9, 12, 2], 7)));
    assert!(!seq.accept(&step(&[u64::MAX, 2], 7)));
    assert!(seq.accept(&step(&[14], 7)));
}

#[test]
fn suspended_history_is_distinct_from_cold_dormancy_and_a_live_page() {
    let suspended = ChromeTab {
        has_page: false,
        restorable: true,
        can_pin: false,
        ..row(1)
    };
    assert!(suspended.valid());
    assert!(
        !ChromeTab {
            has_page: true,
            ..suspended.clone()
        }
        .valid()
    );
    assert!(
        !ChromeTab {
            pin_id: Some(7),
            dormant: true,
            ..suspended.clone()
        }
        .valid()
    );
    let snapshot = ChromeSnapshot {
        revision: 1,
        last_action_serial: 0,
        active: Some(1),
        tabs: vec![suspended],
    };
    let boot = ChromeBootstrap {
        active: Some(1),
        next_id: 2,
        tabs: snapshot.tabs.iter().map(ChromeTab::seed).collect(),
    };
    // A seed never carries native back/forward history to a new host.
    assert!(ChromeSequence::start(&boot, &snapshot).is_none());
    let mut wire = Vec::new();
    write_event(&mut wire, &HostEvent::ChromeState(snapshot.clone())).unwrap();
    let HostEvent::ChromeState(decoded) = read_event(&wire[..]).unwrap() else {
        panic!()
    };
    assert_eq!(snapshot, decoded);
}

#[test]
fn command_receipt_advances_even_without_a_page_change_and_cannot_regress() {
    let blank = ChromeTab {
        has_page: false,
        can_pin: false,
        ..row(1)
    };
    let initial = ChromeSnapshot {
        revision: 1,
        last_action_serial: 0,
        active: Some(1),
        tabs: vec![blank],
    };
    let bootstrap = ChromeBootstrap {
        active: Some(1),
        tabs: initial.tabs.iter().map(ChromeTab::seed).collect(),
        next_id: 2,
    };
    assert!(
        ChromeSequence::start(
            &bootstrap,
            &ChromeSnapshot {
                last_action_serial: 1,
                ..initial.clone()
            }
        )
        .is_none()
    );
    let mut state = ChromeSequence::start(&bootstrap, &initial).unwrap();
    let ignored = ChromeSnapshot {
        revision: 2,
        last_action_serial: 1,
        ..initial.clone()
    };
    assert!(state.accept(&ignored)); // No other state changed.
    let coalesced = ChromeSnapshot {
        revision: 3,
        last_action_serial: 5,
        ..initial.clone()
    };
    assert!(state.accept(&coalesced));
    assert!(!state.accept(&ChromeSnapshot {
        revision: 4,
        last_action_serial: 4,
        ..initial.clone()
    }));
    assert!(state.accept(&ChromeSnapshot {
        revision: 4,
        last_action_serial: 5,
        ..initial
    }));
}

#[test]
fn replacement_receipt_requires_nonzero_serial_and_a_valid_origin() {
    let origin = BrowserOrigin {
        page: "https://example.test/private".into(),
        suggested: "safe.zip".into(),
        profile_id: None,
        profile_mode: ProfileMode::Ephemeral,
    };
    rejects_command(HostCommand::ChromeReplacement {
        serial: 0,
        origin: origin.clone(),
    });
    rejects_command(HostCommand::ChromeReplacement {
        serial: 1,
        origin: BrowserOrigin {
            page: "file:///private".into(),
            ..origin.clone()
        },
    });
    rejects_command(HostCommand::ChromeReplacement {
        serial: 1,
        origin: BrowserOrigin {
            profile_id: Some(0),
            ..origin.clone()
        },
    });
    let mut wire = Vec::new();
    let request = HostCommand::ChromeReplacement {
        serial: 1,
        origin: origin.clone(),
    };
    assert!(!format!("{request:?}").contains("private"));
    write_command(&mut wire, &request).unwrap();
    let HostCommand::ChromeReplacement {
        serial,
        origin: received,
    } = read_command(&wire[..]).unwrap()
    else {
        panic!()
    };
    assert_eq!(serial, 1);
    assert_eq!(origin, received);
}

#[test]
fn replacement_rejection_is_explicit_and_rejects_zero_serial() {
    let invalid = HostEvent::ChromeReplacementRejected { serial: 0 };
    assert!(read_event(&packet(&invalid)[..]).is_err());
    assert!(write_event(Vec::new(), &invalid).is_err());
    let mut wire = Vec::new();
    write_event(
        &mut wire,
        &HostEvent::ChromeReplacementRejected { serial: 7 },
    )
    .unwrap();
    assert!(matches!(
        read_event(&wire[..]),
        Ok(HostEvent::ChromeReplacementRejected { serial: 7 })
    ));
}
