#!/bin/sh
# Builds the App Store / TestFlight version and uploads it to App Store Connect (the app's record there must exist,
# bundle id dev.splitgrid.remote). Signing is automatic with the Xcode account of the team; the distribution
# profile turns the push entitlement to production.
#
#   SG_TEAM=<team id> [SG_BUILD=<build number>] [SG_UPLOAD=0] ios/scripts/archive-appstore.sh
#
# SG_BUILD: the build number, higher on every upload (default: the current time, yyyymmddHHMM).
# SG_UPLOAD=0 only exports the .ipa (into $SG_OUT) instead of uploading it.
set -eu
: "${SG_TEAM:?set SG_TEAM to your signing team id}"
cd "$(dirname "$0")/.."
BUILD=${SG_BUILD:-$(date +%Y%m%d%H%M)}
WORK=${SG_OUT:-${TMPDIR:-/tmp}/splitgrid-ios-appstore}
ARCHIVE="$WORK/SplitGrid.xcarchive"
DESTINATION=upload
[ "${SG_UPLOAD:-1}" = 0 ] && DESTINATION=export
rm -rf "$WORK"
mkdir -p "$WORK"
cat > "$WORK/ExportOptions.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>method</key><string>app-store-connect</string>
  <key>destination</key><string>$DESTINATION</string>
  <key>teamID</key><string>$SG_TEAM</string>
  <key>signingStyle</key><string>automatic</string>
  <key>uploadSymbols</key><true/>
  <key>manageAppVersionAndBuildNumber</key><false/>
</dict>
</plist>
PLIST
xcodegen generate -q
echo "archiving build $BUILD"
xcodebuild -project SplitGrid.xcodeproj -scheme SplitGrid -configuration Release -destination "generic/platform=iOS" -archivePath "$ARCHIVE" \
  DEVELOPMENT_TEAM="$SG_TEAM" CODE_SIGN_STYLE=Automatic CURRENT_PROJECT_VERSION="$BUILD" -allowProvisioningUpdates -skipPackagePluginValidation -quiet archive
# Xcode packs the .ipa with rsync and fails ("Copy failed") with a newer one (Homebrew's) first on PATH.
PATH="/usr/bin:/bin:/usr/sbin:/sbin:$PATH" xcodebuild -exportArchive -archivePath "$ARCHIVE" -exportOptionsPlist "$WORK/ExportOptions.plist" -exportPath "$WORK/export" -allowProvisioningUpdates
if [ "$DESTINATION" = upload ]; then
  echo "uploaded build $BUILD; it shows in App Store Connect > TestFlight once Apple has processed it"
else
  echo "exported: $WORK/export"
fi
