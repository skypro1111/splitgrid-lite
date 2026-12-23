#!/bin/sh
# Builds the GitHub release of Lite: signed with the team's Developer ID Application certificate, notarized by
# Apple and stapled, so it opens on any Mac without a Gatekeeper warning. Leaves
# target/release/SplitGrid-Lite-<version>.zip (the app, ditto-zipped) for `gh release create`.
#
#   [SG_SIGN_IDENTITY=<sha1>] [SG_NOTARY_PROFILE=splitgrid-notary] scripts/release.sh
#
# Once per machine: a "Developer ID Application" certificate in the login keychain (Xcode → Settings →
# Accounts → Manage Certificates), and notarytool credentials stored under the profile name
# (`xcrun notarytool store-credentials splitgrid-notary --apple-id … --team-id …`).
set -eu
cd "$(dirname "$0")/.."
PROFILE=${SG_NOTARY_PROFILE:-splitgrid-notary}
IDENTITY=${SG_SIGN_IDENTITY:-$(security find-identity -v -p codesigning | awk '/"Developer ID Application: / { print $2; exit }')}
[ -n "$IDENTITY" ] || { echo "release.sh: no Developer ID Application certificate in the keychain" >&2; exit 1; }
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="target/release/SplitGrid Lite.app"
ZIP="target/release/SplitGrid-Lite-$VERSION.zip"

SG_SIGN_IDENTITY="$IDENTITY" sh scripts/bundle.sh
codesign --verify --deep --strict "$APP"
codesign -d --verbose=2 "$APP" 2>&1 | grep -q 'flags=.*runtime' || { echo "release.sh: not signed with the hardened runtime" >&2; exit 1; }

rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
echo "notarizing $ZIP (this takes a few minutes)…"
xcrun notarytool submit "$ZIP" --keychain-profile "$PROFILE" --wait
xcrun stapler staple "$APP"
xcrun stapler validate "$APP"
# The zip again, now with the ticket stapled into the app.
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
spctl --assess --type execute --verbose "$APP"
echo "release: $ZIP (version $VERSION)"
