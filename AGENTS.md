# AGENTS.md · Radiance

These rules apply throughout the repository.

## Separation of responsibilities

- Organize directories and files by responsibility. Give each module a clear purpose and a small interface. Separate domain logic, persistence, system integration, and presentation. Avoid catch-all utility modules, circular dependencies, and abstractions for use cases that do not exist yet.
- `crates/core`: download states, rules, and contracts. Keep the domain independent of the operating system, network, filesystem, and UI.
- `crates/http`: HTTP transport and semantics. Keep protocol handling separate from storage, the desktop, and system services.
- `crates/storage`: persistent formats, partial files, publication, and recovery. Keep policy and operation ordering here; delegate native primitives to `radiance-platform::fs`.
- `crates/browser`: browser sessions, filter subscriptions, and content-blocking policy. Delegate native WebView operations to `radiance-platform`; keep the desktop host and download engine independent.
- `crates/presentation`: translations, localized formatting, semantic themes, and source templates. Keep Iced, GTK, browser filter policy, and preferences in their consumers.
- `crates/desktop`: the Iced UI, preferences, scheduling, and application coordination. Own Iced presentation primitives, including browser frame presentation, keyboard focus, and public widget semantics. Access native integrations through the platform API.
- `crates/platform`: native implementations and their dependencies, including the private browser compositor, native buffer validation, backend selection, and native accessibility publication. It must not depend on its consumers or on Iced. `storage` uses the filesystem primitives without enabling the `desktop` feature.
- `crates/gpu-context`: the narrow native boundary for GPU context initialization and hardware capability checks. Keep driver-specific unsafe operations isolated here, document their safety invariants, and expose only checked interfaces. Do not add application policy, Iced rendering, WebKit session handling, or compositor lifecycle logic.

## Platform: operating system → responsibility

- Put OS-dependent logic in `crates/platform/src/<os>/<responsibility>`. On Linux, for example, filesystem primitives live in `src/linux/fs.rs`; the tray, notifications, and keyring live under `src/linux/session/`.
- Re-export capabilities from `crates/platform/src/lib.rs` so consumers do not import internal paths such as `linux::…`. Gate native dependencies by operating system and by the features that need them. Keep Iced-specific configuration with the UI.
- Distinguish Linux, the Unix family, and CPU architectures. Do not use `cfg(unix)` for Linux-only code or create CPU-specific folders to handle OS differences. Do not add empty directories or stub implementations for unsupported systems.
- Share code across systems only when their contracts match and have been verified. An unavailable capability must not report success.
- Gate optional GPU paths on the actual devices, drivers, formats, and capabilities in use, not hardware names or requested settings alone. Preserve the supported software compositor and frame transport as fallbacks. Use the matching Iced device for GPU presentation, and verify external-resource ownership, layout, and synchronization before introducing shared GPU buffers.

## Developer tools

- Start with the [tools catalog](tools/README.md). Reuse the existing entry point. Tools are organized by language and then family: Bash orchestration under `tools/bash/`, independent Python packages under `tools/python/`, native fixture source under `tools/rust/`, and pinned or synthetic data under `tools/data/`. Keep one executable entry point per utility. A standalone `--help` must print usage without building, generating files, or requiring optional runtime dependencies.
- Validate uncommitted code in the working tree with Cargo. For [Linux ARM64 verification](tools/docs/arm64-testing.md), use `tools/bash/verification/test-linux-arm64.sh`; on a foreign host, supply `--runner` to run tests. Report `--build-only` as a build check, not a test run.
- Use `tools/bash/build/build-release.sh` for a clean, committed snapshot, not to validate pending edits. When choosing a target explicitly, use a supported `--system` and `--arch` pair or a documented `--target`. Use `tools/bash/build/release-version.sh --commit <ref>` for the version of a specific commit.
- Each Python family uses strict Pyright and Ruff configurations. Keep reusable logic importable, CLI entry points thin, and normal execution dependency-free where possible. Do not add Python test suites; verify tools through their actual entry points. Preserve system-library requirements for native fixtures.
- When adding or moving a tool, update the catalog and its callers. Document required host tools and supported targets; do not install missing dependencies automatically. Verify the entry point and check that the repository's directory-level Git allowlists include new scripts, documentation, and intended assets, but not generated scratch files.
- Keep tracked icons reproducible: change the generator or its inputs, regenerate the corresponding assets, then run that generator with `--check`. Verification must not rewrite assets.

## Desktop control geometry

- Use the shared geometry in `crates/desktop/src/ui/style.rs` for square corners on Radiance controls. Use the shared border or adapt a stock widget style instead of setting the radius locally. Use snapped frames where a thin outline needs to remain sharp in the software renderer. Native window decorations belong to the system.
- Give actionable controls stable semantic identities, localized names, accurate availability, and the same authority for pointer, keyboard, and assistive actions. Obtain geometry from the live layout and revoke covered or replaced scopes before publishing another tree. Keep private input values out of accessibility metadata.
- Keep the Iced semantic tree and the browser document's native accessibility source separate. The desktop controller owns the active document and painted geometry; the platform owns authenticated AT-SPI publication and source isolation. Do not copy a private source object reference into the public tree, invent unsupported native semantics, or initiate browser work merely because assistive technology connects.
- Keep keyboard traversal grants tied to the current focused page and actual physical input. Native traversal exits must consume a single current grant, without synthesizing or replaying a key. Assistive focus, caret, selection, and scroll actions require current authority, bounded native coordinates or ranges, and verified native postconditions; revoke publication when its measured geometry is no longer trustworthy.

## Changes, data, and validation

- Keep changes within scope. A reorganization must not change behavior, public imports, formats, or compatibility with existing data unless the task requires it. Do not add or change external dependencies without authorization.
- Preserve persistence guarantees: private permissions, file identity checks, publication without overwriting where required, and recovery after interruption. Do not store passwords in profiles or include them in logs. Use temporary profiles and isolated services when testing the keyring, D-Bus, or the tray.
- Run checks that match the change. For code changes, start with `cargo fmt --all -- --check`, Clippy, and the relevant tests with `--locked`. For changes to system integration, also verify the real entry point in an isolated session. Do not claim support for an OS or architecture based on a partial build.
- For interactive UI changes, exercise the control in its real dialog with synthetic data and an isolated profile or clipboard. Check the resulting action as well as its appearance; include a compact window or enlarged text when layout changes.
- For commits and versions, follow `.agents/skills/commit-standard` and `.agents/skills/version-standard`. Derive the version from Git rather than editing it by hand. Do not publish or push without authorization.
- Write all project documentation in English. Document current behavior and what is needed to maintain it. Report incident diagnoses, review findings, and debugging notes separately.
