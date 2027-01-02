#!/usr/bin/env bash
# Builds, installs and runs the game in a headless Android emulator (no emulator
# window). See Build/android/README.md.
#
#   Build/android/emu.sh build               cargo cdylib + hand-assembled, debug-signed APK
#   Build/android/emu.sh avd                 create the AVD (HP2_AVD) if it does not exist
#   Build/android/emu.sh boot                start the emulator headless and wait for boot
#   Build/android/emu.sh install             install the APK (boots first)
#   Build/android/emu.sh data                push prepared retail data into the app's storage
#   Build/android/emu.sh launch              launch, log to out/android/logs, take screenshots
#   Build/android/emu.sh logcat              the app's current log (pid-filtered) to stdout
#   Build/android/emu.sh screenshot [NAME]   one screenshot into out/android/screenshots
#   Build/android/emu.sh all                 build, avd, boot, install, data, launch
#   Build/android/emu.sh shutdown            stop the emulator
#
# Environment:
#   ANDROID_HOME         SDK root (default: ~/Library/Android/sdk)
#   HP2_NDK_VERSION      NDK under $ANDROID_HOME/ndk (default: 27.3.13750724, r27d LTS)
#   HP2_BUILD_TOOLS      build-tools version (default: 37.0.0)
#   HP2_PLATFORM         compile platform for aapt2 (default: android-36)
#   HP2_SYSTEM_IMAGE     AVD image (default: system-images;android-36;google_apis;arm64-v8a)
#   HP2_AVD              AVD name (default: hp2-dev)
#   HP2_EMU_GPU          emulator -gpu mode (default: swiftshader_indirect)
#   HP2_EMU_PROFILE      cargo profile (default: release)
#   HP2_EMU_SECONDS      seconds between launch and the last screenshot (default: 90)
#   HP2_EMU_SHOTS        number of screenshots spread over that time (default: 4)
#   HP2_RETAIL_DATA      prepared retail overlay (default: the macOS install,
#                        ~/Library/Application Support/Harry Potter 2/Data/Retail)
#   JAVA_HOME            a real JDK (apksigner, sdkmanager); default: Homebrew openjdk@21
#
# The retail data is never copied into the repository or the APK: it is copied only
# into the app's internal storage on the emulator. Prototype data is refused.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="$ROOT/out/android"
PACKAGE="local.hp2.dev"
ACTIVITY="android.app.NativeActivity"
LIB_NAME="hp2_mobile"
TARGET="aarch64-linux-android"
ABI="arm64-v8a"
MIN_API=28
TARGET_API=36
PROFILE="${HP2_EMU_PROFILE:-release}"
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
NDK_VERSION="${HP2_NDK_VERSION:-27.3.13750724}"
BUILD_TOOLS_VERSION="${HP2_BUILD_TOOLS:-37.0.0}"
PLATFORM="${HP2_PLATFORM:-android-36}"
SYSTEM_IMAGE="${HP2_SYSTEM_IMAGE:-system-images;android-36;google_apis;arm64-v8a}"
AVD="${HP2_AVD:-hp2-dev}"
GPU="${HP2_EMU_GPU:-swiftshader_indirect}"
DEFAULT_DATA="$HOME/Library/Application Support/Harry Potter 2/Data/Retail"
# Where hp2-bootstrap-paths looks on Android: harry-potter-2/Data/Retail under the app's
# external files directory (`AndroidApp::external_data_path`), then under its internal
# one (`internal_data_path`). This script fills the internal one (see cmd_data).
DEVICE_FILES="/sdcard/Android/data/$PACKAGE/files"
INTERNAL_DATA="/data/user/0/$PACKAGE/files/harry-potter-2/Data/Retail"
STAGING="/data/local/tmp/hp2-retail-staging"

if [[ -z "${JAVA_HOME:-}" && -d /opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home ]]; then
    export JAVA_HOME=/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home
