# InterMux for Android

The Android app routes the apps you choose through the network you choose: Wi-Fi, mobile data, a SIM or Ethernet. What it does for users is described in the [main README](../README.md#android). This file is about the source: building, testing, permissions and privacy.

Minimum: Android 10 (API 29). Release builds are for arm64-v8a. Debug builds also contain x86_64, for the emulator.

## How it works

The app is an Android `VpnService`. Its allow list holds the routed apps and nothing else, so all other apps never enter the VPN. The engine is written in Go and runs inside the app. It reads the routed apps' packets, asks Android which app opened each connection, and opens the same connection again on the network that app is routed to. There is no VPN server.

When a route's network goes away, the engine refuses that app's connections until the network is back. When the last route is removed, the VPN stops.

## Build

You need:

- Go, the version in [`windows/engine/go.mod`](../windows/engine/go.mod) or newer.
- JDK 21 (what CI uses). The Gradle wrapper downloads Gradle itself.
- The Android SDK with `platforms;android-37.0`, and the NDK. CI uses NDK `29.0.14206865`.
- `ANDROID_HOME` and `ANDROID_NDK_HOME` set to the SDK and NDK folders.

Install gomobile. Its version comes from `go.mod`, so run this inside the engine's folder:

```bash
cd windows/engine
go install golang.org/x/mobile/cmd/gomobile golang.org/x/mobile/cmd/gobind
export PATH="$PATH:$(go env GOPATH)/bin"
cd ../..
```

Build the engine, then the app:

```bash
scripts/build-android-engine.sh      # writes android/app/libs/engine.aar
cd android
./gradlew assembleDebug              # app/build/outputs/apk/debug/app-debug.apk
./gradlew assembleRelease            # app/build/outputs/apk/release/app-release.apk
```

Without `engine.aar` the app still builds. A debug build then runs a fake engine with sample data, which is enough for work on the screens. It routes nothing. `-Pintermux.noEngine=true` does the same when `engine.aar` is there.

The app version comes from `rust/intermux-ui/Cargo.toml`, so all editions share it. `androidBuild` in `app/build.gradle.kts` counts the Android builds of one version.

### Signing

A release build is signed with the key named in `android/signing.properties` (`storeFile`, `storePassword`, `keyAlias`, `keyPassword`). Git ignores that file and the key. Without it, the release APK is signed with the debug key. Android does not install an APK over one that was signed with another key.

## Tests

```bash
cd android && ./gradlew testDebugUnitTest lintDebug    # app: unit tests and lint
cd windows/engine && go test ./...                     # engine
```

`scripts/e2e-android.sh <app-debug.apk>` tests a debug APK on an emulator. It needs `adb`, `jq`, `python3` and an emulator with `adb root` (a `google_apis` image). Use an emulator you can throw away: the script changes its network settings. It checks that InterMux starts, survives dark mode and a rotation, and then routes a real app through mobile data while Wi-Fi is the default network. The kernel's own counters tell which network the app used. It also checks a move, a network that goes away and comes back, and the removal of the route.

CI ([`build_android.yml`](../.github/workflows/build_android.yml)) runs the engine tests, one of them through a real tun device, then the unit tests and lint. It builds both APKs and runs the emulator test on Android 10 and Android 14.

An emulator has one SIM and no USB Ethernet adapter. Test those on a real phone.

## Code layout

```
app/src/main/java/io/github/rishibhati/intermux/
  Core.kt, VpnState.kt   the parts wired together, and whether the VPN is on
  apps/      the list of installed apps
  bridge/    requests between the screens and the engine, reports
  net/       networks and SIMs, as Android reports them
  ui/        the window: plain Android views, in two looks
  vpn/       VPN service, notifications, Quick Settings tile, start after a reboot
  widget/    home-screen widgets and shortcuts
app/src/debug/           fake engine and debug screen (debug builds only)
app/src/engineReal/      used when engine.aar is there
app/src/engineNone/      used when it is not
app/src/test/, testDebug/  unit tests
../windows/engine/mobile/          the engine's interface for gomobile
../windows/engine/internal/droid/  the Android part of the engine
```

The rest of `windows/engine` is shared with Windows, for example the network stack, DNS and speed limits.

## Permissions

| Permission | Why |
|------------|-----|
| `INTERNET` | The engine opens the routed apps' connections. |
| `ACCESS_NETWORK_STATE` | To list the networks and see them come and go. |
| `CHANGE_NETWORK_STATE` | To ask Android to keep a network on while a route uses it, such as mobile data next to Wi-Fi. |
| `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_SPECIAL_USE` | The VPN runs as a foreground service with a notification. |
| `RECEIVE_BOOT_COMPLETED` | To start the engine after a reboot. Routes come back by themselves when **Route saved apps when they start** is on and VPN permission is granted; on phones that restrict background boot starts, enable Android's **Always-on VPN** for InterMux instead. |
| `POST_NOTIFICATIONS` | Optional, Android 13 and newer. Shows the VPN notification with **Stop**, and notices about your routes. Asked for once. |
| `ACCESS_FINE_LOCATION`, `ACCESS_COARSE_LOCATION` | Optional. Android shows the Wi-Fi name only to apps that may use location. InterMux does not read your location. Asked for when you tap **Allow location**. |
| `READ_PHONE_STATE` | Optional. To list the SIMs and their carrier names. Asked for when you tap **Show SIM names**. |

Android also asks once whether InterMux may set up a VPN. The app sees installed apps that have a launcher icon; it does not ask for the permission to list all packages.

## Privacy

There is no account and no analytics. The only traffic that leaves the phone through InterMux is the routed apps' own, with these additions:

- **DNS.** Name lookups go to the network's own DNS servers, or to the ones you set. If the network's own servers do not answer, InterMux tries `1.1.1.1` and `9.9.9.9`. When you set DNS servers yourself, it sends each one a test query.
- **Update check** reads `update.json` on GitHub at most once a day when you open InterMux; turn it off in Settings → Updates.
- **Newsletter** talks to `https://bydel.rishi.website` only to check whether sign-up is open before offering it, to subscribe if you ask, and to check an existing sign-up's status. It is offered from the third opening once a route has worked; **Maybe later** brings it back once, 3 days later at the earliest. InterMux offers it at most twice; after that, or after **Don't ask again** or a sign-up, it no longer asks the server. You can sign up any time in Settings. A beta version signs up for beta and stable news; a stable version signs up for stable news only. Against abuse, the server counts requests per IP address using only a scrambled form of the address for a short time (never with your sign-up), and may ask you to finish a Cloudflare check in your browser. The server keeps which emails were sent to you and whether they arrived; you can unsubscribe in Settings or from any email link.
- **Bug reports** are saved as a file on your device and sent nowhere unless you choose to share one.
- **Check public IP** asks `https://api.ipify.org` for the address it sees, only when you tap it.
- **Open reporting portal** opens a web page in your browser.

Routes, settings, logs and reports stay in the app's private storage and are excluded from Android's backup. **Share report** and **Share log** hand a file to the app you pick. A report contains the logs, the state of your routes and networks, the app and Android version, and the phone model. InterMux first replaces IP and MAC addresses, Wi-Fi and carrier names, the phone's own name, e-mail addresses and tokens with placeholders such as `NETWORK-1`. The apps you route stay in, so look through it before you share it.
