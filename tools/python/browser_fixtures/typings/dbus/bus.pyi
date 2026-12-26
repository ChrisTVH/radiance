# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

# Session bus queries used to reject ambient service activation.

class BusConnection:
    def list_activatable_names(self) -> list[str]: ...
    def name_has_owner(self, name: str) -> bool: ...
