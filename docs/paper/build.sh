#!/usr/bin/env bash
# Build the citable papers from docs/paper/ into docs/paper/build/.
#
# Requirements: pandoc (3.x) and a TeX distribution providing lualatex.
# lualatex is used because a build with a fixed SOURCE_DATE_EPOCH is
# byte-reproducible (xelatex's font subsetting is not).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
out="$here/build"

for tool in pandoc lualatex; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "build.sh: missing required tool: $tool" >&2
    echo "  install pandoc (>= 3) and a TeX Live with lualatex" >&2
    exit 1
  fi
done

hash_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

mkdir -p "$out/joss"

# A fixed epoch makes the PDFs byte-reproducible from any checkout of the
# same sources (lualatex honors SOURCE_DATE_EPOCH + FORCE_SOURCE_DATE).
# The default is 2026-12-25T00:00:00Z, the date of the snapshot this
# draft carries; override it when tagging a release archive.
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-1798156800}"
export SOURCE_DATE_EPOCH
export FORCE_SOURCE_DATE=1

pdf_opts=(--pdf-engine=lualatex --variable geometry:margin=1in --variable fontsize=11pt)

echo "==> calculus.pdf"
pandoc "$here/calculus.md" -o "$out/calculus.pdf" "${pdf_opts[@]}"

echo "==> composition-calculus.pdf"
pandoc "$here/composition-calculus.md" -o "$out/composition-calculus.pdf" "${pdf_opts[@]}"

echo "==> joss/paper.pdf"
pandoc "$here/joss/paper.md" \
  --citeproc \
  --bibliography="$here/joss/paper.bib" \
  --lua-filter="$here/joss/joss-meta.lua" \
  -o "$out/joss/paper.pdf" \
  "${pdf_opts[@]}"

for f in "$out/calculus.pdf" "$out/composition-calculus.pdf" "$out/joss/paper.pdf"; do
  test -s "$f"
done

(
  cd "$out"
  for f in calculus.pdf composition-calculus.pdf joss/paper.pdf; do
    printf '%s  %s\n' "$(hash_file "$f")" "$f"
  done
) > "$out/SHA256SUMS"

{
  printf 'source_commit: %s\n' "$(git -C "$repo" rev-parse HEAD 2>/dev/null || echo unversioned)"
  printf 'source_date_epoch: %s\n' "$SOURCE_DATE_EPOCH"
  printf 'pandoc: %s\n' "$(pandoc --version | head -1)"
  printf 'lualatex: %s\n' "$(lualatex --version | head -1)"
  printf 'sources:\n'
  for f in calculus.md composition-calculus.md joss/paper.md joss/paper.bib joss/joss-meta.lua build.sh; do
    printf '  %s  %s\n' "$(hash_file "$here/$f")" "$f"
  done
  printf 'outputs:\n'
  sed 's/^/  /' "$out/SHA256SUMS"
} > "$out/build-info.txt"

echo
cat "$out/build-info.txt"
