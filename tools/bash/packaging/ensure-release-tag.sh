#!/usr/bin/env bash
# Ensure the remote tag points to the packaged commit without moving a ref.
set -euo pipefail
export GIT_TERMINAL_PROMPT=0
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd -P)

if [[ $# == 1 && $1 == --help ]]; then
    printf "%s\n" "Usage: ensure-release-tag.sh [--check|--require] VERSION COMMIT"
    exit 0
fi
mode=create
case ${1:-} in
    --check) mode=check; shift ;;
    --require) mode=require; shift ;;
esac
if [[ $# != 2 ]]; then
    printf 'Usage: %s VERSION COMMIT\n' "$0" >&2
    exit 2
fi
version=$1
commit=$2
if [[ ! $version =~ ^[0-9]{2}\.(1[0-2]|[1-9])\.[1-9][0-9]*$ ]] ||
   [[ ! $commit =~ ^([0-9a-f]{40}|[0-9a-f]{64})$ ]]; then
    printf 'Expected a YY.M.N release and a full commit ID.\n' >&2
    exit 2
fi
tag="refs/tags/$version"
git_cmd=(git -C "$root")
if [[ -n ${GH_TOKEN:-} ]]; then
    # Use the publish job token only for these Git invocations.
    git_cmd+=(-c credential.helper= -c 'credential.helper=!gh auth git-credential')
fi
if [[ $("${git_cmd[@]}" rev-parse --verify 'HEAD^{commit}') != "$commit" ]]; then
    printf 'The release checkout does not match the packaged commit.\n' >&2
    exit 1
fi

remote_target() {
    # An annotated tag has a second, peeled ref for the underlying commit.
    local refs
    refs=$("${git_cmd[@]}" ls-remote origin "$tag" "$tag^{}") || return
    awk -v tag="$tag" '
        $2 == tag { direct = $1 }
        $2 == tag "^{}" { peeled = $1 }
        END { if (peeled != "") print peeled; else if (direct != "") print direct }
    ' <<< "$refs"
}

target=$(remote_target)
if [[ -z $target && $mode == require ]]; then
    printf "Required release tag %s does not exist.\n" "$version" >&2
    exit 1
fi
if [[ -z $target && $mode == check ]]; then
    printf "Release tag %s is available.\n" "$version"
    exit 0
fi
if [[ -z $target ]]; then
    # A concurrent creator may win. Re-read even on push failure and only
    # accept the expected commit; tag updates are never forced.
    "${git_cmd[@]}" push --no-follow-tags origin "$commit:$tag" ||
        printf 'Tag push failed; checking the remote target before continuing.\n' >&2
    target=$(remote_target)
fi
if [[ $target != "$commit" ]]; then
    printf 'Remote tag %s does not point to the packaged commit %s.\n' "$version" "$commit" >&2
    exit 1
fi
