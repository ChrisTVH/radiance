mod bounded_menu;

use super::{Event, Icons};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::{sync::watch, time};
use zbus::{
    Connection, ObjectPath, OwnedVariant, Str, Structure, Variant, connection, fdo, interface,
};

const ITEM: &str = "/StatusNotifierItem";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "/MenuBar";
#[cfg(test)]
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const PROBE_INTERVAL: Duration = Duration::from_secs(2);
const CALL_TIMEOUT: Duration = Duration::from_millis(500);

type Pixmaps = Vec<(i32, i32, Vec<u8>)>;
type Properties = HashMap<String, OwnedVariant>;
type Layout = (i32, Properties, Vec<OwnedVariant>);
type MenuEvent = (i32, String, OwnedVariant, u32);
type Update = (Icons, &'static str, bool, u16);

pub(crate) struct Tray {
    available: Arc<AtomicBool>,
    updates: Option<watch::Sender<Option<Update>>>,
    worker: Option<JoinHandle<()>>,
}

impl Tray {
    pub(crate) fn start(callback: impl Fn(Event) + Send + 'static) -> Self {
        // The UI cursor never waits for D-Bus and intermediate updates coalesce.
        let (updates, receiver) = watch::channel(None);
        let available = Arc::new(AtomicBool::new(false));
        let state = Arc::new(State {
            available: Arc::clone(&available),
            callback: Mutex::new(Box::new(callback)),
            display: Mutex::new(Display::default()),
        });
        let worker = thread::Builder::new()
            .name("radiance-tray".into())
            .spawn(move || {
                if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    runtime.block_on(run(Arc::clone(&state), receiver));
                }
                state.set_available(false);
            })
            .ok();
        Self {
            available,
            updates: Some(updates),
            worker,
        }
    }

    pub(crate) fn is_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }

    pub(crate) fn set_icon(&self, icons: Icons, tooltip: &'static str, spanish: bool, count: u16) {
        if (1..=4).contains(&icons.len())
            && tooltip.len() <= 256
            && !tooltip.contains('\0')
            && icons.iter().all(|&(size, rgba)| {
                (1..=64).contains(&size) && rgba.len() == (size * size * 4) as usize
            })
            && let Some(updates) = &self.updates
        {
            let _ = updates.send(Some((icons, tooltip, spanish, count)));
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.updates.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Display {
    pixmaps: Pixmaps,
    tooltip: &'static str,
    spanish: bool,
    revision: u32,
    count: Option<u16>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            pixmaps: Vec::new(),
            tooltip: "",
            spanish: false,
            revision: 1,
            count: None,
        }
    }
}

struct State {
    available: Arc<AtomicBool>,
    callback: Mutex<Box<dyn Fn(Event) + Send>>,
    display: Mutex<Display>,
}

impl State {
    fn send(&self, event: Event) {
        (self.callback.lock().unwrap())(event);
    }

    fn set_available(&self, value: bool) {
        if self.available.swap(value, Ordering::AcqRel) != value {
            self.send(Event::Available(value));
        }
    }

    fn menu_event(&self, id: i32, event: &str) {
        if event == "clicked" && self.available.load(Ordering::Acquire) {
            match id {
                1 => self.send(Event::Activate),
                2 => self.send(Event::Quit),
                _ => {}
            }
        }
    }
}

struct StatusItem(Arc<State>);

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusItem {
    #[zbus(name = "Activate")]
    fn activate(&self, _x: i32, _y: i32) {
        self.0.menu_event(1, "clicked");
    }

    #[zbus(name = "SecondaryActivate")]
    fn secondary_activate(&self, _x: i32, _y: i32) {
        if self.0.available.load(Ordering::Acquire) {
            self.0.send(Event::Toggle);
        }
    }

    #[zbus(name = "ContextMenu")]
    fn context_menu(&self, _x: i32, _y: i32) {}

    #[zbus(name = "Scroll")]
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "radiance"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Radiance"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str(MENU).unwrap()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property(emits_changed_signal = "invalidates"))]
    fn icon_name(&self) -> &str {
        if self.0.display.lock().unwrap().pixmaps.is_empty() {
            "radiance"
        } else {
            ""
        }
    }

    #[zbus(property(emits_changed_signal = "invalidates"))]
    fn icon_pixmap(&self) -> Pixmaps {
        self.0.display.lock().unwrap().pixmaps.clone()
    }

    #[zbus(property(emits_changed_signal = "invalidates"), name = "ToolTip")]
    fn tooltip(&self) -> (&str, Pixmaps, &str, &str) {
        (
            "",
            Vec::new(),
            "Radiance",
            self.0.display.lock().unwrap().tooltip,
        )
    }

    #[zbus(signal)]
    async fn new_icon(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal, name = "NewToolTip")]
    async fn new_tooltip(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;
}

