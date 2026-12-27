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
    jq --arg version "$version" --arg marker "$marker" '
        [.[][] | select(.tag_name == $version or
            (.draft == true and ((.body // "") | contains($marker))))]
    ' "$work/releases.json" > "$work/current.json"
    [[ $(jq 'length' "$work/current.json") -le 1 ]] || fail 'Ambiguous release identity.'
    # Prevent an older manually dispatched run from becoming the latest release.
    jq -r '.[][] | select(.draft == false and .prerelease == false) | .tag_name |
        select(test("^[0-9]{2}\\.(1[0-2]|[1-9])\\.[1-9][0-9]*$"))' "$work/releases.json" > "$work/versions"
    latest=$( { printf '%s\n' "$version"; cat "$work/versions"; } | sort -V | tail -1)
    [[ $latest == "$version" ]] || fail "A newer public release already exists ($latest)."

}

validate_draft() {
    local file=$1
    jq -e '.draft == true and .prerelease == false' "$file" >/dev/null ||
        fail 'This version already has a published release. Nothing will be overwritten.'
    jq -e --arg marker "$marker" --arg version "$version" '
        (.body | type == "string" and contains($marker)) and
        ((.tag_name // "") | . == $version or . == "" or test("^untagged-[0-9a-f]+$"))
    ' "$file" >/dev/null || fail 'Existing draft is not owned by this release transaction.'
    draft_id=$(jq -er '.id | select(type == "number")' "$file")
    [[ $draft_id =~ ^[1-9][0-9]*$ ]] || fail 'Invalid draft ID.'
}

check_current() {
    release_id=''
    if [[ $(jq 'length' "$work/current.json") == 0 ]]; then return; fi
    jq '.[0]' "$work/current.json" > "$work/current-draft.json"
    validate_draft "$work/current-draft.json"
    release_id=$draft_id
}

verify_draft_identity() {
    local previous_id=$release_id
    read_releases
    check_current
    # The list can lag creation. A conflicting ID is never acceptable, and
    # the exact resource must still be an owned draft when fetched by ID.
    [[ -z $release_id || $release_id == "$previous_id" ]] || fail 'Draft identity changed.'
    release_id=$previous_id
    gh api "$api/$release_id" > "$work/current-draft.json"
    validate_draft "$work/current-draft.json"
    [[ $draft_id == "$release_id" ]] || fail 'Draft identity changed.'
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
    # Use the creation response rather than resolving a transient draft URL
    # or assuming the release list already contains the new resource.
    jq -n --rawfile body "$work/notes.md" --arg title "Radiance $version" \
        --arg tag "$version" --arg commit "$commit" \
        '{body:$body,name:$title,tag_name:$tag,target_commitish:$commit,draft:true,prerelease:false}' \
        > "$work/create.json"
    gh api --method POST "$api" --input "$work/create.json" > "$work/created.json"
    validate_draft "$work/created.json"
    release_id=$draft_id
fi
verify_draft_identity

upload_asset() {
    local name=$1 encoded_name
    encoded_name=$(jq -nr --arg name "$name" '$name | @uri')
    # The numeric release ID is authoritative, even while the draft has an
    # untagged URL. Send credentials only to the fixed GitHub uploads host.
    printf 'Authorization: Bearer %s\nAccept: application/vnd.github+json\n' "$GH_TOKEN" |
        curl -q --silent --show-error --fail-with-body --proto '=https' \
            --request POST --header @- --header 'Content-Type: application/octet-stream' \
            --data-binary "@$assets_dir/$name" \
            --output "$work/uploaded.json" \
            "https://uploads.github.com/$api/$release_id/assets?name=$encoded_name"
    jq -e --arg name "$name" --arg digest "${hashes[$name]}" \
        '.name == $name and .state == "uploaded" and .digest == $digest' \
        "$work/uploaded.json" >/dev/null || fail "Uploaded asset could not be verified: $name."
}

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
        upload_asset "$name"
    fi
done
# Confirm the actual server-side digests before the draft becomes public.
read_assets
verify_uploaded
(( ${#uploaded[@]} == ${#hashes[@]} )) || fail 'Draft asset set is incomplete.'
"$tag_tool" --require "$version" "$commit"
verify_draft_identity
jq -n --rawfile body "$work/notes.md" --arg title "Radiance $version" \
    --arg tag "$version" --arg commit "$commit" \
    '{body:$body,name:$title,tag_name:$tag,target_commitish:$commit,draft:false,prerelease:false}' \
    > "$work/publish.json"
gh api --method PATCH "$api/$release_id" --input "$work/publish.json" > "$work/published.json"
jq -e --arg version "$version" --argjson id "$release_id" \
    '.id == $id and .tag_name == $version and .draft == false and .prerelease == false' \
    "$work/published.json" >/dev/null || fail 'Publication could not be verified.'
read_assets
verify_uploaded
(( ${#uploaded[@]} == ${#hashes[@]} )) || fail 'Published asset set is incomplete.'
"$tag_tool" --require "$version" "$commit"
jq -r '.html_url' "$work/published.json"
