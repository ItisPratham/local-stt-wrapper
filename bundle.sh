#!/bin/sh
# Builds Dictate.app next to this script.
set -e
cd "$(dirname "$0")"
cargo build --release
rm -rf Dictate.app
app=Dictate.app/Contents
mkdir -p $app/MacOS $app/Resources
cp target/release/dictate $app/MacOS/
cp Info.plist $app/
cp Dictate.icns ../tinyasr/models/en-ru-uk.tzf ../tinyasr/models/silero_vad.onnx $app/Resources/
# A real certificate keeps the Accessibility permission across rebuilds; an ad-hoc signature ("-") loses it each time.
id=$(security find-identity -v -p codesigning | awk 'NR==1 && $2 ~ /^[0-9A-F]+$/ {print $2}')
codesign --force --sign "${id:--}" Dictate.app
