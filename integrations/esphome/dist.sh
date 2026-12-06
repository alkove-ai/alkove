#!/bin/sh
# the bundle the component takes (bundle:): the library for the ESP32-S3, one model per language, manifest.json with their sha256
# ./dist.sh path/to/models   -> dist/alkove-spot-esp-<version>/ from models/<lang>/spot-q4.mcu, its manifest as components/alkove_spot/bundle.json (what the component downloads from the esphome-v<version> release)
set -e
here=$(cd "$(dirname "$0")" && pwd)
models=$(cd "${1:?the models: <lang>/spot-q4.mcu for each language, from spot_mcu_export.py}" && pwd)
langs="fr en es pt it ca ro de nl pl sv"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/lib/Cargo.toml")
out="$here/dist/${DIST:-alkove-spot-esp-$version}"  # DIST: another folder, the checked one kept
. "$HOME/export-esp.sh"
cd "$here/../.."
RUSTFLAGS="--cfg espidf_time64" cargo +esp build --release -p alkove-spot-esp --features chip --target xtensa-esp32s3-espidf -Zbuild-std=std,panic_abort --lib
rm -rf "$out"
mkdir -p "$out"
xtensa-esp32s3-elf-strip --strip-debug -o "$out/libalkove_spot_esp.a" target/xtensa-esp32s3-espidf/release/libalkove_spot_esp.a
for l in $langs; do cp "$models/$l/spot-q4.mcu" "$out/spot-$l.mcu"; done
cp "$here/lib/include/alk_spot.h" "$out/"
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
cat > "$out/manifest.json" <<JSON
{
  "version": "$version",
  "library": { "file": "libalkove_spot_esp.a", "sha256": "$(sha "$out/libalkove_spot_esp.a")", "target": "xtensa-esp32s3-espidf", "esp_nn": "1.4.1" },
  "models": {
$(for l in $langs; do printf '    "%s": { "file": "spot-%s.mcu", "sha256": "%s" }' "$l" "$l" "$(sha "$out/spot-$l.mcu")"; [ "$l" = sv ] || printf ','; printf '\n'; done)
  }
}
JSON
cp "$out/manifest.json" "$here/components/alkove_spot/bundle.json"
ls -la "$out"
