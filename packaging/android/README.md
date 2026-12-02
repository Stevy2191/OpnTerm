# OpnTerm for Android

OpnTerm's Android app is a native Kotlin / Jetpack Compose app on top of the same
Rust core as the desktop (SSH, Telnet, the vault, the terminal emulator). It needs
**Android 9 or newer** and runs on phones and tablets (arm64) and the emulator
(x86_64).

## Install

1. On the phone, open the [latest release](https://github.com/Stevy2191/OpnTerm/releases/latest)
   and download `OpnTerm-<version>.apk`.
2. Open it. The first time, Android asks to allow your browser (or file manager) to
   install apps: allow it, go back and tap **Install**.
3. Open OpnTerm, choose a master password and save the recovery key it shows.

### Check an APK

Every OpnTerm APK is signed with the release certificate whose SHA-256 fingerprint is:

```
2B:FA:48:BE:F6:96:2A:8E:59:7F:44:92:54:3C:AD:55:D8:CC:07:97:D6:19:2D:90:EA:73:CE:9F:F0:38:87:72
```

With the Android SDK's `apksigner verify --print-certs OpnTerm-<version>.apk` the
"certificate SHA-256 digest" line shows it (lowercase, without colons). Android itself
refuses an update signed with any other certificate. The release's `SHA256SUMS`
(signed, see [Verify a download](../../docs/INSTALLING.md#verify-a-download)) lists the APK too.

## Updates

Either way works:

- **In the app:** OpnTerm checks GitHub once a day (or ⋮ → **Check for updates**).
  When a new version is out, tap **Update**. The app checks the download against the
  release signature (`SHA256SUMS.minisig`, made with OpnTerm's release key) before
  handing it to Android, which asks you to confirm the install. The first time, Android
  asks to allow OpnTerm to install apps.
- **Obtainium:** in [Obtainium](https://github.com/ImranR98/Obtainium), add the app
  with the URL `https://github.com/Stevy2191/OpnTerm`. It finds the APK on each
  release by itself.

Debug builds (app id `io.github.stevy2191.opnterm.debug`) don't update themselves.

## Android signing key (owner, once)

Android only installs an update signed with the **same key** as the installed app, so
this key must never change. Losing it means everyone has to uninstall and reinstall.

1. Make the keystore (any computer with Java; `keytool` comes with it). Pick a long
   password and remember it:

   ```bash
   keytool -genkeypair -v -keystore opnterm-release.jks -alias opnterm \
     -keyalg RSA -keysize 4096 -validity 36500 -dname "CN=OpnTerm"
   ```

2. Back up `opnterm-release.jks` and its password in your password manager.
3. Add four repository secrets (GitHub → Settings → Secrets and variables → Actions):

   | Secret | Value |
   |---|---|
   | `ANDROID_KEYSTORE_B64` | the keystore as one line of base64: `base64 < opnterm-release.jks \| tr -d '\n'` (macOS: `base64 -i opnterm-release.jks`) |
   | `ANDROID_KEYSTORE_PASSWORD` | the keystore password |
   | `ANDROID_KEY_ALIAS` | `opnterm` |
   | `ANDROID_KEY_PASSWORD` | the key password (the same as the keystore password unless you chose another) |

From the next release on, the Release workflow builds `OpnTerm-<version>.apk`, signs it
and lists it in the signed `SHA256SUMS`. Without the secrets, releases go out without
an APK and the workflow says so.

## Build it yourself

Needs the Android SDK (`ANDROID_HOME`) with NDK 27.2.12479018 (`ANDROID_NDK_HOME`),
JDK 17 or 21, Rust with the `aarch64-linux-android` and `x86_64-linux-android` targets,
and `cargo install cargo-ndk`.

```bash
cd apps/opnterm-android && ./gradlew assembleDebug
```

The Rust core is built by Gradle (`crates/opnterm-mobile/build-android.sh`). For a
signed release build, put `storeFile`, `storePassword`, `keyAlias` and `keyPassword`
in `apps/opnterm-android/keystore.properties` (ignored by git), then
`./gradlew assembleRelease`.
