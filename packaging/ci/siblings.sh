#!/usr/bin/env bash
# Clone the sibling crates that Cargo.toml refers to by path (../freya-hypereffect, ../freya-cop,
# ../hypereffect and ../cassis) at the revisions the release pins. The checkout happens in the parent
# directory of this repository, where the path dependencies expect them.
#
# The revisions are set in .github/workflows/release.yml. Bump them there when the sibling crate
# changes and the release should pick it up.
set -euo pipefail
cd "$(dirname "$0")/../.."
parent=$(cd .. && pwd)

checkout() {
    local name=$1 repo=$2 rev=$3 dir="$parent/$1"
    if [ ! -d "$dir/.git" ]; then
        rm -rf "$dir"
        git init -q "$dir"
        git -C "$dir" remote add origin "$repo"
    fi
    GIT_TERMINAL_PROMPT=0 git -C "$dir" fetch -q --depth 1 origin "$rev"
    # Keep the sources LF on Windows too.
    git -C "$dir" -c core.autocrlf=false -c advice.detachedHead=false checkout -q --detach FETCH_HEAD
}

checkout freya-hypereffect https://github.com/hypereffect/freya-hypereffect.git \
    "${FREYA_HYPEREEFFECT_REV:-0db5b82de01686876d028296205b0d9d740306f9}"
checkout freya-cop https://github.com/andunieee/freya-cop.git \
    "${FREYA_COP_REV:-4d07ddd134562481298620c1a6f5afbaceebdd45}"
checkout hypereffect https://github.com/hypereffect/hypereffect.git \
    "${HYPEREEFFECT_REV:-f2f28654c4dba92a94942a468291b18a00c6719d}"
checkout cassis https://github.com/andunieee/cassis.git \
    "${CASSIS_REV:-5a04b43034a4335311afc3954ef9ea4c1bdeca08}"