fn known(id: i32) -> bool {
    (0..=2).contains(&id)
}

fn require_item(id: i32) -> fdo::Result<()> {
    if known(id) {
        Ok(())
    } else {
        Err(fdo::Error::InvalidArgs("Unknown menu item".into()))
    }
}

fn text_value(s: &str) -> OwnedVariant {
    Str::from(s).to_owned().into()
}

fn menu_item(id: i32, spanish: bool, keys: &[String]) -> Properties {
    let mut result = Properties::new();
    if id == 0 {
        result.insert("children-display".into(), text_value("submenu"));
    } else {
        let label = match (spanish, id) {
            (true, 1) => "Abrir Radiance",
            (true, _) => "Salir de Radiance",
            (false, 1) => "Open Radiance",
            (false, _) => "Quit Radiance",
        };
        result.insert("label".into(), text_value(label));
        result.insert("enabled".into(), true.into());
        result.insert("visible".into(), true.into());
    }
    if !keys.is_empty() {
        result.retain(|key, _| keys.contains(key));
    }
    result
}

fn layout_variant(layout: Layout) -> fdo::Result<OwnedVariant> {
    OwnedVariant::try_from(Variant::from(Structure::from(layout)))
        .map_err(|error| fdo::Error::Failed(error.to_string()))
}

struct Menu(Arc<State>);

#[interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(out_args("revision", "layout"))]
    fn get_layout(&self, id: i32, depth: i32, keys: Vec<String>) -> fdo::Result<(u32, Layout)> {
        require_item(id)?;
        let display = self.0.display.lock().unwrap();
        let children = if id == 0 && depth != 0 {
            (1..=2)
                .map(|i| layout_variant((i, menu_item(i, display.spanish, &keys), Vec::new())))
                .collect::<fdo::Result<_>>()?
        } else {
            Vec::new()
        };
        Ok((
            display.revision,
            (id, menu_item(id, display.spanish, &keys), children),
        ))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        keys: Vec<String>,
    ) -> fdo::Result<Vec<(i32, Properties)>> {
        let spanish = self.0.display.lock().unwrap().spanish;
        let mut seen = [false; 3];
        let selected = if ids.is_empty() { vec![0, 1, 2] } else { ids };
        Ok(selected
            .into_iter()
            .filter(|id| known(*id) && !std::mem::replace(&mut seen[*id as usize], true))
            .map(|id| (id, menu_item(id, spanish, &keys)))
            .collect())
    }

    fn get_property(&self, id: i32, key: &str) -> fdo::Result<OwnedVariant> {
        require_item(id)?;
        let spanish = self.0.display.lock().unwrap().spanish;
        menu_item(id, spanish, &[])
            .remove(key)
            .ok_or_else(|| fdo::Error::UnknownProperty("Unknown menu property".into()))
    }

    fn event(&self, id: i32, event: &str, _data: Variant<'_>, _timestamp: u32) -> fdo::Result<()> {
        require_item(id)?;
        self.0.menu_event(id, event);
        Ok(())
    }

    fn event_group(&self, events: Vec<MenuEvent>) -> fdo::Result<Vec<i32>> {
        let mut failed = Vec::new();
        let mut clicked = [false; 3];
        for (id, event, _, _) in events {
            if !known(id) {
                failed.push(id);
            } else if event == "clicked" && !std::mem::replace(&mut clicked[id as usize], true) {
                self.0.menu_event(id, &event);
            }
        }
        Ok(failed)
    }

    fn about_to_show(&self, id: i32) -> fdo::Result<bool> {
        require_item(id)?;
        Ok(false)
    }

    #[zbus(out_args("updates_needed", "id_errors"))]
    fn about_to_show_group(&self, ids: Vec<i32>) -> fdo::Result<(Vec<i32>, Vec<i32>)> {
        Ok((
            Vec::new(),
            ids.into_iter().filter(|id| !known(*id)).collect(),
        ))
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

async fn run(state: Arc<State>, mut updates: watch::Receiver<Option<Update>>) {
    let mut retry = PROBE_INTERVAL;
    loop {
        if updates.has_changed().is_err() {
            return;
        }
        // On Linux zbus uses the user runtime socket when no address is exported.
        // It does not start a bus or fall back to the system bus.
        let open = connection::Builder::session()
            .serve_at(ITEM, StatusItem(Arc::clone(&state)))
            .serve_at(MENU, bounded_menu::BoundedMenu(Menu(Arc::clone(&state))))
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
        let _ = time::timeout(CALL_TIMEOUT, badge(connection, 0)).await;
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
                    &(ITEM,),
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
            let _ = time::timeout(CALL_TIMEOUT, badge(connection, count)).await;
        }
    }
}

