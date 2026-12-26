# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

"""Typed, dependency-lazy Pillow resize boundary shared by atlas renderers."""

from __future__ import annotations

from typing import TYPE_CHECKING, Protocol, cast

if TYPE_CHECKING:
    from PIL.Image import Image


class _ResizableImage(Protocol):
    def resize(self, size: tuple[int, int], resample: int) -> Image: ...


def resize(image: Image, size: tuple[int, int], resample: int) -> Image:
    """Resize using only Pillow's supported two-dimensional integer sizes."""
    # Pillow's optional array-like size branch is untyped on some releases.
    # Narrow this boundary to the documented size tuple used by these atlases.
    return cast("_ResizableImage", image).resize(size, resample)
