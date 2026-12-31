include(GNUInstallDirs)

if(APPLE)

install(IMPORTED_RUNTIME_ARTIFACTS hp2_import
    RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}"
)

find_program(HP2_CODESIGN
    NAMES codesign
    REQUIRED
)

set(HP2_MACOS_DIST_DIR "${PROJECT_SOURCE_DIR}/dist/macos-arm64")
set(HP2_MACOS_APP_DIR "${HP2_MACOS_DIST_DIR}/HarryPotter2.app")
set(HP2_MACOS_CONTENTS_DIR "${HP2_MACOS_APP_DIR}/Contents")
set(HP2_MACOS_EXECUTABLE_DIR "${HP2_MACOS_CONTENTS_DIR}/MacOS")
set(HP2_MACOS_EXECUTABLE "${HP2_MACOS_EXECUTABLE_DIR}/HarryPotter2")
set(HP2_MACOS_INFO_PLIST "${HP2_MACOS_CONTENTS_DIR}/Info.plist")
set(HP2_MACOS_RESOURCES_DIR "${HP2_MACOS_CONTENTS_DIR}/Resources")

# Diagnose old unsafe cache values without clearing or accepting any reference.
# The packaging target repeats the check immediately before bundle removal.
if(NOT "${HP2_CPP_ORACLE_APP}" STREQUAL "")
    execute_process(
        COMMAND "${Python3_EXECUTABLE}" -B
            "${PROJECT_SOURCE_DIR}/Build/check_oracle_paths.py"
            --oracle "${HP2_CPP_ORACLE_APP}" --destination "${HP2_MACOS_APP_DIR}"
        RESULT_VARIABLE _hp2_oracle_path_result
        ERROR_VARIABLE _hp2_oracle_path_error
    )
    if(NOT "${_hp2_oracle_path_result}" STREQUAL "0")
        message(WARNING
            "Configured HP2_CPP_ORACLE_APP is unsafe or could not be checked; "
            "the value is preserved and packaging remains blocked. "
            "${_hp2_oracle_path_error}")
    endif()
    unset(_hp2_oracle_path_result)
    unset(_hp2_oracle_path_error)
endif()


file(MAKE_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}/Packaging")
set(HP2_MACOS_CONFIGURED_PLIST
    "${CMAKE_CURRENT_BINARY_DIR}/Packaging/HarryPotter2-Info.plist")
configure_file(
    "${CMAKE_CURRENT_LIST_DIR}/HarryPotter2-Info.plist.in"
    "${HP2_MACOS_CONFIGURED_PLIST}"
    @ONLY
)

# The documented quick-start flow is `cmake --build --preset macos-arm64`, so
# the release bundle belongs to the default target. Sanitizer configurations
# share dist/macos-arm64 and must never silently replace the shipped release
# bundle with an instrumented binary; they package on explicit request only.
if(HP2_ENABLE_ASAN_UBSAN OR HP2_ENABLE_TSAN)
    set(_hp2_bundle_in_all "")
else()
    set(_hp2_bundle_in_all ALL)
endif()