fi
[[ -n "${JAVA_HOME:-}" ]] && export PATH="$JAVA_HOME/bin:$PATH"
export ANDROID_HOME="$SDK" ANDROID_SDK_ROOT="$SDK"
ADB="$SDK/platform-tools/adb"
[[ -x "$ADB" ]] || ADB="$(command -v adb || true)"
EMULATOR="$SDK/emulator/emulator"
NDK="$SDK/ndk/$NDK_VERSION"
BUILD_TOOLS="$SDK/build-tools/$BUILD_TOOLS_VERSION"
# The NDK's prebuilt host directory is darwin-x86_64 (a universal binary) on macOS.
NDK_BIN="$NDK/toolchains/llvm/prebuilt/$(uname -s | tr '[:upper:]' '[:lower:]')-x86_64/bin"

die() {
    echo "android-emu: $*" >&2
    exit 1
}

need() {
    local tool="$1" hint="$2"
    [[ -n "$tool" && -x "$tool" ]] || die "missing ${tool:-a tool}. $hint (see Build/android/README.md)"
}

need_java() {
    java -version >/dev/null 2>&1 ||
        die "no Java runtime (the macOS /usr/bin/java stub does not count): brew install openjdk@21, or set JAVA_HOME"
}

need_adb() {
    need "$ADB" "Install platform-tools: sdkmanager --sdk_root=\"$SDK\" platform-tools"
}

need_build_tools() {
    need_java
    need "$NDK_BIN/${TARGET}${MIN_API}-clang" "Install the NDK: sdkmanager --sdk_root=\"$SDK\" \"ndk;$NDK_VERSION\""
    need "$BUILD_TOOLS/aapt2" "Install build-tools: sdkmanager --sdk_root=\"$SDK\" \"build-tools;$BUILD_TOOLS_VERSION\""
    need "$BUILD_TOOLS/zipalign" "Install build-tools $BUILD_TOOLS_VERSION"
    need "$BUILD_TOOLS/apksigner" "Install build-tools $BUILD_TOOLS_VERSION"
    [[ -f "$SDK/platforms/$PLATFORM/android.jar" ]] ||
        die "missing $SDK/platforms/$PLATFORM/android.jar. Install it: sdkmanager --sdk_root=\"$SDK\" \"platforms;$PLATFORM\""
    command -v keytool >/dev/null || die "keytool is missing (part of the JDK)"
    grep -qx "$TARGET" <<<"$(rustup target list --installed 2>/dev/null)" ||
        die "the pinned toolchain lacks $TARGET: rustup target add $TARGET"
}

