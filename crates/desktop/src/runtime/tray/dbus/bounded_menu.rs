//! Reject oversized menu requests before generated zbus handlers decode arrays and variants.
//! Standard properties and introspection still belong to the generated, typed menu interface.
use super::Menu;
use std::{collections::HashMap, fmt};
use zbus::{
    BoxDBusError, Connection, ObjectServer, OwnedVariant, Variant, fdo,
    message::{Header, Message},
    names::{InterfaceName, MemberName},
    object_server::{DispatchResult, Interface, SignalEmitter},
};

pub(super) struct BoundedMenu(pub(super) Menu);

#[zbus::export::async_trait::async_trait]
impl Interface for BoundedMenu {
    fn name() -> InterfaceName<'static> {
        Menu::name()
    }

    fn call<'a>(
        &'a self,
        server: &'a ObjectServer,
        connection: &'a Connection,
        message: &'a Message,
        name: MemberName<'a>,
    ) -> DispatchResult<'a> {
        if message.body().len() > 8192 {
            return DispatchResult::new_async(connection, message, async {
                Err::<(), _>(fdo::Error::InvalidArgs("Menu request too large".into()))
            });
        }
        self.0.call(server, connection, message, name)
    }

    fn call_mut<'a>(
        &'a mut self,
        _: &'a ObjectServer,
        _: &'a Connection,
        _: &'a Message,
        _: MemberName<'a>,
    ) -> DispatchResult<'a> {
        // The menu only exports shared, read-only handlers.
        DispatchResult::NotFound
    }

    async fn get(
        &self,
        name: &str,
        server: &ObjectServer,
        connection: &Connection,
        header: Option<&Header<'_>>,
        emitter: &SignalEmitter<'_>,
    ) -> Option<Result<OwnedVariant, BoxDBusError>> {
        self.0.get(name, server, connection, header, emitter).await
    }

    async fn get_all(
        &self,
        server: &ObjectServer,
        connection: &Connection,
        header: Option<&Header<'_>>,
        emitter: &SignalEmitter<'_>,
    ) -> fdo::Result<HashMap<String, OwnedVariant>> {
        self.0.get_all(server, connection, header, emitter).await
    }

    async fn set_mut(
        &mut self,
        _: &str,
        _: &Variant<'_>,
        _: &ObjectServer,
        _: &Connection,
        _: Option<&Header<'_>>,
        _: &SignalEmitter<'_>,
    ) -> Option<Result<(), BoxDBusError>> {
        None
    }

    fn introspect_to_writer(&self, writer: &mut dyn fmt::Write, level: usize) {
        self.0.introspect_to_writer(writer, level);
    }
}
