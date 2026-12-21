//! Session connection, watcher registration, retry and publication ordering.
use super::{Display, State, Update, badge, item, menu};
use std::{sync::Arc, time::Duration};
use tokio::{sync::watch, time};
use zbus::{Connection, OwnedVariant, connection, fdo};

pub(super) const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const PROBE_INTERVAL: Duration = Duration::from_secs(2);
const CALL_TIMEOUT: Duration = Duration::from_millis(500);

pub(super) async fn run(state: Arc<State>, mut updates: watch::Receiver<Option<Update>>) {
    let mut retry = PROBE_INTERVAL;
    loop {
        if updates.has_changed().is_err() {
            return;
        }
        // On Linux zbus uses the user runtime socket when no address is exported.
        // It does not start a bus or fall back to the system bus.
        let open = connection::Builder::session()
            .serve_at(item::PATH, item::StatusItem(Arc::clone(&state)))
            .serve_at(menu::PATH, menu::bounded(Arc::clone(&state)))
            .build();
        if let Ok(Ok(connection)) = time::timeout(CALL_TIMEOUT, open).await {
            retry = PROBE_INTERVAL;
            *state.display.lock().unwrap() = Display::default();
            updates.mark_changed(); // Republish the latest snapshot on a fresh connection.
            if serve(&connection, &state, &mut updates).await {
                return;
            }
            state.set_available(false);
        }
        // The deadline stays fixed across coalesced UI updates; dropping the sender
        // interrupts even the longest backoff immediately.
        let deadline = time::Instant::now() + retry;
        loop {
            tokio::select! {
                biased;
                _ = time::sleep_until(deadline) => break,
                updated = updates.changed() => if updated.is_err() { return; },
            }
        }
        retry = (retry * 2).min(Duration::from_secs(30));
    }
}

// True when the UI shut down; only a disconnected transport should be reopened.
async fn serve(
    connection: &Connection,
    state: &State,
    updates: &mut watch::Receiver<Option<Update>>,
) -> bool {
    let mut probe_timer = time::interval(PROBE_INTERVAL);
    probe_timer.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut registered = None;
    loop {
        tokio::select! {
            _ = connection.closed() => return false,
            changed = updates.changed() => {
                if changed.is_err() { break; }
                let update = *updates.borrow_and_update();
                if let Some(update) = update {
                    let first = state.display.lock().unwrap().pixmaps.is_empty();
                    let _ = time::timeout(CALL_TIMEOUT, publish(connection, state, update)).await;
                    if first {
                        check_watcher(connection, state, &mut registered, false).await;
                    }
                }
            }
            _ = probe_timer.tick() => check_watcher(connection, state, &mut registered, true).await,
        }
    }
    let badge_visible = state.display.lock().unwrap().count.is_some_and(|n| n != 0);
    if badge_visible {
        let _ = time::timeout(CALL_TIMEOUT, badge::publish(connection, 0)).await;
    }
    true
}

async fn check_watcher(
    connection: &Connection,
    state: &State,
    registered: &mut Option<String>,
    replay_badge: bool,
) {
    if state.display.lock().unwrap().pixmaps.is_empty() {
        return;
    }
    let probe = async {
        let bus = fdo::DBusProxy::new(connection).await?;
        let owner = bus
            .get_name_owner(zbus::names::BusName::try_from(WATCHER)?)
            .await?;
        // Use the unique owner and uncached properties; the watcher can restart.
        let reply = connection
            .call_method(
                Some(owner.as_str()),
                "/StatusNotifierWatcher",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(WATCHER, "IsStatusNotifierHostRegistered"),
            )
            .await?;
        let host: OwnedVariant = reply.body().deserialize()?;
        if !bool::try_from(host).unwrap_or(false) {
            return Ok::<_, zbus::Error>(None);
        }
        if registered.as_deref() != Some(owner.as_str()) {
            connection
                .call_method(
                    Some(owner.as_str()),
                    "/StatusNotifierWatcher",
                    Some(WATCHER),
                    "RegisterStatusNotifierItem",
                    &(item::PATH,),
                )
                .await?;
        }
        Ok(Some(owner.to_string()))
    };
    let owner = time::timeout(CALL_TIMEOUT, probe)
        .await
        .ok()
        .and_then(Result::ok)
        .flatten();
    let newly_registered = owner.is_some() && owner != *registered;
    *registered = owner;
    state.set_available(registered.is_some());
    if newly_registered && replay_badge {
        // The launcher count is a broadcast, not a queryable property. A new panel
        // missed the old broadcast, even if the count has not changed since.
        let count = state.display.lock().unwrap().count.unwrap_or_default();
        if count != 0 {
            let _ = time::timeout(CALL_TIMEOUT, badge::publish(connection, count)).await;
        }
    }
}

async fn publish(
    connection: &Connection,
    state: &State,
    (icons, tooltip, spanish, count): Update,
) -> zbus::Result<()> {
    let pixmaps = item::argb(icons);
    let (icon_changed, tooltip_changed, language_changed, count_changed, revision) = {
        let mut display = state.display.lock().unwrap();
        let icon_changed = display.pixmaps != pixmaps;
        let tooltip_changed = display.tooltip != tooltip;
        let language_changed = display.spanish != spanish;
        let count_changed = display.count != Some(count);
        if language_changed {
            display.revision = display.revision.wrapping_add(1);
        }
        display.pixmaps = pixmaps;
        display.tooltip = tooltip;
        display.spanish = spanish;
        display.count = Some(count);
        (
            icon_changed,
            tooltip_changed,
            language_changed,
            count_changed,
            display.revision,
        )
    };
    item::emit_changes(connection, icon_changed, tooltip_changed).await?;
    if language_changed {
        menu::emit_layout_update(connection, revision).await?;
    }
    if count_changed {
        badge::publish(connection, count).await?;
    }
    Ok(())
}