cmd_build() {
    need_build_tools
    local cargo_dir lib apk_dir unsigned aligned apk needed
    # The NDK clang wrapper links against the API-$MIN_API sysroot; no global cargo config.
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK_BIN/${TARGET}${MIN_API}-clang"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_AR="$NDK_BIN/llvm-ar"
    export CC_aarch64_linux_android="$NDK_BIN/${TARGET}${MIN_API}-clang"
    export CXX_aarch64_linux_android="$NDK_BIN/${TARGET}${MIN_API}-clang++"
    export AR_aarch64_linux_android="$NDK_BIN/llvm-ar"
    export CARGO_INCREMENTAL=0
    mkdir -p "$OUT/obj"
    # Only the cdylib: hp2-mobile's staticlib (iOS) is not needed here.
    if ! (cd "$ROOT" && cargo rustc --locked --profile "$PROFILE" --target "$TARGET" -p hp2-mobile --lib \
        --crate-type cdylib) 2>&1 | tee "$OUT/obj/cargo.log"; then
        die "cargo failed (see $OUT/obj/cargo.log)"
    fi
    cargo_dir="$PROFILE"
    [[ "$PROFILE" == dev ]] && cargo_dir=debug
    lib="$ROOT/target/$TARGET/$cargo_dir/lib$LIB_NAME.so"
    [[ -f "$lib" ]] || die "missing $lib"

    apk_dir="$OUT/apk"
    rm -rf "$apk_dir"
    mkdir -p "$apk_dir/lib/$ABI"
    "$NDK_BIN/llvm-strip" --strip-debug -o "$apk_dir/lib/$ABI/lib$LIB_NAME.so" "$lib"
    needed="$("$NDK_BIN/llvm-readelf" -d "$lib" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | tr '\n' ' ')"
    echo "android-emu: lib$LIB_NAME.so needs: $needed"
    if grep -q 'libc++_shared.so' <<<"$needed"; then
        cp "$NDK/toolchains/llvm/prebuilt/"*/sysroot/usr/lib/$TARGET/libc++_shared.so "$apk_dir/lib/$ABI/"
    fi

    cat >"$OUT/obj/AndroidManifest.xml" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<!-- Generated by Build/android/emu.sh: a code-free NativeActivity app. -->
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="$PACKAGE" android:versionCode="1" android:versionName="0.0.0">
    <uses-sdk android:minSdkVersion="$MIN_API" android:targetSdkVersion="$TARGET_API" />
    <uses-feature android:glEsVersion="0x00030000" android:required="true" />
    <application android:label="HP2 (dev)" android:hasCode="false"
        android:extractNativeLibs="true" android:debuggable="true"
        android:appCategory="game" android:isGame="true">
        <activity android:name="$ACTIVITY" android:exported="true"
            android:screenOrientation="sensorLandscape"
            android:configChanges="orientation|screenSize|screenLayout|keyboard|keyboardHidden|navigation|uiMode|density|smallestScreenSize"
            android:theme="@android:style/Theme.NoTitleBar.Fullscreen"
            android:launchMode="singleTask">
            <meta-data android:name="android.app.lib_name" android:value="$LIB_NAME" />
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
EOF
    unsigned="$OUT/obj/unsigned.apk"
    aligned="$OUT/obj/aligned.apk"
    apk="$OUT/hp2-dev.apk"
    rm -f "$unsigned" "$aligned" "$apk"
    "$BUILD_TOOLS/aapt2" link -o "$unsigned" --manifest "$OUT/obj/AndroidManifest.xml" \
        -I "$SDK/platforms/$PLATFORM/android.jar" --min-sdk-version "$MIN_API" --target-sdk-version "$TARGET_API"
    # Native libraries stored uncompressed (and page-aligned by zipalign -P 16).
    (cd "$apk_dir" && zip -q -0 -r "$unsigned" lib)
    "$BUILD_TOOLS/zipalign" -P 16 -f 4 "$unsigned" "$aligned"
    local keystore="$OUT/debug.keystore"
    if [[ ! -f "$keystore" ]]; then
        # Throwaway development key: never used for anything but this local emulator APK.
        keytool -genkeypair -keystore "$keystore" -storepass android -keypass android \
            -alias hp2dev -keyalg RSA -keysize 2048 -validity 3650 \
            -dname "CN=HP2 local development" >/dev/null 2>&1 || die "keytool failed"
    fi
    "$BUILD_TOOLS/apksigner" sign --ks "$keystore" --ks-pass pass:android --key-pass pass:android \
        --ks-key-alias hp2dev --out "$apk" "$aligned"
    "$BUILD_TOOLS/apksigner" verify "$apk"
    echo "android-emu: built $apk ($(du -h "$apk" | cut -f1))"
}

