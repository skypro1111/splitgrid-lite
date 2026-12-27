#!/bin/sh
# Builds the app signed for a real iPhone and installs it there. A free (Personal Team) profile lasts 7 days:
# run this again to renew it.
#
#   SG_TEAM=<team id> SG_DEVICE=<device udid or name> [SG_PUSH=1] ios/scripts/install-device.sh
#
# SG_PUSH=1 keeps the push entitlements (App/SplitGrid.entitlements), which only a paid team can sign; without it
# the app gets no native pushes.
# Team ids: Xcode > Settings > Accounts. Devices: `xcrun devicectl list devices`.
set -eu
: "${SG_TEAM:?set SG_TEAM to your signing team id}"
: "${SG_DEVICE:?set SG_DEVICE to the device udid or name}"
cd "$(dirname "$0")/.."
DD=${SG_DERIVED_DATA:-${TMPDIR:-/tmp}/splitgrid-ios-device}
# An empty CODE_SIGN_ENTITLEMENTS still asks for the project's capabilities: point it at an empty file instead.
ENTITLEMENTS=scripts/no-push.entitlements
[ "${SG_PUSH:-0}" = 1 ] && ENTITLEMENTS=App/SplitGrid.entitlements
xcodegen generate -q
xcodebuild -project SplitGrid.xcodeproj -scheme SplitGrid -configuration Release -destination "id=$SG_DEVICE" -derivedDataPath "$DD" \
  DEVELOPMENT_TEAM="$SG_TEAM" CODE_SIGN_STYLE=Automatic CODE_SIGN_ENTITLEMENTS="$ENTITLEMENTS" -allowProvisioningUpdates -allowProvisioningDeviceRegistration -skipPackagePluginValidation -quiet build
xcrun devicectl device install app --device "$SG_DEVICE" "$DD/Build/Products/Release-iphoneos/SplitGrid.app"
# Fails until the developer is trusted on the phone once: Settings > General > VPN & Device Management.
xcrun devicectl device process launch --device "$SG_DEVICE" dev.splitgrid.remote || echo "installed; trust the developer on the phone, then open SplitGrid"
