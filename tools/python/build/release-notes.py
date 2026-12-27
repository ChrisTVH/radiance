#!/usr/bin/env python3
# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0
"""Render the Linux release notes for an exact Git revision."""

import sys

sys.dont_write_bytecode = True

from radiance_build.release_notes import main  # noqa: E402

if __name__ == "__main__":
    main()