# Always recreate the bundle: stale binaries, signatures, and future runtime
# libraries must never survive a packaging invocation. Assets intentionally
# remain external to the application bundle.
add_custom_target(hp2_macos_app ${_hp2_bundle_in_all}
    COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/check_oracle_paths.py"
        --oracle "${HP2_CPP_ORACLE_APP}" --destination "${HP2_MACOS_APP_DIR}"
    COMMAND "${CMAKE_COMMAND}" -E rm -rf "${HP2_MACOS_APP_DIR}"
    COMMAND "${CMAKE_COMMAND}" -E make_directory
        "${HP2_MACOS_EXECUTABLE_DIR}"
        "${HP2_MACOS_RESOURCES_DIR}"
    COMMAND "${CMAKE_COMMAND}" -E copy
        "$<TARGET_FILE:hp2_game_rust>"
        "${HP2_MACOS_EXECUTABLE}"
    # The importer ships beside the game: without the launcher it is how a new
    # player imports their own copy of the game (the game shows the command).
    COMMAND "${CMAKE_COMMAND}" -E copy
        "$<TARGET_FILE:hp2_import>"
        "${HP2_MACOS_EXECUTABLE_DIR}/hp2_import"
    COMMAND "${CMAKE_COMMAND}" -E copy
        "${HP2_MACOS_CONFIGURED_PLIST}"
        "${HP2_MACOS_INFO_PLIST}"
    COMMAND "${CMAKE_COMMAND}" -E copy_directory
        "${PROJECT_SOURCE_DIR}/ThirdParty/fonts"
        "${HP2_MACOS_RESOURCES_DIR}/fonts"
    COMMAND "${CMAKE_COMMAND}" -E make_directory
        "${HP2_MACOS_RESOURCES_DIR}/licenses"
    COMMAND "${CMAKE_COMMAND}" -E copy_if_different
        "${PROJECT_SOURCE_DIR}/NOTICE.md"
        "${PROJECT_SOURCE_DIR}/ThirdParty/rust/RUNTIME-LICENSES.txt"
        "${PROJECT_SOURCE_DIR}/crates/hp2-audio/src/sadie_h14_LICENSE.txt"
        "${PROJECT_SOURCE_DIR}/crates/hp2-audio/src/sadie_h14_provenance.txt"
        "${HP2_MACOS_RESOURCES_DIR}/licenses"
    # Original app icon artwork (Build/make_app_icon.py), referenced by CFBundleIconFile.
    COMMAND "${CMAKE_COMMAND}" -E copy
        "${PROJECT_SOURCE_DIR}/Build/macos/AppIcon.icns"
        "${HP2_MACOS_RESOURCES_DIR}/AppIcon.icns"
    COMMAND "${HP2_CODESIGN}"
        --force
        --deep
        --sign -
        --timestamp=none
        "${HP2_MACOS_APP_DIR}"
    DEPENDS
        hp2_game_rust
        hp2_import
    COMMENT "Recreating signed dist/macos-arm64/HarryPotter2.app"
    VERBATIM
)
unset(_hp2_bundle_in_all)

# Distribution disk image.
#
# The release artifact consumed by Homebrew and GitHub Releases. It contains
# exactly the bundle that `hp2_macos_app` produced, so a DMG can never ship a
# different binary than the verified dist/macos-arm64 tree. Retired on every
# invocation: a stale image from an earlier build must never survive.
set(HP2_MACOS_DMG "${HP2_MACOS_DIST_DIR}/HarryPotter2-${PROJECT_VERSION}-macos-arm64.dmg")
set(HP2_DMG_STAGE_DIR "${CMAKE_CURRENT_BINARY_DIR}/Packaging/dmg")

find_program(HP2_HDIUTIL hdiutil)
if(NOT HP2_HDIUTIL)
    message(FATAL_ERROR "hdiutil is required to package the macOS disk image.")
endif()

add_custom_target(hp2_macos_dmg
    COMMAND "${CMAKE_COMMAND}" -E rm -rf "${HP2_DMG_STAGE_DIR}"
    COMMAND "${CMAKE_COMMAND}" -E make_directory
        "${HP2_DMG_STAGE_DIR}"
    COMMAND "${CMAKE_COMMAND}" -E copy_directory
        "${HP2_MACOS_APP_DIR}"
        "${HP2_DMG_STAGE_DIR}/HarryPotter2.app"
    COMMAND "${CMAKE_COMMAND}" -E create_symlink
        "/Applications"
        "${HP2_DMG_STAGE_DIR}/Applications"
    COMMAND "${CMAKE_COMMAND}" -E copy
        "${PROJECT_SOURCE_DIR}/Docs/PLAYING.md"
        "${HP2_DMG_STAGE_DIR}/How to play.txt"
    COMMAND "${HP2_HDIUTIL}" create
        -volname "Harry Potter 2 ${PROJECT_VERSION}"
        -srcfolder "${HP2_DMG_STAGE_DIR}"
        -ov
        -format UDZO
        -quiet
        "${HP2_MACOS_DMG}"
    DEPENDS
        hp2_macos_app
    COMMENT "Creating ${HP2_MACOS_DMG}"
    VERBATIM
)

elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")

