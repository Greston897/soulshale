#!/usr/bin/env bash
# Run from the server directory with the server stopped. The release pipeline pins this tag.
set -euo pipefail
TAG='@RELEASE_TAG@'
NAME='@RELEASE_NAME@-linux-x86_64'
BASE="https://github.com/Greston897/soulshale/releases/download/$TAG"
command -v curl >/dev/null && command -v sha256sum >/dev/null && command -v tar >/dev/null && command -v xz >/dev/null || { echo 'Need curl, sha256sum, tar and xz.' >&2; exit 1; }
[[ -f soulshale.toml || -e soulshale ]] || { echo 'Run in the server directory (soulshale or soulshale.toml must exist).' >&2; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fL --retry 3 "$BASE/SHA256SUMS" -o "$tmp/SHA256SUMS"
curl -fL --retry 3 "$BASE/$NAME.tar.xz" -o "$tmp/$NAME.tar.xz"
curl -fL --retry 3 "$BASE/soulshale-performance.toml" -o "$tmp/soulshale-performance.toml"
(cd "$tmp"; for file in "$NAME.tar.xz" soulshale-performance.toml; do
  line=$(awk -v file="$file" '$2 == file { print }' SHA256SUMS)
  [[ $(printf '%s\n' "$line" | wc -l) == 1 && -n "$line" ]] || { echo "Missing or duplicate checksum: $file" >&2; exit 1; }
  printf '%s\n' "$line" | sha256sum -c -
done)
mkdir "$tmp/extracted"
for file in soulshale soulshale-gnu soulshale-x86-64-v3; do
  tar -xJf "$tmp/$NAME.tar.xz" -C "$tmp/extracted" --strip-components=1 "$NAME/$file"
  [[ -s "$tmp/extracted/$file" ]] || { echo "Missing binary: $file" >&2; exit 1; }
done
backup="soulshale-backup-$(date +%Y%m%d-%H%M%S)-$$"
mkdir "$backup"
for file in soulshale soulshale-gnu soulshale-x86-64-v3 soulshale.toml; do
  [[ ! -e "$file" ]] || cp -p -- "$file" "$backup/$file"
done
for file in soulshale soulshale-gnu soulshale-x86-64-v3; do
  install -m 755 "$tmp/extracted/$file" ".$file.new-$$"
  mv -f -- ".$file.new-$$" "$file"
done
install -m 644 "$tmp/soulshale-performance.toml" ".soulshale.toml.new-$$"
mv -f -- ".soulshale.toml.new-$$" soulshale.toml
echo "Installed $TAG. Previous files: $backup"
echo 'Worlds, plugins and server.properties were not touched. Start the server and check ./soulshale --version.'
