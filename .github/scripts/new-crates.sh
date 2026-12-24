#!/usr/bin/env bash
# Prints the crates whose version is not on crates.io yet, as `-p name` arguments.
#
# Crates that were already published are compared with the published source. A difference means
# that the version was not raised: a warning, or an error with `--strict`.
set -euo pipefail

strict=${1:-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
new=()
failed=0

for crate in re-parser swiftlet swiftlet-macros; do
    version=$(cargo metadata --no-deps --format-version 1 |
        jq -r --arg name "$crate" '.packages[] | select(.name == $name) | .version')
    archive="$work/$crate.crate"
    # static.crates.io answers 403 or 404 for a version that does not exist.
    status=$(curl --silent --show-error --retry 3 --output "$archive" --write-out '%{http_code}' \
        "https://static.crates.io/crates/$crate/$crate-$version.crate")

    case "$status" in
    200)
        tar -xzf "$archive" -C "$work"
        if diff -rq "$work/$crate-$version/src" "crates/$crate/src" >&2; then
            echo "$crate $version is already published." >&2
        else
            message="$crate has changed since $version was published. Raise its version."
            if [ "$strict" = --strict ]; then
                echo "::error::$message" >&2
                failed=1
            else
                echo "::warning::$message" >&2
            fi
        fi
        ;;
    403 | 404)
        echo "$crate $version is new." >&2
        new+=(-p "$crate")
        ;;
    *)
        echo "::error::crates.io answered $status for $crate $version." >&2
        failed=1
        ;;
    esac
done

[ "$failed" = 0 ]
echo "${new[*]-}"
