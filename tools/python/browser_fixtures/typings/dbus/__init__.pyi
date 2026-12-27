# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

# Narrow declarations for the system dbus-python API used by the fixture.

from collections.abc import Iterable, Mapping
from typing import Self

from . import exceptions as exceptions
from . import service as service
from .bus import BusConnection

class ObjectPath(str): ...
class String(str): ...
class Boolean(int): ...

class ByteArray(bytes):
    def __new__(cls, value: Iterable[int]) -> Self: ...

class Array(list[ObjectPath]):
    def __init__(self, value: Iterable[ObjectPath], *, signature: str) -> None: ...

class Dictionary(dict[str, str]):
    def __init__(self, value: Mapping[str, str], *, signature: str) -> None: ...

class SessionBus(BusConnection):
    def __init__(self) -> None: ...
