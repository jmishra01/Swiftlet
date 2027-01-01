#!/usr/bin/env bash
# Runs every Rust example, and fails if one of them exits with an error or writes to stderr.
#
# Examples print unexpected errors to stderr, often without exiting with an error. An error that an
# example shows on purpose goes to stdout.
set -euo pipefail

cd "$(dirname "$0")/../.."
cargo build --workspace --examples --all-features
target=$(cargo metadata --no-deps --format-version 1 | jq -r .target_directory)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
examples=(crates/*/examples/*.rs)
failed=0

# Some examples write files, so they run in a directory of their own.
mkdir "$work/files"
for file in "${examples[@]}"; do
    status=0
    (cd "$work/files" && "$target/debug/examples/$(basename "$file" .rs)") \
        > "$work/output" 2> "$work/all-errors" < /dev/null || status=$?
    # The heap profiler reports to stderr.
    grep -v '^dhat: ' "$work/all-errors" > "$work/errors" || true
    if [ "$status" -ne 0 ] || [ -s "$work/errors" ]; then
        failed=$((failed + 1))
        echo "FAILED: $file (exit status $status)"
        tail -n 20 "$work/output"
        cat "$work/errors"
        echo
    fi
done

echo "$((${#examples[@]} - failed)) of ${#examples[@]} examples passed"
[ "$failed" -eq 0 ]
