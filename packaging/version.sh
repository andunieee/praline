#!/usr/bin/env bash
# Print the project version, taken from the git tag (without its leading "v").
# Cargo.toml has no version field: the tags are the source of truth. VERSION overrides the lookup, which is
# what the release workflow uses to pass the tag it was started from.
# Usage: packaging/version.sh   -> 0.1.0
set -euo pipefail
cd "$(dirname "$0")/.."

if [ -n "${VERSION:-}" ]; then
    printf '%s\n' "${VERSION#v}"
    exit 0
fi

tag=$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)
if [ -n "$tag" ]; then
    printf '%s\n' "${tag#v}"
else
    printf '0.0.0\n'
fi