async fn badge(connection: &Connection, count: u16) -> zbus::Result<()> {
    let properties = HashMap::from([
        ("count", Variant::from(i64::from(count))),
        ("count-visible", Variant::from(count != 0)),
    ]);
    connection
        .emit_signal(
            None::<&str>,
            "/com/canonical/Unity/LauncherEntry",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &("application://radiance.desktop", properties),
        )
        .await
}

fn argb(icons: Icons) -> Pixmaps {
    icons
        .iter()
        .map(|&(size, rgba)| {
            let bytes = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[3], p[0], p[1], p[2]])
                .collect();
            (size, size, bytes)
        })
        .collect()
}

async fn publish(
    connection: &Connection,
    state: &State,
    (icons, tooltip, spanish, count): Update,
) -> zbus::Result<()> {
    let pixmaps = argb(icons);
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
    let emitter = zbus::object_server::SignalEmitter::new(connection, ITEM)?;
    if icon_changed || tooltip_changed {
        let mut invalidated = Vec::with_capacity(3);
        if icon_changed {
            invalidated.extend(["IconName", "IconPixmap"]);
        }
        if tooltip_changed {
            invalidated.push("ToolTip");
        }
        fdo::Properties::properties_changed(
            &emitter,
            zbus::names::InterfaceName::from_static_str(ITEM_IFACE)?,
            HashMap::new(),
            invalidated.into(),
        )
        .await?;
    }
    if icon_changed {
        StatusItem::new_icon(&emitter).await?;
    }
    if tooltip_changed {
        StatusItem::new_tooltip(&emitter).await?;
    }
    if language_changed {
        Menu::layout_updated(
            &zbus::object_server::SignalEmitter::new(connection, MENU)?,
            revision,
            0,
        )
        .await?;
    }
    if count_changed {
        badge(connection, count).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;

    const TEST_ICONS: Icons = &[(1, &[0x12, 0x34, 0x56, 0x78])];

    #[test]
    fn converts_rgba_to_status_notifier_argb() {
        assert_eq!(argb(TEST_ICONS), vec![(1, 1, vec![0x78, 0x12, 0x34, 0x56])]);
    }

    struct Watcher(tokio::sync::mpsc::UnboundedSender<String>);

    #[interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            true
        }

        fn register_status_notifier_item(
            &self,
            path: &str,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) {
            assert_eq!(path, ITEM);
            self.0.send(header.sender().unwrap().to_string()).unwrap();
        }
    }

    async fn next<T>(rx: &mut tokio::sync::mpsc::UnboundedReceiver<T>) -> T {
        time::timeout(Duration::from_secs(6), rx.recv())
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    #[ignore = "requires the dbus-run-session test fixture"]
    async fn tray_round_trips_over_dbus() {
        // Even a direct invocation with --ignored must never become the watcher on
        // a real desktop that has no watcher (as is possible on GNOME).
        const FIXTURE: &str = "RADIANCE_TEST_PRIVATE_TRAY_SESSION";
        if std::env::var_os(FIXTURE).is_none() {
            let test = std::thread::current().name().unwrap().to_owned();
            let result = std::process::Command::new("dbus-run-session")
                .arg("--")
                .arg(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--ignored", "--nocapture"])
                .env(FIXTURE, "1")
                .status()
                .unwrap();
            assert!(result.success());
            return;
        }
        let guard_conn = Connection::session().await.unwrap();
        let guard = fdo::DBusProxy::new(&guard_conn).await.unwrap();
        assert!(
            !guard
                .name_has_owner(zbus::names::BusName::try_from(WATCHER).unwrap())
                .await
                .unwrap()
        );

        let (registered_tx, mut registered_rx) = tokio::sync::mpsc::unbounded_channel();
        let connection = connection::Builder::session()
            .serve_at("/StatusNotifierWatcher", Watcher(registered_tx))
            .name(WATCHER)
            .build()
            .await
            .unwrap();
        let badge_match = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .path("/com/canonical/Unity/LauncherEntry")
            .interface("com.canonical.Unity.LauncherEntry")
            .member("Update")
            .build()
            .unwrap();
        let mut badges = zbus::MessageStream::for_match_rule(
            badge_match,
            &connection,
            std::num::NonZeroUsize::new(8),
        )
        .await
        .unwrap();

        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
        let tray = Tray::start(move |event| {
            let _ = event_tx.send(event);
        });
        assert!(!tray.is_available());
        tray.set_icon(TEST_ICONS, "En curso", true, 4);
        let peer = next(&mut registered_rx).await;
        assert_eq!(next(&mut event_rx).await, Event::Available(true));
        assert!(tray.is_available());

        // The host that draws the icon need not own the watcher name.
        let item = zbus::Proxy::new(&guard_conn, peer.as_str(), ITEM, ITEM_IFACE)
            .await
            .unwrap();
        let pixels: Pixmaps = item.get_property("IconPixmap").await.unwrap();
        assert_eq!(pixels, argb(TEST_ICONS));
        let (_, _, _, tip): (String, Pixmaps, String, String) =
            item.get_property("ToolTip").await.unwrap();
        assert_eq!(tip, "En curso");

        let menu = zbus::Proxy::new(&guard_conn, peer.as_str(), MENU, MENU_IFACE)
            .await
            .unwrap();
        let path: zbus::OwnedObjectPath = item.get_property("Menu").await.unwrap();
        assert_eq!(path.as_str(), MENU);
        let (_revision, (root, _, children)): (u32, Layout) = menu
            .call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
            .await
            .unwrap();
        assert_eq!(root, 0);
        assert_eq!(children.len(), 2);
        let open: OwnedVariant = menu.call("GetProperty", &(1i32, "label")).await.unwrap();
        assert_eq!(String::try_from(open).unwrap(), "Abrir Radiance");

        const UPDATED_ICONS: Icons = &[(1, &[0x21, 0x43, 0x65, 0x87])];
        let mut new_tip = item.receive_signal("NewToolTip").await.unwrap();
        tray.set_icon(UPDATED_ICONS, "Completed", false, 4);
        time::timeout(Duration::from_secs(6), new_tip.next())
            .await
            .unwrap()
            .unwrap();
        let (_, _, _, tip): (String, Pixmaps, String, String) =
            item.get_property("ToolTip").await.unwrap();
        assert_eq!(tip, "Completed");
        let pixels: Pixmaps = item.get_property("IconPixmap").await.unwrap();
        assert_eq!(pixels, argb(UPDATED_ICONS));
        let open: OwnedVariant = menu.call("GetProperty", &(1i32, "label")).await.unwrap();
        assert_eq!(String::try_from(open).unwrap(), "Open Radiance");

        item.call::<_, _, ()>("Activate", &(0i32, 0i32))
            .await
            .unwrap();
        assert_eq!(next(&mut event_rx).await, Event::Activate);
        item.call::<_, _, ()>("SecondaryActivate", &(0i32, 0i32))
            .await
            .unwrap();
        assert_eq!(next(&mut event_rx).await, Event::Toggle);
        menu.call::<_, _, ()>("Event", &(2i32, "clicked", Variant::from(0i32), 0u32))
            .await
            .unwrap();
        assert_eq!(next(&mut event_rx).await, Event::Quit);

        async fn assert_badge(badges: &mut zbus::MessageStream, expected: i64) {
            let signal = time::timeout(Duration::from_secs(6), badges.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let (app, properties): (String, Properties) = signal.body().deserialize().unwrap();
            assert_eq!(app, "application://radiance.desktop");
            assert_eq!(i64::try_from(&properties["count"]).unwrap(), expected);
            assert_eq!(
                bool::try_from(&properties["count-visible"]).unwrap(),
                expected != 0
            );
        }
        assert_badge(&mut badges, 4).await;

        assert!(connection.release_name(WATCHER).await.unwrap());
        assert_eq!(next(&mut event_rx).await, Event::Available(false));
        assert!(!tray.is_available());
        connection.request_name(WATCHER).await.unwrap();
        assert_eq!(next(&mut registered_rx).await, peer);
        assert_eq!(next(&mut event_rx).await, Event::Available(true));

        assert_badge(&mut badges, 4).await;

        tokio::task::spawn_blocking(move || drop(tray))
            .await
            .unwrap();
        assert_badge(&mut badges, 0).await;
    }
}