# Linux ships the Rust game and the separate importer helper, plus fonts.
install(IMPORTED_RUNTIME_ARTIFACTS hp2_import
    RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}"
    COMPONENT hp2_dist
)


set(HP2_LINUX_DIST_DIR "${PROJECT_SOURCE_DIR}/dist/linux-${HP2_TARGET_ARCH}")

# Keep the distribution component limited to the game and importer.
install(IMPORTED_RUNTIME_ARTIFACTS hp2_game_rust
    RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}"
    COMPONENT hp2_dist
    EXCLUDE_FROM_ALL
)
install(FILES
    "${PROJECT_SOURCE_DIR}/NOTICE.md"
    "${PROJECT_SOURCE_DIR}/ThirdParty/rust/RUNTIME-LICENSES.txt"
    "${PROJECT_SOURCE_DIR}/crates/hp2-audio/src/sadie_h14_LICENSE.txt"
    "${PROJECT_SOURCE_DIR}/crates/hp2-audio/src/sadie_h14_provenance.txt"
    DESTINATION "share/harry-potter-2/licenses"
    COMPONENT hp2_dist
)

# Always recreate the distribution: stale binaries and libraries must never
# survive a build invocation. Assets intentionally remain external to the
# dist tree.
add_custom_target(hp2_linux_dist ALL
    COMMAND "${CMAKE_COMMAND}" -E rm -rf "${HP2_LINUX_DIST_DIR}"
    COMMAND "${CMAKE_COMMAND}"
        --install "${CMAKE_BINARY_DIR}"
        --prefix "${HP2_LINUX_DIST_DIR}"
        --component hp2_dist
    COMMAND "${CMAKE_COMMAND}" -E copy_directory
        "${PROJECT_SOURCE_DIR}/ThirdParty/fonts"
        "${HP2_LINUX_DIST_DIR}/share/harry-potter-2/fonts"
    DEPENDS
        hp2_game_rust
        hp2_import
    COMMENT "Recreating dist/linux-${HP2_TARGET_ARCH}/"
    VERBATIM
)

elseif(WIN32)

# Windows ships the game and the importer side by side with the license
# notices and a README, as one flat folder. The same staged tree becomes the
# ZIP and the per-user installer, so the two can never contain different files.
set(HP2_WINDOWS_PACKAGE "HP2-Windows-${HP2_TARGET_ARCH}")
set(HP2_WINDOWS_DIST_DIR "${PROJECT_SOURCE_DIR}/dist/windows-${HP2_TARGET_ARCH}")
set(HP2_WINDOWS_STAGE_DIR "${HP2_WINDOWS_DIST_DIR}/${HP2_WINDOWS_PACKAGE}")
set(HP2_WINDOWS_ZIP "${HP2_WINDOWS_DIST_DIR}/${HP2_WINDOWS_PACKAGE}.zip")
set(HP2_WINDOWS_INSTALLER "${HP2_WINDOWS_DIST_DIR}/${HP2_WINDOWS_PACKAGE}-Setup.exe")

install(IMPORTED_RUNTIME_ARTIFACTS hp2_game_rust hp2_import
    RUNTIME DESTINATION "."
    COMPONENT hp2_dist
    EXCLUDE_FROM_ALL
)
install(FILES
    "${PROJECT_SOURCE_DIR}/NOTICE.md"
    "${PROJECT_SOURCE_DIR}/ThirdParty/rust/RUNTIME-LICENSES.txt"
    # Windows-only crates (windows-rs, clipboard-win, ...), generated by
    # Build/windows_runtime_licenses.py.
    "${PROJECT_SOURCE_DIR}/ThirdParty/rust/RUNTIME-LICENSES-WINDOWS.txt"
    "${PROJECT_SOURCE_DIR}/crates/hp2-audio/src/sadie_h14_LICENSE.txt"
    "${PROJECT_SOURCE_DIR}/crates/hp2-audio/src/sadie_h14_provenance.txt"
    DESTINATION "licenses"
    COMPONENT hp2_dist
    EXCLUDE_FROM_ALL
)
install(FILES "${PROJECT_SOURCE_DIR}/Build/windows/README.txt"
    DESTINATION "."
    COMPONENT hp2_dist
    EXCLUDE_FROM_ALL
)

