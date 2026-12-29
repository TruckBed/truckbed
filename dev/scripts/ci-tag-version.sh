#!/usr/bin/env bash
# Fails unless a version tag names the version the code carries: `v`, then the workspace's version
# in Cargo.toml, to the letter (v0.1.0 for 0.1.0, v0.2.0-alpha.1 for 0.2.0-alpha.1). CI runs it for
# a version tag before anything is published, so no image goes out under one version while its
# server reports another.
#   dev/scripts/ci-tag-version.sh <tag>
set -euo pipefail
cd "$(dirname "$0")/../.."

[ "$#" -eq 1 ] || { echo "usage: ci-tag-version.sh <tag>" >&2; exit 2; }
tag=$1

# The one `version` line of [workspace.package]: every crate takes its version from there. A file
# that can't be read ends at the message below, like one without the line.
version="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml || true)"
if [ -z "$version" ] || [ "$(wc -l <<<"$version")" -ne 1 ]; then
    echo "Cargo.toml: no single version under [workspace.package] to hold the tag $tag to" >&2
    exit 1
fi

if [ "$tag" != "v$version" ]; then
    echo "The tag $tag isn't the code's version: Cargo.toml says $version, whose tag is v$version." >&2
    echo "Nothing is published for it. Change the version in a commit and tag that commit, or tag" >&2
    echo "this one as v$version." >&2
    exit 1
fi
echo "the tag $tag names the code's version, $version"
