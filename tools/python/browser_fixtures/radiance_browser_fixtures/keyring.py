#!/usr/bin/env python3
# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

"""In-memory Secret Service fixture for private synthetic browser sessions."""

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Callable, Mapping, Sequence
from typing import TypeAlias, cast

SERVICE = "org.freedesktop.Secret.Service"
COLLECTION = "org.freedesktop.Secret.Collection"
ITEM = "org.freedesktop.Secret.Item"
PROMPT = "org.freedesktop.Secret.Prompt"
PREFIX = "/org/freedesktop/secrets"
WALLET = "org.freedesktop.secrets"
MARKER = "org.radiance.TestKeyring"
SecretInput: TypeAlias = tuple[str, Sequence[int], Sequence[int], str]
USAGE = (
    "Usage: keyring.py COMMAND [ARGS...]\n"
    "Run only inside the isolated browser fixture session (test-browser-vault.sh)."
)


def item_label(properties: Mapping[str, object]) -> str:
    """Validate a fixture item's caller-provided visible label."""
    label = properties[f"{ITEM}.Label"]
    if not isinstance(label, str):
        msg = "Invalid item label"
        raise TypeError(msg)
    return label


def run(command: Sequence[str]) -> int:  # noqa: C901 - private service lifetime includes its nested D-Bus methods
    """Serve the synthetic keyring only while the supplied command is running."""
    # Check before importing optional system bindings or connecting to D-Bus;
    # never let dbus-python autolaunch a desktop session.
    if not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        sys.stderr.write("A private fixture session bus is required.\n")
        return 2

    failure = os.environ.get("RADIANCE_TEST_KEYRING_FAILURE", "")
    if failure not in {"", "locked", "no-default", "aux-locked"}:
        sys.stderr.write("Unknown synthetic keyring failure.\n")
        return 2
    locked = failure == "locked"
    prompt_mode = os.environ.get("RADIANCE_TEST_KEYRING_PROMPT", "")
    if prompt_mode not in {
        "",
        "allow",
        "deny-create",
        "deny-unlock",
        "wrong-item",
        "wrong-unlock",
        "scoped-delete",
        "scoped-delete-denied",
    }:
        sys.stderr.write("Unknown synthetic keyring prompt mode.\n")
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
    next_prompt = 0
    prompts: dict[dbus.ObjectPath, Prompt] = {}

    class Prompt(dbus.service.Object):
        """Emit a completion before returning, like an immediate provider."""

        def __init__(self, sender: str, callback: Callable[[], tuple[bool, object]]) -> None:
            nonlocal next_prompt
            next_prompt += 1
            self.sender = sender
            self.callback = callback
            self.path = dbus.ObjectPath(f"{PREFIX}/prompt/test{next_prompt}")
            super().__init__(name, self.path)
            prompts[self.path] = self

        def _complete(self, sender: str, *, dismiss: bool) -> None:
            if sender != self.sender:
                msg = "Synthetic prompt belongs to another connection"
                raise dbus.exceptions.DBusException(msg)
            try:
                dismissed, result = (True, root) if dismiss else self.callback()
                self.Completed(dismissed, result)
            finally:
                self.remove_from_connection()
                del prompts[self.path]

        @dbus.service.signal(PROMPT, signature="bv")
        def Completed(self, dismissed: bool, result: object) -> None:  # noqa: N802, FBT001
            """Publish the provider's authoritative completion."""

        @dbus.service.method(PROMPT, in_signature="s", out_signature="", sender_keyword="sender")
        def Prompt(self, _window_id: str, sender: str) -> None:  # noqa: N802
            """Complete the requested action only when invoked."""
            self._complete(sender, dismiss=False)

        @dbus.service.method(PROMPT, in_signature="", out_signature="", sender_keyword="sender")
        def Dismiss(self, sender: str) -> None:  # noqa: N802
            """Reject the outstanding action."""
            self._complete(sender, dismiss=True)

    class Item(dbus.service.Object):
        """A nonpersistent synthetic secret record owned by this fixture."""

        def __init__(
            self, attributes: dict[str, str], secret: SecretInput, sender: str, label: str
        ) -> None:
            nonlocal next_item
            next_item += 1
            self.attributes = attributes
            if prompt_mode.startswith("scoped-delete"):
                self.attributes.update(
                    {
                        "Title": label,
                        "Path": f"/{label}",
                        "Uuid": f"{next_item:032x}",
                        "UserName": "",
                        "URL": "",
                        "Notes": "",
                        "FDO_SECRETS_CONTENT_TYPE": "application/octet-stream",
                    }
                )
            self.secret = dbus.ByteArray(secret[2])
            self.authorized = {sender}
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

        @dbus.service.method(ITEM, in_signature="", out_signature="o", sender_keyword="sender")
        def Delete(self, sender: str) -> dbus.ObjectPath:  # noqa: N802
            """Retire only this synthetic record, optionally after authorization."""

            def remove() -> tuple[bool, object]:
                if prompt_mode == "scoped-delete-denied":
                    return True, dbus.String("")
                items.remove(self)
                self.remove_from_connection()
                return False, dbus.String("")

            if prompt_mode.startswith("scoped-delete"):
                return Prompt(sender, remove).path
            remove()
            return root

        @dbus.service.method(
            ITEM, in_signature="o", out_signature="(oayays)", sender_keyword="sender"
        )
        def GetSecret(  # noqa: N802 - exact Secret Service method name
            self,
            session: dbus.ObjectPath,
            sender: str,
        ) -> tuple[dbus.ObjectPath, dbus.ByteArray, dbus.ByteArray, str]:
            """Return the synthetic record in the requested plain session."""
            if prompt_mode and sender not in self.authorized:
                msg = "Synthetic item authorization required"
                raise dbus.exceptions.DBusException(msg)
            return session, dbus.ByteArray(b""), self.secret, "application/octet-stream"

    class Collection(dbus.service.Object):
        """An in-memory collection with a controlled lock state."""

        def __init__(self, path: str, *, is_locked: bool) -> None:
            self.is_locked = is_locked
            super().__init__(name, path)

        @dbus.service.method(
            "org.freedesktop.DBus.Properties",
            in_signature="ss",
            out_signature="v",
        )
        def Get(self, interface: str, prop: str) -> dbus.Boolean:  # noqa: N802
            """Expose only the synthetic collection's lock state."""
            if interface == COLLECTION and prop == "Locked":
                return dbus.Boolean(self.is_locked)
            msg = "Unknown property"
            raise dbus.exceptions.DBusException(msg)

        @dbus.service.method(
            "org.freedesktop.DBus.Properties",
            in_signature="s",
            out_signature="a{sv}",
        )
        def GetAll(self, interface: str) -> dict[str, dbus.Boolean]:  # noqa: N802
            """Expose the same property in the bulk property query."""
            return {"Locked": dbus.Boolean(self.is_locked)} if interface == COLLECTION else {}

        @dbus.service.method(
            COLLECTION, in_signature="a{sv}(oayays)b", out_signature="oo", sender_keyword="sender"
        )
        def CreateItem(  # noqa: N802
            self,
            properties: Mapping[str, object],
            secret: SecretInput,
            replace: bool,  # noqa: FBT001 - D-Bus protocol
            sender: str,
        ) -> tuple[dbus.ObjectPath, dbus.ObjectPath]:
            """Create a new synthetic item without replacing an existing item."""
            if self.is_locked:
                msg = "Synthetic collection is locked"
                raise dbus.exceptions.DBusException(msg)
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

            label = item_label(properties)

            def create() -> tuple[bool, object]:
                if prompt_mode == "deny-create":
                    return True, root
                obj = Item(attributes, secret, sender, label)
                items.append(obj)
                if prompt_mode == "wrong-item":
                    return False, dbus.ObjectPath(f"{PREFIX}/collection/test/unrelated")
                return False, obj.path

            if prompt_mode:
                return root, Prompt(sender, create).path
            obj = Item(attributes, secret, sender, label)
            items.append(obj)
            return obj.path, root

    class Service(dbus.service.Object):
        """The minimal plain-session API exercised by browser fixtures."""

        @dbus.service.method(
            "org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v"
        )
        def Get(self, interface: str, prop: str) -> object:  # noqa: N802
            """Expose the visible collection list."""
            if interface == SERVICE and prop == "Collections":
                collections = [dbus.ObjectPath(f"{PREFIX}/collection/test")]
                if failure == "aux-locked":
                    collections.append(dbus.ObjectPath(f"{PREFIX}/collection/auxiliary"))
                return dbus.Array(collections, signature="o")
            msg = "Unknown property"
            raise dbus.exceptions.DBusException(msg)

        @dbus.service.method(
            "org.freedesktop.DBus.Properties", in_signature="s", out_signature="a{sv}"
        )
        def GetAll(self, interface: str) -> dict[str, object]:  # noqa: N802
            """Expose only the collection list for property-caching clients."""
            return {"Collections": self.Get(SERVICE, "Collections")} if interface == SERVICE else {}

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

        @dbus.service.method(
            SERVICE, in_signature="a{ss}", out_signature="aoao", sender_keyword="sender"
        )
        def SearchItems(  # noqa: N802
            self,
            attributes: Mapping[str, str],
            sender: str,
        ) -> tuple[list[dbus.ObjectPath], list[dbus.ObjectPath]]:
            """Find synthetic items by exact attributes and collection state."""
            unlocked_items: list[dbus.ObjectPath] = []
            locked_items: list[dbus.ObjectPath] = []
            for item in items:
                if not all(item.attributes.get(key) == value for key, value in attributes.items()):
                    continue
                if locked or (prompt_mode and sender not in item.authorized):
                    locked_items.append(item.path)
                else:
                    unlocked_items.append(item.path)
            return unlocked_items, locked_items

        @dbus.service.method(
            SERVICE, in_signature="ao", out_signature="aoo", sender_keyword="sender"
        )
        def Unlock(  # noqa: N802
            self, paths: Sequence[dbus.ObjectPath], sender: str
        ) -> tuple[list[dbus.ObjectPath], dbus.ObjectPath]:
            """Grant only the exact requested item to the requesting connection."""
            selected = [item for item in items if item.path in paths]
            if len(selected) != 1:
                msg = "Unexpected synthetic unlock target"
                raise dbus.exceptions.DBusException(msg)

            def unlock() -> tuple[bool, object]:
                if prompt_mode == "deny-unlock":
                    return True, dbus.Array([], signature="o")
                if prompt_mode == "wrong-unlock":
                    return False, dbus.Array(
                        [dbus.ObjectPath(f"{PREFIX}/collection/test/unrelated")], signature="o"
                    )
                obj = selected[0]
                obj.authorized.add(sender)
                return False, dbus.Array([obj.path], signature="o")

            return [], Prompt(sender, unlock).path

        @dbus.service.method(SERVICE, in_signature="s", out_signature="o")
        def ReadAlias(self, alias: str) -> dbus.ObjectPath:  # noqa: N802
            """Resolve only the default synthetic collection."""
            return (
                dbus.ObjectPath(f"{PREFIX}/collection/test")
                if alias == "default" and failure != "no-default"
                else root
            )

    service = Service(name, PREFIX)
    collection = Collection(f"{PREFIX}/collection/test", is_locked=locked)
    auxiliary = (
        Collection(f"{PREFIX}/collection/auxiliary", is_locked=True)
        if failure == "aux-locked"
        else None
    )
    # Hold all exported objects and both names until after the child exits.
    _keep_alive = (name, marker, service, collection, auxiliary)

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
