#!/usr/bin/env bash
# Publish only the verified package set for the exact manually selected commit.
set -euo pipefail
export GIT_TERMINAL_PROMPT=0

fail() { printf 'Release: %s\n' "$*" >&2; exit 1; }
usage() {
    printf '%s\n' 'Usage: publish-release.sh --check VERSION COMMIT' \
        '       publish-release.sh --publish VERSION COMMIT ASSET_DIRECTORY (manual CI only)'
}
if [[ $# == 1 && $1 == --help ]]; then usage; exit 0; fi
[[ $# -ge 3 ]] || fail 'See --help.'
mode=$1
version=$2
commit=$3
[[ $version =~ ^[0-9]{2}\.(1[0-2]|[1-9])\.[1-9][0-9]*$ &&
   $commit =~ ^([0-9a-f]{40}|[0-9a-f]{64})$ ]] || fail 'Invalid version or commit.'
[[ ${GITHUB_REPOSITORY:-} =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ && -n ${GH_TOKEN:-} ]] ||
    fail 'GitHub repository and job token required.'
case $mode in
    --check) [[ $# == 3 ]] || fail 'See --help.' ;;
    --publish)
        [[ $# == 4 && ${GITHUB_ACTIONS:-} == true && ${GITHUB_EVENT_NAME:-} == workflow_dispatch &&
           ${RELEASE_PUBLISH:-} == true ]] || fail 'Publication requires a manually approved CI run.'
        ;;
    *) fail 'See --help.' ;;
esac
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd -P)
[[ $(git -C "$root" rev-parse --verify 'HEAD^{commit}') == "$commit" ]] || fail 'Checkout mismatch.'
[[ $("$root/tools/bash/build/release-version.sh" --commit "$commit") == "$version" ]] || fail 'Version mismatch.'
tag_tool=$root/tools/bash/packaging/ensure-release-tag.sh
"$tag_tool" --check "$version" "$commit"
repo=$GITHUB_REPOSITORY
api="repos/$repo/releases"
marker="<!-- radiance-ci:$version:$commit -->"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

read_releases() {
    # An API/network/auth failure must not be interpreted as a missing release.
    gh api --paginate --slurp "$api?per_page=100" > "$work/releases.json"
    jq -e 'type == "array" and all(.[]; type == "array")' "$work/releases.json" >/dev/null
    jq --arg version "$version" '[.[][] | select(.tag_name == $version)]' "$work/releases.json" > "$work/current.json"
    [[ $(jq 'length' "$work/current.json") -le 1 ]] || fail 'Ambiguous release identity.'
    # Prevent an older manually dispatched run from becoming the latest release.
    jq -r '.[][] | select(.draft == false and .prerelease == false) | .tag_name |
        select(test("^[0-9]{2}\\.(1[0-2]|[1-9])\\.[1-9][0-9]*$"))' "$work/releases.json" > "$work/versions"
    latest=$( { printf '%s\n' "$version"; cat "$work/versions"; } | sort -V | tail -1)
    [[ $latest == "$version" ]] || fail "A newer public release already exists ($latest)."

}

check_current() {
    release_id=''
    if [[ $(jq 'length' "$work/current.json") == 0 ]]; then return; fi
    jq -e '.[0].draft == true and .[0].prerelease == false' "$work/current.json" >/dev/null ||
        fail 'This version already has a published release. Nothing will be overwritten.'
    jq -e --arg marker "$marker" '.[0].body | type == "string" and contains($marker)' "$work/current.json" >/dev/null ||
        fail 'Existing draft is not owned by this release transaction.'
    release_id=$(jq -er '.[0].id | select(type == "number")' "$work/current.json")
    [[ $release_id =~ ^[0-9]+$ ]] || fail 'Invalid draft ID.'
}

read_releases
check_current
if [[ $mode == --check ]]; then exit 0; fi

assets_dir=$(realpath -e -- "$4")
shopt -s nullglob
packages=("$assets_dir"/*.deb "$assets_dir"/*.rpm "$assets_dir"/*.AppImage)
[[ ${#packages[@]} == 6 ]] || fail 'Expected six packages.'
declare -A hashes
for package in "${packages[@]}"; do
    name=${package##*/}
    [[ -f $package && ! -L $package && -f $package.sha256 && ! -L $package.sha256 ]] ||
        fail "Invalid asset $name."
    actual=$(cd "$assets_dir"; sha256sum -- "$name")
    [[ $(<"$package.sha256") == "$actual" ]] || fail "Checksum mismatch: $name."
    for file in "$package" "$package.sha256"; do
        digest=$(sha256sum -- "$file")
        hashes[${file##*/}]="sha256:${digest%% *}"
    done
done

# The previous public release, not a reserved tag or incomplete draft, defines
# the changelog boundary. Fetch missing tags without changing the checkout.
git -C "$root" -c credential.helper= -c 'credential.helper=!gh auth git-credential' \
    fetch --tags --no-recurse-submodules origin
read_releases
check_current
jq -r '[.[][] | select(.draft == false and .prerelease == false) | .tag_name] | unique[]' \
    "$work/releases.json" > "$work/published-tags"
"$root/tools/python/build/release-notes.py" --commit "$commit" --version "$version" \
    --assets "$assets_dir" --published-tags "$work/published-tags" > "$work/notes.md"
printf '\n\n%s\n' "$marker" >> "$work/notes.md"

# The first release needs no tag. Reserve the exact commit only after all
# matrix jobs and local artifact/notes checks succeeded.
"$tag_tool" "$version" "$commit"
if [[ -z $release_id ]]; then
    gh release create "$version" --repo "$repo" --draft --verify-tag --target "$commit" \
        --title "Radiance $version" --notes-file "$work/notes.md"
    read_releases
    check_current
    [[ -n $release_id ]] || fail 'Draft was not created.'
fi

read_assets() {
    gh api --paginate --slurp "$api/$release_id/assets?per_page=100" > "$work/remote-assets.json"
    jq -e 'type == "array" and all(.[]; type == "array")' "$work/remote-assets.json" >/dev/null
    jq -r '.[][] | [.name, .state, .digest] | @tsv' "$work/remote-assets.json" > "$work/assets.tsv"
}
verify_uploaded() {
    local name state digest
    declare -gA uploaded=()
    while IFS=$'\t' read -r name state digest; do
        [[ -n $name && ${hashes[$name]+present} && ! ${uploaded[$name]+present} &&
           $state == uploaded && $digest == "${hashes[$name]}" ]] ||
            fail 'Draft contains an unexpected, incomplete, or mismatched asset. No asset will be replaced.'
        uploaded[$name]=1
    done < "$work/assets.tsv"
}
read_assets
verify_uploaded
for name in "${!hashes[@]}"; do
    if [[ ! ${uploaded[$name]+present} ]]; then
        gh release upload "$version" --repo "$repo" "$assets_dir/$name"
    fi
done
# Confirm the actual server-side digests before the draft becomes public.
read_assets
verify_uploaded
(( ${#uploaded[@]} == ${#hashes[@]} )) || fail 'Draft asset set is incomplete.'
"$tag_tool" --require "$version" "$commit"
read_releases
previous_id=$release_id
check_current
[[ $release_id == "$previous_id" ]] || fail 'Draft identity changed.'
jq -n --rawfile body "$work/notes.md" --arg title "Radiance $version" \
    '{body:$body,name:$title,draft:false,prerelease:false}' > "$work/publish.json"
gh api --method PATCH "$api/$release_id" --input "$work/publish.json" > "$work/published.json"
jq -e --arg version "$version" --argjson id "$release_id" \
    '.id == $id and .tag_name == $version and .draft == false and .prerelease == false' \
    "$work/published.json" >/dev/null || fail 'Publication could not be verified.'
read_assets
verify_uploaded
(( ${#uploaded[@]} == ${#hashes[@]} )) || fail 'Published asset set is incomplete.'
"$tag_tool" --require "$version" "$commit"
jq -r '.html_url' "$work/published.json"
