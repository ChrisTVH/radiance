# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

# Narrow declarations for the system dbus-python API used by the fixture.

from collections.abc import Iterable
from typing import Self

from . import exceptions as exceptions
from . import service as service
from .bus import BusConnection

class ObjectPath(str): ...
class String(str): ...
class Boolean(int): ...

class ByteArray(bytes):
    def __new__(cls, value: Iterable[int]) -> Self: ...

class SessionBus(BusConnection):
    def __init__(self) -> None: ...
