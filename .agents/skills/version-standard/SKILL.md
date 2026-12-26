---
name: version-standard
description: Resolve Radiance's YY.M.N version from Git and verify the number used in release artifacts or version displays. Use for current versions, versions of specific commits, and release numbering.
---

# Radiance Version Standard

Run the canonical calculator from the repository root; do not derive the
version from Cargo package placeholders or an abbreviated hash.

```sh
tools/bash/build/release-version.sh                 # current UTC month through now, at HEAD
tools/bash/build/release-version.sh --commit HEAD   # reproducible version for a build or release
tools/bash/build/release-version.sh --commit <ref>  # version of another commit or branch
```

- `YY.M.N` is the two-digit year, the unpadded month, and the number of
  commits reachable from the selected revision whose committer timestamps
  fall in the relevant UTC calendar month through the cutoff, inclusive.
  With `--commit`, the cutoff is the selected commit's committer timestamp.
  It is not a rolling window or a first-parent count.
- An exact numeric release tag on the selected revision takes precedence.
  Shallow history without an exact valid tag cannot supply a reliable count.
  Report the error rather than guessing.
- Build releases with `tools/bash/build/build-release.sh` from a clean checkout.
  The tool builds the selected commit and embeds the computed version in
  `radiance --version` and the default HTTP `User-Agent`.
- An ordinary Cargo build from a checkout with commits embeds the
  reproducible version for HEAD. `RADIANCE_BUILD_VERSION` takes precedence
  when supplied. Without a checkout or a first commit, the build reports
  `Radiance dev` and sends `Radiance/dev` by default, never as a release version.
- Calculating a version does not create a tag or publish a release.
