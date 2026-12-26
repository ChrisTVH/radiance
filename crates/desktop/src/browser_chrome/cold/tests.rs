use super::*;
use radiance_browser::ProfileDraft;

fn pin(id: u64, profile: Option<u64>) -> PinnedTab {
    PinnedTab {
        id,
        page: PinnedPage {
            profile,
            mode: if profile.is_some() {
                ProfileMode::Persistent
            } else {
                ProfileMode::Ephemeral
            },
            url: format!("https://example.test/private/{id}"),
            title: format!("Private {id}"),
            icon: None,
        },
    }
}

#[test]
fn defaults_and_sixty_four_pins_stay_cold_until_explicit_demand() {
    let mut catalog = ProfileCatalog::default();
    let profile = catalog
        .upsert(
            None,
            ProfileDraft {
                name: "Named".into(),
                mode: ProfileMode::Persistent,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(catalog.set_default(Some(profile)));
    let pins = (1..=64).rev().map(|id| pin(id, Some(profile))).collect();
    let mut ws = ColdWorkspace::new(&catalog, pins).unwrap();
    let initial = ws.snapshot();
    assert!(initial.valid() && ws.bootstrap().valid());
    assert_eq!(initial.tabs.len(), 65);
    assert!(
        initial.tabs[..64]
            .iter()
            .enumerate()
            .all(|(i, t)| t.dormant && !t.has_page && t.pin_id == Some(i as u64 + 1))
    );
    let blank = initial.active.unwrap();
    assert_eq!(initial.tabs.last().unwrap().profile_id, Some(profile));
    assert_eq!(
        ws.apply(ChromeAction::Select(blank), &catalog),
        ColdEffect::Ignored
    );
    let id = initial.tabs[0].id;
    assert_eq!(
        ws.apply(ChromeAction::Select(id), &catalog),
        ColdEffect::Demand(ChromeAction::Select(id))
    );
    assert_eq!(ws.snapshot(), initial);
    assert!(
        !serde_json::to_string(&ws.bootstrap())
            .unwrap()
            .contains("example.test")
    );
    assert_eq!(
        ws.apply(ChromeAction::Add(None), &catalog),
        ColdEffect::Changed
    );
    assert_eq!(
        ws.snapshot().tabs.last().unwrap().mode,
        ProfileMode::Ephemeral
    );
    let nav = ChromeAction::Navigate {
        id: ws.snapshot().active.unwrap(),
        text: "private query".into(),
    };
    assert_eq!(ws.apply(nav.clone(), &catalog), ColdEffect::Demand(nav));
    assert_eq!(
        ws.apply(
            ChromeAction::Navigate {
                id: blank,
                text: "stale".into()
            },
            &catalog
        ),
        ColdEffect::Ignored
    );
}

#[test]
fn close_and_unpin_only_apply_after_exact_persisted_confirmation() {
    let catalog = ProfileCatalog::default();
    let saved = pin(18, None);
    let mut ws = ColdWorkspace::new(&catalog, vec![saved.clone()]).unwrap();
    let initial = ws.snapshot();
    let id = initial.tabs[0].id;
    for close in [false, true] {
        let action = if close {
            ChromeAction::Close(id)
        } else {
            ChromeAction::Unpin(id)
        };
        assert_eq!(
            ws.apply(action, &catalog),
            ColdEffect::RemovePin {
                tab: id,
                expected: saved.clone(),
                close
            }
        );
        assert_eq!(ws.snapshot(), initial);
    }
    let mut stale = saved.clone();
    stale.page.title.push('!');
    assert_eq!(
        ws.confirm_pin_removal(id, &stale, false),
        ColdEffect::Ignored
    );
    assert_eq!(ws.snapshot(), initial);
    assert_eq!(
        ws.confirm_pin_removal(id, &saved, false),
        ColdEffect::Changed
    );
    let updated = ws.snapshot();
    let tab = updated.tabs.iter().find(|t| t.id == id).unwrap();
    assert!(!tab.dormant && !tab.has_page && !tab.can_pin && tab.pin_id.is_none());
    assert_eq!(tab.uri, saved.page.url);
    assert!(updated.revision > initial.revision && ws.bootstrap().valid());
    assert_eq!(
        ws.confirm_pin_removal(id, &saved, true),
        ColdEffect::Ignored
    );
    assert_eq!(
        ws.apply(ChromeAction::Select(id), &catalog),
        ColdEffect::Changed
    );
}

#[test]
fn close_others_preserves_pins_target_selection_and_never_reuses_ids() {
    let catalog = ProfileCatalog::default();
    let mut ws = ColdWorkspace::new(&catalog, vec![pin(17, None)]).unwrap();
    let target = ws.snapshot().active.unwrap();
    ws.apply(ChromeAction::Add(None), &catalog);
    let retired = ws.snapshot().active.unwrap();
    ws.apply(ChromeAction::Add(None), &catalog);
    let active = ws.snapshot().active.unwrap();
    assert_eq!(
        ws.apply(ChromeAction::CloseOthers(target), &catalog),
        ColdEffect::Changed
    );
    let state = ws.snapshot();
    assert_eq!(state.tabs.len(), 3);
    assert_eq!(state.active, Some(active));
    assert!(state.tabs.iter().all(|t| t.id != retired));
    assert!(state.tabs[0].dormant);
    assert_eq!(
        ws.apply(ChromeAction::Close(active), &catalog),
        ColdEffect::Changed
    );
    assert_eq!(ws.snapshot().active, Some(target));
    assert_eq!(
        ws.apply(ChromeAction::Close(target), &catalog),
        ColdEffect::Closed
    );
    assert_eq!(ws.snapshot().active, None);
    assert!(ws.bootstrap().next_id > active);
}

#[test]
fn stale_profile_and_changed_pin_cannot_reuse_an_identity_for_a_new_principal() {
    let mut catalog = ProfileCatalog::default();
    let p = catalog
        .upsert(
            None,
            ProfileDraft {
                name: "Named".into(),
                mode: ProfileMode::Persistent,
                ..Default::default()
            },
        )
        .unwrap();
    catalog.set_default(Some(p));
    let private = pin(28, Some(p));
    let mut ws = ColdWorkspace::new(&catalog, vec![private.clone(), pin(17, None)]).unwrap();
    let initial = ws.snapshot();
    let private_id = initial
        .tabs
        .iter()
        .find(|t| t.pin_id == Some(28))
        .unwrap()
        .id;
    let stable_id = initial
        .tabs
        .iter()
        .find(|t| t.pin_id == Some(17))
        .unwrap()
        .id;
    assert!(catalog.remove(p));
    assert_eq!(
        ws.apply(ChromeAction::Select(private_id), &catalog),
        ColdEffect::Ignored
    );
    assert_eq!(ws.reconcile_catalog(&catalog), ColdEffect::Changed);
    assert!(ws.snapshot().tabs.iter().all(|t| t.profile_id.is_none()));
    assert_eq!(
        ws.confirm_pin_removal(private_id, &private, true),
        ColdEffect::Ignored
    );
    let mut updated = pin(17, None);
    updated.page.title.push('!');
    assert_eq!(
        ws.reconcile_pins(&catalog, vec![updated.clone(), pin(29, None)]),
        Some(true)
    );
    assert!(
        ws.snapshot()
            .tabs
            .iter()
            .any(|t| t.id == stable_id && t.title == updated.page.title)
    );
    let state = ws.snapshot();
    assert_eq!(
        ws.reconcile_pins(&catalog, vec![updated.clone(), updated]),
        None
    );
    assert_eq!(ws.snapshot(), state);
}

#[test]
fn tab_count_is_bounded_and_failed_add_never_changes_selection_or_revision() {
    let catalog = ProfileCatalog::default();
    let mut ws = ColdWorkspace::new(&catalog, vec![]).unwrap();
    for _ in 1..CHROME_TAB_LIMIT {
        assert_eq!(
            ws.apply(ChromeAction::Add(None), &catalog),
            ColdEffect::Changed
        );
    }
    let state = ws.snapshot();
    assert_eq!(
        ws.apply(ChromeAction::Add(None), &catalog),
        ColdEffect::Ignored
    );
    assert_eq!(ws.snapshot(), state);
}
