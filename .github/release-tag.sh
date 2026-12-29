#!/usr/bin/env bash
set -euo pipefail

version() {
  cargo metadata --format-version 1 --no-deps --manifest-path "$1" |
    jq -er '.packages[] | select(.name == "list-viewer") | .version'
}

current=$(version Cargo.toml)
tag="v$current"
case "$GITHUB_REF" in
  refs/heads/main)
    if [[ "$BEFORE" == 0000000000000000000000000000000000000000 ]]; then
      echo "Initial branch push has no previous version to compare."
      exit 0
    fi
    previous=$(mktemp -d)
    trap 'rm -rf "$previous"' EXIT
    git archive "$BEFORE" | tar -x -C "$previous"
    old=$(version "$previous/Cargo.toml")
    if [[ "$old" == "$current" ]]; then
      echo "Version unchanged ($current), skipping publication."
      exit 0
    fi
    echo "Version changed: $old -> $current"
    ;;
  refs/tags/v*)
    if [[ "$GITHUB_REF" != "refs/tags/$tag" ]]; then
      echo "::error::Tag must match $tag"
      exit 1
    fi
    ;;
  *) exit 0 ;;
esac

if git show-ref --verify --quiet "refs/tags/$tag" &&
   [[ "$(git rev-parse "refs/tags/$tag^{commit}")" != "$(git rev-parse HEAD)" ]]; then
  echo "::error::$tag already points to a different commit. Choose a new version."
  exit 1
fi
echo "tag=$tag" >> "$GITHUB_OUTPUT"
