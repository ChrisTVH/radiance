# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

# Narrow declarations for exporting typed Secret Service methods.

from collections.abc import Callable
from typing import ParamSpec, TypeVar

from .bus import BusConnection

_P = ParamSpec("_P")
_R = TypeVar("_R")

class BusName:
    def __init__(self, name: str, *, bus: BusConnection, do_not_queue: bool) -> None: ...

class Object:
    def __init__(self, bus_name: BusName, object_path: str) -> None: ...
    def remove_from_connection(self) -> None: ...

def method(
    dbus_interface: str,
    *,
    in_signature: str,
    out_signature: str,
    sender_keyword: str | None = None,
) -> Callable[[Callable[_P, _R]], Callable[_P, _R]]: ...
def signal(
    dbus_interface: str, *, signature: str
) -> Callable[[Callable[_P, _R]], Callable[_P, _R]]: ...
