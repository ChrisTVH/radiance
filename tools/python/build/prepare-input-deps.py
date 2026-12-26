#!/usr/bin/env python3
# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0
"""Prepare pinned input crates and the configured native release helper."""

import sys

# Running repository tooling must not create bytecode in the checkout.
sys.dont_write_bytecode = True

from radiance_build.input_deps import main  # noqa: E402

if __name__ == "__main__":
    main()
