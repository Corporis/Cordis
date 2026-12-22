# Shipping to the App Store

Cordis ships through the App Store on the Mac and the iPhone, as one app
(`Roy-Kid.Cordis`, Universal Purchase; `Decisions/0038`). The Mac app is also
installed from a disk image, without the sandbox (`Decisions/0041`); that one
is in [Developing Cordis](development.md). The scripts build, sign and upload it. What remains is
what only the account holder can do in a browser.

## What the scripts do

```bash
./scripts/cordis.sh --provision --team <TEAMID>            # identifiers, capabilities, development profiles
./scripts/cordis.sh --archive macos --team <TEAMID>        # build/archive/export-macos/Cordis.pkg
./scripts/cordis.sh --archive ios --team <TEAMID>          # build/archive/export-ios/Cordis.ipa
./scripts/cordis.sh --archive ios --upload --team <TEAMID> # straight to App Store Connect
```

- `provision.sh` registers every bundle ID with its capabilities (iCloud
  container and push, AutoFill credential provider, keychain group) on
  both platforms, through the account Xcode is signed into.
- `archive.sh` builds for release with line tables in a dSYM, checks that
  every extension is in the bundle, archives it as Xcode would, and lets
  `xcodebuild -exportArchive -allowProvisioningUpdates` sign it for
  distribution. Automatic signing creates the team's Apple Distribution and
  Mac Installer Distribution certificates and the App Store profiles the
  first time. The export is checked: no `get-task-allow`, the production
  iCloud environment.
- Every bundle carries the version (`Cargo.toml`), a build number (the
  commit count, or `CORDIS_BUILD`), the toolchain keys App Store Connect
  reads (`DT*`), and a privacy manifest
  (`scripts/bundle.sh`). After a successful upload, increase `CORDIS_BUILD`
  for the next build on that platform. A failed upload can reuse its number.

## What only the account holder can do

Once, before the first upload:

1. **Agreements.** App Store Connect ▸ Business: accept the Paid Apps
   agreement if Cordis is ever sold, and fill in tax and banking.
2. **EU trader status.** App Store Connect ▸ Business: the Digital Services
   Act declaration, or the app is not offered in the EU.
3. **The app record.** Apps ▸ New App, with the bundle ID `Roy-Kid.Cordis`
   (provisioning has registered it). Choose both iOS and macOS so the two
   share one record (Universal Purchase). Name, primary language, SKU.
4. **CloudKit production schema.** The schema is `apple/CloudKit/schema.ckdb`:
   every record type and field the Apple services write. Change it with the
   code, and put it in the development environment with a management token
   (CloudKit Console ▸ Settings ▸ Tokens & Keys, saved once with
   `xcrun cktool save-token --type management`):

   ```bash
   xcrun cktool import-schema --team-id <TEAMID> --container-id iCloud.Roy-Kid.Cordis \
     --environment development --file apple/CloudKit/schema.ckdb
   ```

   Then CloudKit Console ▸ `iCloud.Roy-Kid.Cordis` ▸ Schema ▸ Deploy Schema
   Changes to Production; cktool cannot. The App Store build talks to the
   production database, which has only what was deployed. A field never
   leaves production once deployed, nor turns encrypted: a secret is an
   `ENCRYPTED` field from the start.

For each version:

5. **Export compliance.** Cordis says it uses non-exempt encryption (SSH:
   standard algorithms it implements, through aws-lc-rs). App Store
   Connect asks the questions for each build until Apple approves a
   declaration and issues a code. With an approved code, set
   `CORDIS_EXPORT_COMPLIANCE_CODE` when archiving to include it and
   `ITSAppUsesNonExemptEncryption` in the bundle. Cordis uses standard
   algorithms. Standard-algorithm mass-market
   software is self-classified; the US year-end self-classification report
   to BIS is the publisher's to file. Distribution in France needs the
   French declaration. Not legal advice: read Apple's export-compliance
   pages for the current rules.
6. **App Privacy.** Data Not Collected: the host library and secrets live
   in the person's own iCloud and keychain, which are theirs, not ours.
   No analytics, no tracking. A privacy policy URL is still required.
7. **Metadata.** Subtitle, description, keywords, support and privacy
   policy URLs, category Developer Tools, age rating questionnaire,
   price and availability. Screenshots: iPhone 6.9" and Mac (16:10);
   `--snapshot` draws the app without a window.
8. **App Review Information.** Review cannot use Cordis without a server.
   Give them one: a disposable SSH host, its address, a user and a
   password (or attach a key), ideally with tmux installed and a session
   running. Then say, in the notes:
   - the credential provider extension provides no passwords; it is how
     Cordis appears as a destination for a password manager's Credential
     Exchange export, which is where hosts' keys and passwords come from;
   - web plugins are HTML, CSS and JavaScript run in an isolated web view
     through a permissioned capability API; no native code is downloaded
     (guideline 2.5.2, 4.7);
   - on the iPhone, "Keep in Background" is a continued-processing task
     the person starts, for a time they choose, shown as a Live Activity
     with Stop; transfers use the same; no audio, location or VoIP mode;
   - on the Mac, the app asks for the home folder once to read `~/.ssh`,
     which OpenSSH logs in with; it runs no local shell.

## Checking an upload without submitting it

TestFlight: an upload appears under the app's TestFlight tab after
processing. App Store Connect mails the problems its own checks find
(private API use, bundle structure, privacy manifest reasons) within the
hour; read that mail before submitting for review.

## Xcode Cloud

Open `apple/Cordis.xcodeproj`. Its shared schemes `Cordis Mac` and
`Cordis iPhone` archive the app and its native extensions. Each app target
runs the existing host bundler for Cargo, Apple services, icons and resources.
Xcode builds and signs each extension. The cloud post-clone script installs
the Rust toolchain from `rust-toolchain.toml`.

Use the Xcode version in `.xcode-version`. In the Cordis workflow, add an Archive
action for each scheme on its platform and select TestFlight distribution
preparation. Keep tester groups on manual distribution. Set the first cloud
build number above the highest number already uploaded on either platform.

To change targets or schemes, edit `apple/project.yml`, run
`xcodegen generate --spec apple/project.yml`, and commit the regenerated
project and shared schemes together.
