# AGENTS.md · Radiance

These rules apply throughout the repository.

## Separation of responsibilities

- Organize directories and files by responsibility. Give each module a clear purpose and a small interface. Separate domain logic, persistence, system integration, and presentation. Avoid catch-all utility modules, circular dependencies, and abstractions for use cases that do not exist yet.
- `crates/core`: download states, rules, and contracts. Keep the domain independent of the operating system, network, filesystem, and UI.
- `crates/http`: HTTP transport and semantics. Keep protocol handling separate from storage, the desktop, and system services.
- `crates/storage`: persistent formats, partial files, publication, and recovery. Keep policy and operation ordering here; delegate native primitives to `radiance-platform::fs`.
- `crates/desktop`: the Iced UI, preferences, scheduling, and application coordination. Access native integrations through the platform API.
- `crates/platform`: native implementations and their dependencies. It must not depend on its consumers or on Iced. `storage` uses the filesystem primitives without enabling the `desktop` feature.

## Platform: operating system → responsibility

- Put OS-dependent logic in `crates/platform/src/<os>/<responsibility>`. On Linux, for example, filesystem primitives live in `src/linux/fs.rs`; the tray, notifications, and keyring live under `src/linux/session/`.
- Re-export capabilities from `crates/platform/src/lib.rs` so consumers do not import internal paths such as `linux::…`. Gate native dependencies by operating system and by the features that need them. Keep Iced-specific configuration with the UI.
- Distinguish Linux, the Unix family, and CPU architectures. Do not use `cfg(unix)` for Linux-only code or create CPU-specific folders to handle OS differences. Do not add empty directories or stub implementations for unsupported systems.
- Share code across systems only when their contracts match and have been verified. An unavailable capability must not report success.

## Changes, data, and validation

- Keep changes within scope. A reorganization must not change behavior, public imports, formats, or compatibility with existing data unless the task requires it. Do not add or change external dependencies without authorization.
- Preserve persistence guarantees: private permissions, file identity checks, publication without overwriting where required, and recovery after interruption. Do not store passwords in profiles or include them in logs. Use temporary profiles and isolated services when testing the keyring, D-Bus, or the tray.
- Run checks that match the change. For code changes, start with `cargo fmt --all -- --check`, Clippy, and the relevant tests with `--locked`. For changes to system integration, also verify the real entry point in an isolated session. Do not claim support for an OS or architecture based on a partial build.
- For commits and versions, follow `.agents/skills/commit-standard` and `.agents/skills/version-standard`. Derive the version from Git rather than editing it by hand. Do not publish or push without authorization.
- Write all project documentation in English. Document current behavior and what is needed to maintain it. Report incident diagnoses, review findings, and debugging notes separately.
