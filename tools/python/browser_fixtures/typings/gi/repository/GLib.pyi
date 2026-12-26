# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

# GLib loop and periodic callbacks used by the fixture.

from collections.abc import Callable

class MainLoop:
    def run(self) -> None: ...
    def quit(self) -> None: ...

def timeout_add(interval: int, callback: Callable[[], bool]) -> int: ...
