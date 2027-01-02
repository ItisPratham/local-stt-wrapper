#!/bin/sh
# Builds Dictate-<version>.dmg, for other people to install. No paid developer account needed.
# Releases are signed with a self-made certificate, "Dictate". Gatekeeper doesn't care for it, but macOS knows an update
# by it and keeps the permissions. It has to be this very one, hence the checksum. Without it: SIGN=- ./dmg.sh
set -e
cd "$(dirname "$0")"
dmg=Dictate-$(plutil -extract CFBundleShortVersionString raw Info.plist).dmg
stage=target/dmg
rm -rf $stage "$dmg"
mkdir -p $stage

# leaves your home folder's name out of the program
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/build"
SIGN=${SIGN:-2D930B11830EB68C27F906CBA23BA9399176013C} ./bundle.sh $stage/Dictate.app
if grep -rqF "$HOME" $stage; then echo "$HOME is still in the app" >&2; exit 1; fi
ln -s /Applications $stage/Applications

# the licenses of everything inside ask to come along
{
	printf '== Dictate\n\n'; cat LICENSE
	printf '\n== tinyasr and its speech models\n\n'; cat ../tinyasr/LICENSE
	printf '\n== Silero VAD\n\n'; sed 's/^Copyright.*/Copyright (c) 2020-present Silero Team/' LICENSE
	cargo tree --prefix none -e normal,no-proc-macro -f '{p}|{l}' | sed 's/ (\*)$//' | grep -v ' (/' | sort -u | while IFS='|' read -r crate license; do
		printf '\n== %s (%s)\n\n' "$crate" "$license"
		cat "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$(echo "$crate" | sed 's/ v/-/')"/[Ll][Ii][Cc][Ee][Nn][SsCc][Ee]* 2>/dev/null || true
	done
} > $stage/Licenses.txt

hdiutil create -quiet -volname Dictate -srcfolder $stage -format ULMO "$dmg"
rm -rf $stage # or Spotlight lists a second Dictate
echo "$dmg"
