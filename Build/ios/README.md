# iOS Simulator build (development only)

`Build/ios/sim.sh` builds the game for the arm64 iOS Simulator, assembles a minimal,
unsigned `HP2.app` (bundle id `local.hp2.dev`) under `out/ios-sim/` (git-ignored),
installs it into a simulator booted headless with `simctl`, copies your prepared retail
data into the app's container and launches it with its log and screenshots captured.
There is no Xcode project: the script compiles a generated `main.c` that calls
`hp2_ios_main()` (exported by `crates/hp2-mobile`) and links it with the static library
and the frameworks rustc reports (`--print native-static-libs`).

## Requirements

- Xcode with an iOS Simulator runtime, selected with
  `sudo xcode-select -s /Applications/Xcode.app/Contents/Developer`. The Command Line
  Tools alone have no iOS SDK and no `simctl`; the script stops and says so.
  Check with `xcrun --sdk iphonesimulator --show-sdk-path` and
  `xcrun simctl list devices available`.
- The pinned toolchain's `aarch64-apple-ios-sim` target (`rustup target add
  aarch64-apple-ios-sim`).
- A prepared **retail-only** overlay (`hp2_import --profile retail-only`), by default the
  macOS install at `~/Library/Application Support/Harry Potter 2/Data/Retail`
  (`HP2_RETAIL_DATA` overrides it). Prototype data is refused, and data is never copied
  into the repository.

## Run

```sh
Build/ios/sim.sh all                     # build, install, data, launch (60 s, 4 screenshots)
SIMCTL_CHILD_HP2_BOOT_TRACE=1 Build/ios/sim.sh launch
Build/ios/sim.sh screenshot menu
Build/ios/sim.sh shutdown
```

- Device: `HP2_SIM_DEVICE` (UDID or name), otherwise the first iPhone of the newest iOS
  runtime. The Simulator app is never opened; look at the screenshots instead.
- Arguments after `launch` reach the game's command line (`std::env::args`), for
  example `TESTTICKS=600`; an app started from the home screen has none.
- Environment variables for the game are passed as `SIMCTL_CHILD_<NAME>`.
- Output: `out/ios-sim/HP2.app`, `out/ios-sim/logs/<time>.{stdout,stderr}`,
  `out/ios-sim/screenshots/<time>-<n>.png`. Crash reports go to
  `~/Library/Logs/DiagnosticReports`.

## Where the game looks on iOS

`hp2-bootstrap-paths` uses the macOS layout inside the sandbox container (`HOME` on iOS):
data in `Library/Application Support/Harry Potter 2/Data/Retail`, saves, settings and the
engine log in `.../Harry Potter 2/User`, crash logs in `.../Harry Potter 2/Logs`.
`Build/ios/sim.sh data` copies the overlay there (an APFS clone, so no extra disk space).
Without data the game prints the `hp2_import` guidance to stderr and exits 1. The iOS
first run has no import dialogs yet.