cmd_avd() {
    need_java
    # The SDK's own cmdline-tools: avdmanager finds system images relative to itself
    # (Homebrew's copy looks in its own prefix and ignores ANDROID_HOME).
    local avdmanager="$SDK/cmdline-tools/latest/bin/avdmanager" sdkmanager
    sdkmanager="$(command -v sdkmanager || true)"
    need "$avdmanager" "Install the command-line tools into the SDK: sdkmanager --sdk_root=\"$SDK\" \"cmdline-tools;latest\""
    need "$EMULATOR" "Install the emulator: sdkmanager --sdk_root=\"$SDK\" emulator"
    if grep -qx "$AVD" <<<"$("$EMULATOR" -list-avds 2>/dev/null)"; then
        echo "android-emu: AVD $AVD exists"
        return
    fi
    [[ -d "$SDK/${SYSTEM_IMAGE//;//}" ]] ||
        die "missing system image. Install it: ${sdkmanager:-sdkmanager} --sdk_root=\"$SDK\" \"$SYSTEM_IMAGE\""
    echo no | "$avdmanager" create avd -n "$AVD" -k "$SYSTEM_IMAGE" -d pixel_6 --force >/dev/null
    # Enough memory for the game and storage for the ~455 MB data set plus saves.
    local config="$HOME/.android/avd/$AVD.avd/config.ini"
    if [[ -f "$config" ]]; then
        sed -i '' -e '/^hw.ramSize=/d' -e '/^disk.dataPartition.size=/d' -e '/^hw.keyboard=/d' "$config"
        printf 'hw.ramSize=4096\ndisk.dataPartition.size=6G\nhw.keyboard=yes\n' >>"$config"
    fi
    echo "android-emu: created AVD $AVD ($SYSTEM_IMAGE)"
}

running_serial() {
    "$ADB" devices 2>/dev/null | awk '/^emulator-[0-9]+\tdevice$/ {print $1; exit}'
}

