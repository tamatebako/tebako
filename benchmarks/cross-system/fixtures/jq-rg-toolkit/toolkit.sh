#!/bin/sh
# Shared jq-rg toolkit fixture: jq query + rg scan over the fixture directory.
set -eu
dir="$1"
total="$(jq -f "$dir/query.jq" "$dir/records.json")"
matches="$(rg -c '"kind": "alpha"' "$dir/records.json")"
printf 'jq_sum=%s rg_matches=%s\n' "$total" "$matches"
