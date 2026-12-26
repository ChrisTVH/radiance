#!/usr/bin/env bash
# Run a browser test command using an isolated in-memory Secret Service.
set -euo pipefail
if [[ ${1:-} == --help || $# == 0 ]]; then
    printf '%s\n' 'Usage: test-browser-vault.sh COMMAND [ARGS...]' 'Requires dbus-run-session, Python dbus/gi, and a staged target-specific radiance-gocryptfs executable.' 'Run only synthetic browser fixtures. The real desktop wallet is never contacted.'
    exit 0
fi
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd -P)
exec dbus-run-session --config-file="$root/tools/data/browser-fixtures/private-browser-bus.conf" -- python3 "$root/tools/python/browser_fixtures/radiance_browser_fixtures/keyring.py" "$@"
