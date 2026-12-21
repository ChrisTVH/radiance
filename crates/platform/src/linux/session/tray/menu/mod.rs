//! DBusMenu and its bounded dispatch adapter.
mod bounded_menu;

use super::State;
use std::{collections::HashMap, sync::Arc};
use zbus::{OwnedVariant, Str, Structure, Variant, fdo, interface, object_server::Interface};

pub(super) const PATH: &str = "/MenuBar";
#[cfg(test)]
pub(super) const INTERFACE: &str = "com.canonical.dbusmenu";
pub(super) type Properties = HashMap<String, OwnedVariant>;
pub(super) type Layout = (i32, Properties, Vec<OwnedVariant>);
type MenuEvent = (i32, String, OwnedVariant, u32);

pub(super) fn bounded(state: Arc<State>) -> impl Interface {
    bounded_menu::BoundedMenu(Menu(state))
}

pub(super) async fn emit_layout_update(
    connection: &zbus::Connection,
    revision: u32,
) -> zbus::Result<()> {
    Menu::layout_updated(
        &zbus::object_server::SignalEmitter::new(connection, PATH)?,
        revision,
        0,
    )
    .await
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
    pub(super) async fn layout_updated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}
