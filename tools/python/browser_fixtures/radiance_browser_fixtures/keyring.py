#!/usr/bin/env python3
# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

"""In-memory Secret Service fixture for private synthetic browser sessions."""

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Mapping, Sequence
from typing import TypeAlias, cast

SERVICE = "org.freedesktop.Secret.Service"
COLLECTION = "org.freedesktop.Secret.Collection"
ITEM = "org.freedesktop.Secret.Item"
PREFIX = "/org/freedesktop/secrets"
WALLET = "org.freedesktop.secrets"
MARKER = "org.radiance.TestKeyring"
SecretInput: TypeAlias = tuple[str, Sequence[int], Sequence[int], str]
USAGE = (
    "Usage: keyring.py COMMAND [ARGS...]\n"
    "Run only inside the isolated browser fixture session (test-browser-vault.sh)."
)


def run(command: Sequence[str]) -> int:  # noqa: C901 - private service lifetime includes its nested D-Bus methods
    """Serve the synthetic keyring only while the supplied command is running."""
    # Check before importing optional system bindings or connecting to D-Bus;
    # never let dbus-python autolaunch a desktop session.
    if not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        sys.stderr.write("A private fixture session bus is required.\n")
        return 2

    import dbus  # noqa: PLC0415 - system dependency required only by the live fixture
    import dbus.service  # noqa: PLC0415
    from dbus.mainloop.glib import DBusGMainLoop  # noqa: PLC0415
    from gi.repository import GLib  # pyright: ignore[reportMissingModuleSource] # noqa: PLC0415

    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    if (
        set(bus.list_activatable_names()) - {"org.freedesktop.DBus"}
        or bus.name_has_owner(WALLET)
        or bus.name_has_owner(MARKER)
    ):
        sys.stderr.write("Refusing a session with activatable services or an existing keyring.\n")
        return 2

    name = dbus.service.BusName(WALLET, bus=bus, do_not_queue=True)
    marker = dbus.service.BusName(MARKER, bus=bus, do_not_queue=True)
    root = dbus.ObjectPath("/")
    items: list[Item] = []
    next_item = 0

    class Item(dbus.service.Object):
        """A nonpersistent synthetic secret record owned by this fixture."""

        def __init__(self, attributes: dict[str, str], secret: SecretInput) -> None:
            nonlocal next_item
            next_item += 1
            self.attributes = attributes
            self.secret = dbus.ByteArray(secret[2])
            self.path = dbus.ObjectPath(f"{PREFIX}/collection/test/item{next_item}")
            super().__init__(name, self.path)

        @dbus.service.method(
            "org.freedesktop.DBus.Properties",
            in_signature="ss",
            out_signature="v",
        )
        def Get(self, interface: str, prop: str) -> object:  # noqa: N802
            """Expose the synthetic item's exact nonsecret attributes."""
            if interface == ITEM and prop == "Attributes":
                return dbus.Dictionary(self.attributes, signature="ss")
            msg = "Unknown property"
            raise dbus.exceptions.DBusException(msg)

        @dbus.service.method(
            "org.freedesktop.DBus.Properties",
            in_signature="s",
            out_signature="a{sv}",
        )
        def GetAll(self, interface: str) -> dict[str, object]:  # noqa: N802
            """Expose the same exact attributes to property-caching clients."""
            return (
                {"Attributes": dbus.Dictionary(self.attributes, signature="ss")}
                if interface == ITEM
                else {}
            )

        @dbus.service.method(ITEM, in_signature="", out_signature="o")
        def Delete(self) -> dbus.ObjectPath:  # noqa: N802
            """Retire only this synthetic record, without a prompt."""
            items.remove(self)
            self.remove_from_connection()
            return root

        @dbus.service.method(ITEM, in_signature="o", out_signature="(oayays)")
        def GetSecret(  # noqa: N802 - exact Secret Service method name
            self,
            session: dbus.ObjectPath,
        ) -> tuple[dbus.ObjectPath, dbus.ByteArray, dbus.ByteArray, str]:
            """Return the synthetic record in the requested plain session."""
            return session, dbus.ByteArray(b""), self.secret, "application/octet-stream"

    class Collection(dbus.service.Object):
        """An unlocked, in-memory collection."""

        @dbus.service.method(
            "org.freedesktop.DBus.Properties",
            in_signature="ss",
            out_signature="v",
        )
        def Get(self, interface: str, prop: str) -> dbus.Boolean:  # noqa: N802
            """Expose only the synthetic collection's unlocked state."""
            if interface == COLLECTION and prop == "Locked":
                return dbus.Boolean(False)  # noqa: FBT003 - D-Bus wire boolean constructor
            msg = "Unknown property"
            raise dbus.exceptions.DBusException(msg)

        @dbus.service.method(
            "org.freedesktop.DBus.Properties",
            in_signature="s",
            out_signature="a{sv}",
        )
        def GetAll(self, interface: str) -> dict[str, dbus.Boolean]:  # noqa: N802
            """Expose the same property in the bulk property query."""
            return {"Locked": dbus.Boolean(False)} if interface == COLLECTION else {}  # noqa: FBT003

        @dbus.service.method(COLLECTION, in_signature="a{sv}(oayays)b", out_signature="oo")
        def CreateItem(  # noqa: N802
            self,
            properties: Mapping[str, object],
            secret: SecretInput,
            replace: bool,  # noqa: FBT001 - D-Bus protocol
        ) -> tuple[dbus.ObjectPath, dbus.ObjectPath]:
            """Create a new synthetic item without replacing an existing item."""
            if replace:
                msg = "Unexpected replacement"
                raise dbus.exceptions.DBusException(msg)
            raw_attributes = properties[f"{ITEM}.Attributes"]
            if not isinstance(raw_attributes, Mapping):
                msg = "Invalid item attributes"
                raise dbus.exceptions.DBusException(msg)
            attributes: dict[str, str] = {}
            for key, value in cast("Mapping[object, object]", raw_attributes).items():
                if not isinstance(key, str) or not isinstance(value, str):
                    msg = "Invalid item attributes"
                    raise dbus.exceptions.DBusException(msg)
                attributes[key] = value
            obj = Item(attributes, secret)
            items.append(obj)
            return obj.path, root

    class Service(dbus.service.Object):
        """The minimal plain-session API exercised by browser fixtures."""

        @dbus.service.method(SERVICE, in_signature="sv", out_signature="vo")
        def OpenSession(  # noqa: N802
            self,
            algorithm: str,
            _value: object,
        ) -> tuple[dbus.String, dbus.ObjectPath]:
            """Accept only the plain session algorithm used by the fixture."""
            if algorithm != "plain":
                msg = "Unsupported algorithm"
                raise dbus.exceptions.DBusException(msg)
            return dbus.String(""), dbus.ObjectPath(f"{PREFIX}/session/test")

        @dbus.service.method(SERVICE, in_signature="a{ss}", out_signature="aoao")
        def SearchItems(  # noqa: N802
            self,
            attributes: Mapping[str, str],
        ) -> tuple[list[dbus.ObjectPath], list[dbus.ObjectPath]]:
            """Find synthetic unlocked items by exact attributes."""
            return [
                item.path
                for item in items
                if all(item.attributes.get(key) == value for key, value in attributes.items())
            ], []

        @dbus.service.method(SERVICE, in_signature="s", out_signature="o")
        def ReadAlias(self, alias: str) -> dbus.ObjectPath:  # noqa: N802
            """Resolve only the default synthetic collection."""
            return dbus.ObjectPath(f"{PREFIX}/collection/test") if alias == "default" else root

    service = Service(name, PREFIX)
    collection = Collection(name, f"{PREFIX}/collection/test")
    # Hold all exported objects and both names until after the child exits.
    _keep_alive = (name, marker, service, collection)

    # Explicit caller-supplied argv; never construct a shell command.
    with subprocess.Popen(command) as child:  # noqa: S603 - wrapper forwards the command
        loop = GLib.MainLoop()

        def check() -> bool:
            if child.poll() is not None:
                loop.quit()
                return False
            return True

        GLib.timeout_add(25, check)
        try:
            loop.run()
        except KeyboardInterrupt:
            pass
        finally:
            if child.poll() is None:
                child.terminate()
        return child.wait()


def main(argv: Sequence[str] | None = None) -> int:
    """Print dependency-free usage or run the isolated fixture command."""
    command = list(sys.argv[1:] if argv is None else argv)
    if not command or command == ["--help"]:
        sys.stdout.write(f"{USAGE}\n")
        return 0
    return run(command)


if __name__ == "__main__":
    sys.exit(main())