# Always recreate the staged package: stale binaries must never survive a
# build invocation. Game data is never part of the package.
add_custom_target(hp2_windows_dist ALL
    COMMAND "${CMAKE_COMMAND}" -E rm -rf "${HP2_WINDOWS_STAGE_DIR}"
    COMMAND "${CMAKE_COMMAND}"
        --install "${CMAKE_BINARY_DIR}"
        --prefix "${HP2_WINDOWS_STAGE_DIR}"
        --component hp2_dist
    DEPENDS
        hp2_game_rust
        hp2_import
    COMMENT "Recreating dist/windows-${HP2_TARGET_ARCH}/${HP2_WINDOWS_PACKAGE}/"
    VERBATIM
)

# The ZIP holds the package files at its root, like the published preview.
add_custom_target(hp2_windows_zip
    COMMAND "${CMAKE_COMMAND}" -E rm -f "${HP2_WINDOWS_ZIP}"
    COMMAND "${CMAKE_COMMAND}" -E tar cf "${HP2_WINDOWS_ZIP}" --format=zip --
        hp2_game_rust.exe hp2_import.exe README.txt licenses
    WORKING_DIRECTORY "${HP2_WINDOWS_STAGE_DIR}"
    DEPENDS hp2_windows_dist
    COMMENT "Creating dist/windows-${HP2_TARGET_ARCH}/${HP2_WINDOWS_PACKAGE}.zip"
    VERBATIM
)

# Inno Setup is a packaging prerequisite, not a build one: configure without
# it, and the installer target fails with an explicit message.
set(_hp2_program_files_x86 "ProgramFiles(x86)")
find_program(HP2_ISCC
    NAMES ISCC iscc
    PATHS
        "$ENV{${_hp2_program_files_x86}}/Inno Setup 6"
        "$ENV{ProgramFiles}/Inno Setup 6"
        "$ENV{LOCALAPPDATA}/Programs/Inno Setup 6"
    DOC "Inno Setup 6 command-line compiler"
)
unset(_hp2_program_files_x86)
if(HP2_ISCC)
    file(TO_NATIVE_PATH "${HP2_WINDOWS_STAGE_DIR}" _hp2_iss_source)
    file(TO_NATIVE_PATH "${HP2_WINDOWS_DIST_DIR}" _hp2_iss_output)
    # The executable embeds the same icon (crates/hp2-game/build.rs), so the setup
    # program, the Start-menu shortcut and the game look alike.
    file(TO_NATIVE_PATH "${PROJECT_SOURCE_DIR}/crates/hp2-game/windows/hp2_game.ico" _hp2_iss_icon)
    add_custom_target(hp2_windows_installer
        COMMAND "${CMAKE_COMMAND}" -E rm -f "${HP2_WINDOWS_INSTALLER}"
        COMMAND "${HP2_ISCC}" /Qp
            "/DAppVersion=${PROJECT_VERSION}"
            "/DArch=${HP2_TARGET_ARCH}"
            "/DPackageDir=${_hp2_iss_source}"
            "/DOutputDir=${_hp2_iss_output}"
            "/DSetupIconFile=${_hp2_iss_icon}"
            "${PROJECT_SOURCE_DIR}/Build/windows/HarryPotter2.iss"
        DEPENDS hp2_windows_dist
        COMMENT "Creating dist/windows-${HP2_TARGET_ARCH}/${HP2_WINDOWS_PACKAGE}-Setup.exe"
        VERBATIM
    )
    unset(_hp2_iss_source)
    unset(_hp2_iss_output)
    unset(_hp2_iss_icon)
else()
    add_custom_target(hp2_windows_installer
        COMMAND "${CMAKE_COMMAND}" -E echo
            "Inno Setup 6 (ISCC.exe) was not found; install it and reconfigure to build the installer."
        COMMAND "${CMAKE_COMMAND}" -E false
        VERBATIM
    )
endif()

add_custom_target(hp2_windows_package DEPENDS hp2_windows_zip hp2_windows_installer)

endif()