cmd_boot() {
    need_adb
    need "$EMULATOR" "Install the emulator: sdkmanager --sdk_root=\"$SDK\" emulator"
    local serial
    serial="$(running_serial)"
    if [[ -z "$serial" ]]; then
        mkdir -p "$OUT/logs"
        # Headless: never a window on the desktop.
        nohup "$EMULATOR" -avd "$AVD" -no-window -no-audio -no-boot-anim -no-snapshot \
            -gpu "$GPU" >"$OUT/logs/emulator.log" 2>&1 &
        echo "android-emu: started the emulator (gpu $GPU, log $OUT/logs/emulator.log)"
        "$ADB" wait-for-device
    fi
    local i
    for ((i = 0; i < 300; i++)); do
        [[ "$("$ADB" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] && break
        sleep 2
    done
    [[ "$("$ADB" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == 1 ]] ||
        die "the emulator did not finish booting (see $OUT/logs/emulator.log)"
    # Keep the screen on and unlocked for screenshots.
    "$ADB" shell svc power stayon true >/dev/null 2>&1 || true
    "$ADB" shell input keyevent KEYCODE_WAKEUP >/dev/null 2>&1 || true
    "$ADB" shell wm dismiss-keyguard >/dev/null 2>&1 || true
    running_serial
}

cmd_install() {
    [[ -f "$OUT/hp2-dev.apk" ]] || die "build first ($OUT/hp2-dev.apk is missing)"
    cmd_boot >/dev/null
    "$ADB" install -r -t "$OUT/hp2-dev.apk"
    echo "android-emu: installed $PACKAGE"
}

cmd_data() {
    need_adb
    local source="${HP2_RETAIL_DATA:-$DEFAULT_DATA}"
    [[ -f "$source/overlay-manifest.json" && -f "$source/overlay-checksums.txt" ]] ||
        die "no prepared retail overlay at '$source' (needs overlay-manifest.json and
overlay-checksums.txt). Import your retail copy with hp2_import --profile retail-only first."
    grep -q '"retail-only"' "$source/overlay-manifest.json" ||
        die "'$source' is not a retail-only overlay; prototype data is never used"
    case "$(cd "$source" && pwd -P)/" in
        "$(cd "$ROOT" && pwd -P)"/*) die "refusing a data source inside the repository" ;;
    esac
    "$ADB" shell pm path "$PACKAGE" >/dev/null 2>&1 || die "$PACKAGE is not installed (run install first)"
    "$ADB" shell am force-stop "$PACKAGE" >/dev/null 2>&1 || true
    # Directories adb's shell user creates under Android/data/<package> belong to shell and
    # the app cannot read them, so the data goes to the app's internal storage instead:
    # pushed to a staging directory, then copied by the app's own uid (`run-as`, which
    # needs the debuggable development APK). Any earlier shell-made external copy would
    # be found first and fail, so it is removed.
    "$ADB" shell rm -rf "$DEVICE_FILES/harry-potter-2"
    "$ADB" shell rm -rf "$STAGING"
    "$ADB" push "$source" "$STAGING" >/dev/null
    "$ADB" shell run-as "$PACKAGE" sh -c "'rm -rf $INTERNAL_DATA && mkdir -p ${INTERNAL_DATA%/*} && cp -R $STAGING $INTERNAL_DATA'" ||
        die "copying into the app's storage failed (is the installed APK debuggable?)"
    "$ADB" shell rm -rf "$STAGING"
    "$ADB" shell run-as "$PACKAGE" ls "$INTERNAL_DATA/overlay-manifest.json" >/dev/null ||
        die "the copy did not produce $INTERNAL_DATA/overlay-manifest.json"
    echo "android-emu: retail data -> $INTERNAL_DATA"
}

app_pid() {
    "$ADB" shell pidof "$PACKAGE" 2>/dev/null | tr -d '\r' | awk '{print $1}'
}

cmd_logcat() {
    need_adb
    local pid
    pid="$(app_pid)"
    if [[ -n "$pid" ]]; then
        "$ADB" logcat -d --pid="$pid"
    else
        # The process is gone: its lines plus crash reports from the whole buffer.
        "$ADB" logcat -d -s hp2:V RustStdoutStderr:V DEBUG:V AndroidRuntime:E ActivityManager:I libc:F
    fi
}

cmd_screenshot() {
    need_adb
    local name="${1:-shot-$(date +%H%M%S)}"
    mkdir -p "$OUT/screenshots"
    "$ADB" exec-out screencap -p >"$OUT/screenshots/$name.png"
    echo "$OUT/screenshots/$name.png"
}

cmd_launch() {
    need_adb
    local stamp seconds="${HP2_EMU_SECONDS:-90}" shots="${HP2_EMU_SHOTS:-4}" i pid log
    stamp="$(date +%Y%m%d-%H%M%S)"
    mkdir -p "$OUT/logs"
    log="$OUT/logs/$stamp.logcat"
    "$ADB" shell am force-stop "$PACKAGE" >/dev/null 2>&1 || true
    "$ADB" logcat -c
    "$ADB" shell am start -W -n "$PACKAGE/$ACTIVITY"
    # Whole buffer while the app runs: its pid changes if it restarts, and crash dumps
    # come from other processes (tombstoned, ActivityManager).
    "$ADB" logcat -v threadtime >"$log" 2>&1 &
    local logcat_pid=$!
    for ((i = 1; i <= shots; i++)); do
        sleep $((seconds / shots))
        cmd_screenshot "$stamp-$i"
    done
    kill "$logcat_pid" 2>/dev/null || true
    pid="$(app_pid)"
    if [[ -n "$pid" ]]; then
        grep -E "\( *$pid\)| $pid +[0-9]+ " "$log" >"$OUT/logs/$stamp.app.log" || true
        echo "android-emu: still running (pid $pid)"
    else
        echo "android-emu: no longer running"
    fi
    echo "android-emu: log $log"
}

case "${1:-}" in
    build) cmd_build ;;
    avd) cmd_avd ;;
    boot) cmd_avd; cmd_boot ;;
    install) cmd_install ;;
    data) cmd_data ;;
    launch) cmd_launch ;;
    logcat) cmd_logcat ;;
    screenshot) shift; cmd_screenshot "$@" ;;
    all) cmd_build; cmd_avd; cmd_boot; cmd_install; cmd_data; cmd_launch ;;
    shutdown) need_adb; "$ADB" emu kill ;;
    *) sed -n '2,31p' "${BASH_SOURCE[0]}"; exit 2 ;;
esac
