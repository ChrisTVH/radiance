//! StatusNotifierItem properties, icon signal delivery and image encoding.
use super::{Event, Icons, State, menu};
use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering},
};
use zbus::{Connection, ObjectPath, fdo, interface};

pub(super) const PATH: &str = "/StatusNotifierItem";
pub(super) const INTERFACE: &str = "org.kde.StatusNotifierItem";
pub(super) type Pixmaps = Vec<(i32, i32, Vec<u8>)>;

pub(super) struct StatusItem(pub(super) Arc<State>);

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
        ObjectPath::from_static_str(menu::PATH).unwrap()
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

pub(super) fn argb(icons: Icons) -> Pixmaps {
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

pub(super) async fn emit_changes(
    connection: &Connection,
    icon_changed: bool,
    tooltip_changed: bool,
) -> zbus::Result<()> {
    let emitter = zbus::object_server::SignalEmitter::new(connection, PATH)?;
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
            zbus::names::InterfaceName::from_static_str(INTERFACE)?,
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
    Ok(())
}
