# Signing for the app bundle, sourced by build-app.sh.
#
# An ad-hoc signature runs, but it carries no entitlements Apple will honour,
# and CloudKit is one: without a team-signed build the host library never
# leaves the device it was typed on. So a build given a team finds that
# team's certificate and profile and signs with them; a build given none
# stays ad-hoc and says so in its sync status.
#
# Profiles come from Xcode's own store. `./scripts/provision.sh` asks Xcode
# to create or renew them; nothing here talks to Apple.

# The app's identifiers with Apple. Bundle IDs and iCloud containers are
# global. The signing team needs profiles for these identifiers.
CORDIS_BUNDLE_ID="${CORDIS_BUNDLE_ID:-Roy-Kid.Cordis}"
CORDIS_CLOUD_CONTAINER="${CORDIS_CLOUD_CONTAINER:-iCloud.Roy-Kid.Cordis}"
# The credential provider extension (credential-provider.sh), which is what
# a password manager looks for before it offers to export to Cordis.
CORDIS_PROVIDER_ID="${CORDIS_PROVIDER_ID:-$CORDIS_BUNDLE_ID.CredentialProvider}"
# The Live Activity extension (live-activity.sh). The app publishes the
# state; this is what the lock screen and the island draw.
CORDIS_LIVE_ID="${CORDIS_LIVE_ID:-$CORDIS_BUNDLE_ID.LiveActivity}"
# The App Intents extension (app-intents.sh): Shortcuts' Connect to Host.
CORDIS_INTENTS_ID="${CORDIS_INTENTS_ID:-$CORDIS_BUNDLE_ID.Intents}"
# The Files extension (file-provider.sh): a host's files in Finder.
CORDIS_FILES_ID="${CORDIS_FILES_ID:-$CORDIS_BUNDLE_ID.FileProvider}"
CORDIS_IOS_FILES_GROUP="group.$CORDIS_BUNDLE_ID"
AUTOFILL_ENTITLEMENT=com.apple.developer.authentication-services.autofill-credential-provider

PROFILE_DIRS=(
  "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"
  "$HOME/Library/MobileDevice/Provisioning Profiles"
)

