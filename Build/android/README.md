# Android emulator build (development only)

`Build/android/emu.sh` builds the game for `aarch64-linux-android`, assembles a minimal,
debug-signed NativeActivity APK (package `local.hp2.dev`) under `out/android/`
(git-ignored), runs it in a **headless** Android emulator (never a window on the
desktop), copies your prepared retail data into the app's own storage and captures
logcat and screenshots. There is no Gradle project: the APK is a generated
`AndroidManifest.xml` (`android.app.NativeActivity`, `android.app.lib_name=hp2_mobile`,
`hasCode="false"`, landscape) linked by `aapt2`, the `libhp2_mobile.so` cdylib from
`crates/hp2-mobile` stored uncompressed under `lib/arm64-v8a/`, `zipalign -P 16` and
`apksigner` with a throwaway key generated in `out/android/debug.keystore`.
The library needs only system libraries (`libandroid`, `libaaudio`, `liblog`, `libdl`,
`libm`, `libc`); the script adds the NDK's `libc++_shared.so` only if `llvm-readelf -d`
ever lists it.

## Requirements (macOS, Apple Silicon)

No sudo is needed; everything lives in Homebrew and `~/Library/Android/sdk`.

```sh
brew install openjdk@21                      # a real JDK (the /usr/bin/java stub is not one)
brew install --cask android-commandlinetools android-platform-tools
export JAVA_HOME=/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home
SDK=~/Library/Android/sdk
yes | sdkmanager --sdk_root=$SDK --licenses
sdkmanager --sdk_root=$SDK "cmdline-tools;latest" "platform-tools" "emulator" \
    "ndk;27.3.13750724" "build-tools;37.0.0" "platforms;android-36" \
    "system-images;android-36;google_apis;arm64-v8a"
rustup target add aarch64-linux-android     # for the pinned toolchain
```

Versions used for the first run (2027-01-02): OpenJDK 21.0.13.1 (Homebrew), cmdline-tools
17093898 (sdkmanager is now a shim for the Android CLI 1.1), platform-tools 37.0.3,
emulator 37.3.10, NDK r27d 27.3.13750724 (LTS), build-tools 37.0.0, platform android-36
r02, system image android-36 Google APIs arm64-v8a r07. The script defaults to these and
stops with the install command when one is missing (`HP2_NDK_VERSION`,
`HP2_BUILD_TOOLS`, `HP2_PLATFORM`, `HP2_SYSTEM_IMAGE` override them). `avdmanager` must be
the SDK's own `cmdline-tools/latest` copy: Homebrew's looks for system images in its own
prefix.

A prepared **retail-only** overlay (`hp2_import --profile retail-only`) is required, by
default the macOS install at `~/Library/Application Support/Harry Potter 2/Data/Retail`
(`HP2_RETAIL_DATA` overrides it). Prototype data and sources inside the repository are
refused, and data never goes into the repository or the APK.

## Run

```sh
Build/android/emu.sh all          # build, avd, boot, install, data, launch (90 s, 4 screenshots)
Build/android/emu.sh launch       # again, with a fresh logcat
Build/android/emu.sh logcat       # the running app's log (or crash lines once it is gone)
Build/android/emu.sh screenshot menu
Build/android/emu.sh shutdown
```

- Cargo links with the NDK's `aarch64-linux-android28-clang` through
  `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER`/`_AR` and `CC_`/`CXX_`/`AR_aarch64_linux_android`,
  set only inside the script (no `.cargo/config` entry, no cargo-ndk). Minimum API 28,
  target API 36. `HP2_EMU_PROFILE=dev` builds the debug profile.
- The emulator always runs with `-no-window -no-audio -no-boot-anim -no-snapshot`.
  `HP2_EMU_GPU` picks `-gpu`: the default `swiftshader_indirect` (Vulkan 1.3 and GLES 3.1
  on SwiftShader, on the CPU) is the reliable choice; `host` (the Mac's GPU through the
  emulator's Vulkan/ANGLE, "Apple M1 Max") also renders the menu, but on the first launch
  after a cold boot the activity's window did not appear within 30 s.
- The game's stdout and stderr go to logcat under the tag `hp2`; `launch` stores the
  whole buffer in `out/android/logs/<time>.logcat` (and the app's own lines in
  `<time>.app.log` while it still runs) and screenshots in
  `out/android/screenshots/<time>-<n>.png`. The engine log is in the app's storage:
  `adb exec-out run-as local.hp2.dev cat files/harry-potter-2/User/HarryPotter2.log`
  (UTF-16). The crash reporter writes `files/crash-report.json` (the working directory)
  and its `HP2_CRASH` line to logcat.
- Renderer backend: `Backend=Gl` under `[WgpuDrv.WgpuRenderDevice]` in the app's
  `files/harry-potter-2/User/HP.ini` forces the GLES path; the default (`Auto`) picks
  Vulkan.

## Where the game looks on Android

`android_main` passes `AndroidApp::internal_data_path()` and `external_data_path()` to
`hp2_bootstrap_paths::bootstrap_paths::set_android_storage` before boot. The layout is the
Linux one (`harry-potter-2/...`) under those bases:

- data: `<external>/harry-potter-2/Data/Retail` (`/sdcard/Android/data/local.hp2.dev/files/...`,
  where the importer installs), then `<internal>/harry-potter-2/Data/Retail`
  (`/data/user/0/local.hp2.dev/files/...`);
- saves, settings and the engine log: `<internal>/harry-potter-2/User`; `TMPDIR` is
  `<internal>/tmp` and the working directory is `<internal>`.

`emu.sh data` pushes the overlay to a staging directory and copies it into the internal
location with `run-as` (the APK is debuggable): directories that adb's shell user creates
under `Android/data/<package>` belong to the shell user and the app cannot read them.
Without data the game writes the `hp2_import` guidance to logcat and exits 1; Android
has no first-run import dialogs yet.
