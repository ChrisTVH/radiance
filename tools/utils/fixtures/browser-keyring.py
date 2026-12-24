#!/usr/bin/env python3
"""In-memory Secret Service test fixture. Run only inside dbus-run-session."""
import subprocess
import sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

SERVICE = 'org.freedesktop.Secret.Service'
COLLECTION = 'org.freedesktop.Secret.Collection'
ITEM = 'org.freedesktop.Secret.Item'
PREFIX = '/org/freedesktop/secrets'
ROOT = dbus.ObjectPath('/')
DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName('org.freedesktop.secrets', bus=bus, do_not_queue=True)
marker = dbus.service.BusName('org.radiance.TestKeyring', bus=bus, do_not_queue=True)
items = []

class Item(dbus.service.Object):
    def __init__(self, attributes, secret):
        self.attributes = attributes
        self.secret = dbus.ByteArray(secret[2])
        self.path = dbus.ObjectPath(f'{PREFIX}/collection/test/item{i()}')
        super().__init__(name, self.path)

    @dbus.service.method(ITEM, in_signature='o', out_signature='(oayays)')
    def GetSecret(self, session):
        return session, dbus.ByteArray(b''), self.secret, 'application/octet-stream'


def i():
    return len(items) + 1


class Collection(dbus.service.Object):
    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='ss', out_signature='v')
    def Get(self, interface, prop):
        if interface == COLLECTION and prop == 'Locked':
            return dbus.Boolean(False)
        raise dbus.exceptions.DBusException('Unknown property')

    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='s', out_signature='a{sv}')
    def GetAll(self, interface):
        return {'Locked': dbus.Boolean(False)} if interface == COLLECTION else {}

    @dbus.service.method(COLLECTION, in_signature='a{sv}(oayays)b', out_signature='oo')
    def CreateItem(self, properties, secret, replace):
        attributes = properties[f'{ITEM}.Attributes']
        if replace:
            raise dbus.exceptions.DBusException('Unexpected replacement')
        obj = Item(attributes, secret)
        items.append(obj)
        return obj.path, ROOT


class Service(dbus.service.Object):
    @dbus.service.method(SERVICE, in_signature='sv', out_signature='vo')
    def OpenSession(self, algorithm, value):
        if algorithm != 'plain':
            raise dbus.exceptions.DBusException('Unsupported algorithm')
        return dbus.String(''), dbus.ObjectPath(f'{PREFIX}/session/test')

    @dbus.service.method(SERVICE, in_signature='a{ss}', out_signature='aoao')
    def SearchItems(self, attributes):
        return [item.path for item in items if all(item.attributes.get(k) == v for k, v in attributes.items())], []

    @dbus.service.method(SERVICE, in_signature='s', out_signature='o')
    def ReadAlias(self, alias):
        return dbus.ObjectPath(f'{PREFIX}/collection/test') if alias == 'default' else ROOT


service = Service(name, PREFIX)
collection = Collection(name, f'{PREFIX}/collection/test')
child = subprocess.Popen(sys.argv[1:])
loop = GLib.MainLoop()

def check():
    if child.poll() is not None:
        loop.quit()
        return False
    return True

GLib.timeout_add(25, check)
try:
    loop.run()
finally:
    if child.poll() is None:
        child.terminate()
    sys.exit(child.wait())
