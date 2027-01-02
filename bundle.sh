#!/bin/sh
# Builds Dictate.app next to this script, or at the path given.
set -e
cd "$(dirname "$0")"
cargo build --release
out=${1:-Dictate.app}
rm -rf "$out"
app=$out/Contents
mkdir -p "$app/MacOS" "$app/Resources"
cp target/release/dictate "$app/MacOS/"
cp Info.plist "$app/"
cp Dictate.icns ../tinyasr/models/en-ru-uk.tzf ../tinyasr/models/silero_vad.onnx "$app/Resources/"
# A real certificate keeps the Accessibility permission across rebuilds; an ad-hoc signature ("-") loses it each time.
# The one for releases goes first: macOS refuses Open at Login to an app whose signature changed along with its folder.
# SIGN picks another one.
release=2D930B11830EB68C27F906CBA23BA9399176013C
id=${SIGN:-$(security find-identity -p codesigning | grep -o -m1 $release || security find-identity -v -p codesigning | awk 'NR==1 && $2 ~ /^[0-9A-F]+$/ {print $2}')}
codesign --force --sign "${id:--}" "$out"
