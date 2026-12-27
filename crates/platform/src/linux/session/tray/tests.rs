use super::{
    Event, Icons, MenuLabels, Tray,
    connection::WATCHER,
    item::{INTERFACE as ITEM_IFACE, PATH as ITEM, Pixmaps, argb},
    menu::{INTERFACE as MENU_IFACE, Layout, PATH as MENU, Properties},
};
use std::time::Duration;
use std::{future::poll_fn, pin::Pin};
use tokio::time;
use zbus::export::futures_core::Stream;
use zbus::{Connection, OwnedVariant, Variant, connection, fdo, interface};

async fn next_signal<S: Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
    poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}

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
    tray.set_icon(
        TEST_ICONS,
        "En curso".to_owned(),
        MenuLabels {
            open: "Abrir Radiance".to_owned(),
            quit: "Salir de Radiance".to_owned(),
        },
        4,
    );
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
    let (initial_revision, (root, _, children)): (u32, Layout) = menu
        .call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
        .await
        .unwrap();
    assert_eq!(root, 0);
    assert_eq!(children.len(), 2);
    let open: OwnedVariant = menu.call("GetProperty", &(1i32, "label")).await.unwrap();
    assert_eq!(String::try_from(open).unwrap(), "Abrir Radiance");
    let quit: OwnedVariant = menu.call("GetProperty", &(2i32, "label")).await.unwrap();
    assert_eq!(String::try_from(quit).unwrap(), "Salir de Radiance");

    const UPDATED_ICONS: Icons = &[(1, &[0x21, 0x43, 0x65, 0x87])];
    let mut new_tip = item.receive_signal("NewToolTip").await.unwrap();
    let mut layout_updated = menu.receive_signal("LayoutUpdated").await.unwrap();
    let extended = format!("Terminé <&>\n{}", "é".repeat(150));
    tray.set_icon(
        UPDATED_ICONS,
        extended.clone(),
        MenuLabels {
            open: "Ouvrir_Radiance".to_owned(),
            quit: "Quitter Radiance".to_owned(),
        },
        4,
    );
    time::timeout(Duration::from_secs(6), next_signal(&mut new_tip))
        .await
        .unwrap()
        .unwrap();
    let (_, _, _, tip): (String, Pixmaps, String, String) =
        item.get_property("ToolTip").await.unwrap();
    assert_eq!(
        tip,
        format!("Terminé &lt;&amp;&gt;<br/>{}", "é".repeat(150))
    );
    let pixels: Pixmaps = item.get_property("IconPixmap").await.unwrap();
    assert_eq!(pixels, argb(UPDATED_ICONS));
    let open: OwnedVariant = menu.call("GetProperty", &(1i32, "label")).await.unwrap();
    assert_eq!(String::try_from(open).unwrap(), "Ouvrir__Radiance");
    let quit: OwnedVariant = menu.call("GetProperty", &(2i32, "label")).await.unwrap();
    assert_eq!(String::try_from(quit).unwrap(), "Quitter Radiance");
    let layout_signal = time::timeout(Duration::from_secs(6), next_signal(&mut layout_updated))
        .await
        .unwrap()
        .unwrap();
    let (revision, parent): (u32, i32) = layout_signal.body().deserialize().unwrap();
    assert_eq!(revision, initial_revision.wrapping_add(1));
    assert_eq!(parent, 0);

    item.call::<_, _, ()>("Activate", &(0i32, 0i32))
        .await
        .unwrap();
    assert_eq!(next(&mut event_rx).await, Event::Toggle);
    item.call::<_, _, ()>("SecondaryActivate", &(0i32, 0i32))
        .await
        .unwrap();
    assert_eq!(next(&mut event_rx).await, Event::Toggle);
    menu.call::<_, _, ()>("Event", &(1i32, "clicked", Variant::from(0i32), 0u32))
        .await
        .unwrap();
    assert_eq!(next(&mut event_rx).await, Event::Activate);
    menu.call::<_, _, ()>("Event", &(2i32, "clicked", Variant::from(0i32), 0u32))
        .await
        .unwrap();
    assert_eq!(next(&mut event_rx).await, Event::Quit);

    async fn assert_badge(badges: &mut zbus::MessageStream, expected: i64) {
        let signal = time::timeout(Duration::from_secs(6), next_signal(badges))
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
