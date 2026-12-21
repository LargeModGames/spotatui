# spotatui mobile

The Expo app for Android and iOS runs the spotatui core in its own process
(`../core`, loaded through the local module `modules/spotatui-core`) and talks
to it over the same loopback protocol as the browser GUI (`gui/src`).

## Choose a look

The app opens in **Glass Deck** by default. Choose **Settings > Look > Terminal**
for a 40-column grid with track tables, a playbar and a tab row. Change the
colors under **Settings > Theme Preset**. New phone installs start with Amber.

<p>
  <img src="../screenshots/terminal-home.png" width="30%" alt="Terminal Home with recently played albums and the playbar">
  <img src="../screenshots/terminal-playlist.png" width="30%" alt="Terminal playlist with Find, Sort and per-track menus">
  <img src="../screenshots/terminal-player.png" width="30%" alt="Terminal player showing cover art, lyrics and playback controls">
</p>

## Music sources

Choose Spotify or YouTube Music at the first launch, or later under
**Settings > Music source**. Search and playback on YouTube Music work with no
account. **Sign in with Google** adds the library of an account: the module opens
Google's page in the web view of the phone, with that web view's own user agent
and an empty cookie store, and hands the cookies to the core in native code
(`signInToYouTubeMusic`). They never reach JavaScript. Google can refuse a sign-in
in a web view of an app ("This browser or app may not be secure"). The app does
not try to get around that check.

On iOS the cookie store of that page is in memory. Android has one store on the
disk for the whole app, so the module clears it when the page opens and closes.
When Android ended the app behind the page, the next start clears it.

## Build and run on a device

You need the Android SDK and NDK 27.1.12297006, JDK 17, Node, and
`cargo install cargo-ndk` with the `aarch64-linux-android` (and, for the
emulator, `x86_64-linux-android`) Rust targets.

1. Build the core into the module, from `mobile/core`:

   ```sh
   cargo ndk -t arm64-v8a -P 26 -o ../app/modules/spotatui-core/android/src/main/jniLibs build
   ```

   For the emulator, add `-t x86_64`.

2. From `mobile/app`, install the packages and build the development app:

   ```sh
   npm ci
   npx expo run:android --device
   ```

3. Start Metro with `npx expo start --dev-client`. Over adb, run
   `adb reverse tcp:8081 tcp:8081` so the phone reaches it on localhost.

A change in Rust or Kotlin needs steps 1 and 2 again; a change in TypeScript
reloads through Metro.

## iOS (experimental)

The same Expo app builds for iOS on a Mac. The core builds for
`aarch64-apple-ios`, `../core/src/ios.rs` exports its C entry (`spotatui_start`,
`spotatui_sign_in_youtube_music`, `spotatui_cancel_youtube_music_sign_in` and
`spotatui_free`), and the Swift half of `modules/spotatui-core` calls it.
There is no simulator build: the core library has one slice, arm64 devices.

`ios.rs` also gives the playing song, its cover and its position to the lock
screen and Control Center (`MPNowPlayingInfoCenter`), and sends their buttons
and the headphone controls to the core (`MPRemoteCommandCenter`).

The `Mobile iOS` workflow (`.github/workflows/mobile-ios.yml`) builds the app
on macOS without a signature and uploads `spotatui-unsigned.ipa`. Sign and
install that file with your own Apple account, for example with
`xtool install`.

To build on a Mac, build the core as below (no `export` lines are necessary
there), copy `libspotatui_mobile.a` to `modules/spotatui-core/ios/`, and run
`npx expo run:ios --device` from `mobile/app`.

On Linux, the build uses the Darwin SDK that [xtool](https://github.com/xtool-org/xtool)
installs. From `mobile/core`, after `rustup target add aarch64-apple-ios`:

```sh
export SDKROOT=~/.swiftpm/swift-sdks/darwin.artifactbundle/Developer/Platforms/iPhoneOS.platform/Developer/SDKs/iPhoneOS.sdk
export IPHONEOS_DEPLOYMENT_TARGET=17.0
export CC_aarch64_apple_ios=clang CXX_aarch64_apple_ios=clang++ AR_aarch64_apple_ios=llvm-ar
export CFLAGS_aarch64_apple_ios="--target=arm64-apple-ios17.0 -isysroot $SDKROOT"
export CXXFLAGS_aarch64_apple_ios="$CFLAGS_aarch64_apple_ios"
export BINDGEN_EXTRA_CLANG_ARGS_aarch64_apple_ios="$CFLAGS_aarch64_apple_ios"
export COREAUDIO_SDK_PATH=$SDKROOT
cargo rustc --locked --release --target aarch64-apple-ios --crate-type staticlib
```

The result is `target/aarch64-apple-ios/release/libspotatui_mobile.a`. An app
that links it calls `spotatui_start` with its Application Support and Caches
folders and connects to the URL it returns. The app needs the `audio` background
mode and an `AVAudioSession` in the `playback` category.

For a local iPhone rebuild on Linux, a prepared xtool 2 project can relink the
Swift app with the release library. The tested setup uses a fresh Hermes
bundle and reuses the compiled splash screen, asset catalog and matching
frameworks from a previous iOS build. Check the linked frameworks and the
Expo scene manifest before signing and installing with `xtool install --usb`.
Changes to storyboards or asset catalogs still need Apple's build tools.