# signing_profile <macos|ios> <team> [bundle-id] [icloud|autofill|icloud+autofill]
#
# The newest unexpired development profile for a bundle (the app, by default)
# on that platform, as a path. Fails with a pointer to provision.sh when there
# is none — a profile that merely exists is not enough, it has to grant what
# the bundle uses: the container, or CloudKit refuses the app at runtime
# rather than at signing; the AutoFill capability, or no password manager
# lists the app as somewhere to export to.
signing_profile() {
  local platform="$1" team="$2" bundle="${3:-$CORDIS_BUNDLE_ID}" needs="${4:-icloud}" key extension wanted
  case "$platform" in
    macos) key=":Entitlements:com.apple.application-identifier"; extension=provisionprofile; wanted=OSX ;;
    ios) key=":Entitlements:application-identifier"; extension=mobileprovision; wanted=iOS ;;
    *) echo "unknown platform: $platform" >&2; return 2 ;;
  esac

  local now best="" best_expiry="" dir file plist expiry
  now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  plist=$(mktemp)
  for dir in "${PROFILE_DIRS[@]}"; do
    [[ -d "$dir" ]] || continue
    for file in "$dir"/*."$extension"; do
      [[ -f "$file" ]] || continue
      security cms -D -i "$file" >"$plist" 2>/dev/null || continue
      local granted
      granted=$(/usr/libexec/PlistBuddy -c "Print $key" "$plist" 2>/dev/null)
      # The team's wildcard serves a bundle that needs no capability.
      [[ "$granted" == "$team.$bundle" || ( "$needs" == none && "$granted" == "$team.*" ) ]] || continue
      /usr/libexec/PlistBuddy -c "Print :Platform" "$plist" 2>/dev/null | grep -qx " *$wanted" || continue
      # A development profile, which lists the devices it runs on: an App
      # Store one, which an export leaves in the same store, lists none and
      # names a certificate this keychain does not hold.
      /usr/libexec/PlistBuddy -c "Print :ProvisionedDevices" "$plist" >/dev/null 2>&1 || continue
      if [[ "$needs" == *icloud* ]]; then
        /usr/libexec/PlistBuddy -c "Print :Entitlements:com.apple.developer.icloud-container-identifiers" "$plist" 2>/dev/null \
          | grep -qx " *$CORDIS_CLOUD_CONTAINER" || continue
      fi
      if [[ "$needs" == *autofill* ]]; then
        [[ "$(/usr/libexec/PlistBuddy -c "Print :Entitlements:$AUTOFILL_ENTITLEMENT" "$plist" 2>/dev/null)" == true ]] || continue
      fi
      if [[ "$platform" == ios && ( "$bundle" == "$CORDIS_FILES_ID" || "$bundle" == "$CORDIS_BUNDLE_ID" ) ]]; then
        /usr/libexec/PlistBuddy -c 'Print :Entitlements:com.apple.security.application-groups' "$plist" 2>/dev/null \
          | grep -Fxq "    $CORDIS_IOS_FILES_GROUP" || continue
      fi
      expiry=$(plutil -extract ExpirationDate raw -o - "$plist")
      # ISO 8601 in UTC compares correctly as text.
      [[ "$expiry" > "$now" ]] || continue
      if [[ -z "$best" || "$expiry" > "$best_expiry" ]]; then
        best="$file"
        best_expiry="$expiry"
      fi
    done
  done
  rm -f "$plist"

  if [[ -z "$best" ]]; then
    echo "no $platform profile for $team.$bundle granting $needs;" >&2
    echo "run ./scripts/provision.sh --team $team" >&2
    return 1
  fi
  printf '%s\n' "$best"
}

# signing_identity <profile>
#
# The SHA-1 of a certificate in the login keychain that the profile accepts.
# Matched through the profile rather than by name, because a person can hold
# several "Apple Development" certificates and only the ones the profile
# lists will produce a signature the device installs.
signing_identity() {
  local profile="$1" plist identities index=0 cert hash
  plist=$(mktemp)
  security cms -D -i "$profile" >"$plist"
  identities=$(security find-identity -v -p codesigning | awk '{print $2}')
  while cert=$(plutil -extract "DeveloperCertificates.$index" raw -o - "$plist" 2>/dev/null); do
    hash=$(printf '%s' "$cert" | base64 -D | shasum -a 1 | cut -c1-40 | tr '[:lower:]' '[:upper:]')
    if grep -qx "$hash" <<<"$identities"; then
      rm -f "$plist"
      printf '%s\n' "$hash"
      return 0
    fi
    index=$((index + 1))
  done
  rm -f "$plist"
  echo "no certificate in the keychain matches $profile" >&2
  return 1
}

# connected_device <name-or-identifier> <identifier|udid>
#
# A connected iPhone or iPad, found by any name devicectl knows it by.
# `identifier` is what devicectl installs to; `udid` is what xcodebuild's
# `-destination id=` and Apple's device list want.
connected_device() {
  local wanted="$1" field="$2" listing index=0 name identifier udid
  listing=$(mktemp)
  xcrun devicectl list devices --json-output "$listing" >/dev/null
  while name=$(plutil -extract "result.devices.$index.deviceProperties.name" raw -o - "$listing" 2>/dev/null); do
    identifier=$(plutil -extract "result.devices.$index.identifier" raw -o - "$listing")
    udid=$(plutil -extract "result.devices.$index.hardwareProperties.udid" raw -o - "$listing" 2>/dev/null || true)
    if [[ "$wanted" == "$name" || "$wanted" == "$identifier" || "$wanted" == "$udid" ]]; then
      rm -f "$listing"
      if [[ "$field" == udid ]]; then printf '%s\n' "$udid"; else printf '%s\n' "$identifier"; fi
      return 0
    fi
    index=$((index + 1))
  done
  rm -f "$listing"
  echo "no connected device named or identified '$wanted' (xcrun devicectl list devices)" >&2
  return 1
}

# mac_sandbox_entitlements <app group>
#
# The App Sandbox of the Mac App Store build (`build-app.sh --sandbox`),
# team-signed or ad hoc alike (Decisions/0038): out to the
# network as a client (SSH, SFTP, iCloud) and as a server (Handoff's port
# 2223); the person's own ~/.ssh and download folder only once they have
# chosen them in an open panel, kept as app-scoped bookmarks; ~/Downloads,
# where a download lands unless they chose elsewhere; and an app group,
# whose name is the only one a sandboxed app may register a Mach port
# under — the port a second launch hands its link to (mac_instance.rs).
mac_sandbox_entitlements() {
  cat <<PLIST
    <key>com.apple.security.application-groups</key><array><string>$1</string></array>
    <key>com.apple.security.app-sandbox</key><true/>
    <key>com.apple.security.network.client</key><true/>
    <key>com.apple.security.network.server</key><true/>
    <key>com.apple.security.files.user-selected.read-write</key><true/>
    <key>com.apple.security.files.bookmarks.app-scope</key><true/>
    <key>com.apple.security.files.downloads.read-write</key><true/>
PLIST
}

# mac_direct_entitlements <app group>
#
# The Mac app installed from a disk image or by install-app.sh: no sandbox,
# so its shell is the person's own, with their tools (Decisions/0041). What
# a program in that shell asks the system for, the system asks of Cordis,
# which started it: the microphone (a CLI's voice mode) and Apple Events
# (`osascript`), each refused under the hardened runtime without these.
# The group names the Mach port, as in the sandbox.
mac_direct_entitlements() {
  cat <<PLIST
    <key>com.apple.security.application-groups</key><array><string>$1</string></array>
    <key>com.apple.security.device.audio-input</key><true/>
    <key>com.apple.security.automation.apple-events</key><true/>
PLIST
}

# mac_helper_entitlements <output>
#
# An executable the Mac app starts, inside the app's sandbox: a sandboxed
# child must be signed to inherit it, with nothing else beside.
mac_helper_entitlements() {
  cat > "$1" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>com.apple.security.app-sandbox</key><true/>
    <key>com.apple.security.inherit</key><true/>
</dict>
</plist>
PLIST
}

# signing_entitlements <macos|macos-direct|ios> <team> <output> [autofill]
#
# What Xcode would sign a development build with, and no more. The CloudKit
# environment is left to the profile, which makes a development build talk to
# the development database — the one that accepts a schema as records arrive.
# `autofill` when the bundle carries the credential provider extension. An
# App Store export re-signs it for distribution: the production database and
# no get-task-allow (scripts/archive.sh).
signing_entitlements() {
  local platform="$1" team="$2" output="$3" autofill="" application debug sandbox=""
  [[ "${4:-}" != autofill ]] || autofill="<key>$AUTOFILL_ENTITLEMENT</key><true/>"
  case "$platform" in
    macos)
      application="com.apple.application-identifier"; debug="com.apple.security.get-task-allow"
      sandbox=$(mac_sandbox_entitlements "$team.$CORDIS_BUNDLE_ID")
      ;;
    macos-direct)
      application="com.apple.application-identifier"; debug="com.apple.security.get-task-allow"
      sandbox=$(mac_direct_entitlements "$team.$CORDIS_BUNDLE_ID")
      ;;
    ios)
      application="application-identifier"; debug="get-task-allow"
      sandbox="<key>com.apple.security.application-groups</key><array><string>$CORDIS_IOS_FILES_GROUP</string></array>"
      ;;
    *) echo "unknown platform: $platform" >&2; return 2 ;;
  esac
  cat >"$output" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>$application</key><string>$team.$CORDIS_BUNDLE_ID</string>
    <key>com.apple.developer.team-identifier</key><string>$team</string>
    <key>com.apple.developer.icloud-container-identifiers</key>
    <array><string>$CORDIS_CLOUD_CONTAINER</string></array>
    <key>com.apple.developer.icloud-services</key>
    <array><string>CloudKit</string></array>
    <key>com.apple.developer.ubiquity-kvstore-identifier</key><string>$team.$CORDIS_BUNDLE_ID</string>
    $autofill
$sandbox
    <key>$debug</key><true/>
</dict>
</plist>
PLIST
}
