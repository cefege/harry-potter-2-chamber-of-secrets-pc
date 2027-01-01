# Root of the immutable prototype data tree handed to behavioral tests via
# -datadir/--data-root. Defaults to the build's prototype checkout so test
# runs can be pointed at an alternate data root without editing this file.
set(HP2_TEST_DATA_ROOT "${HP2_UNREAL_ROOT}" CACHE PATH
    "Prototype data root passed to behavioral tests via -datadir/--data-root")
# A packaged Rust product must never become the default native reference.
# CACHE without FORCE preserves existing values for explicit owner review.
set(HP2_CPP_ORACLE_APP "" CACHE PATH
    "Candidate C++ oracle path; not acceptance, native parity is blocked")
# Explicit frozen Rust VM reference, distinct from the independent C++ oracle.
set(HP2_SCRIPT_BASELINE_BIN "" CACHE FILEPATH
    "Immutable pre-port Rust VM executable for script differential qualification")
set(HP2_SCRIPT_CONVERSION_LEDGER "" CACHE FILEPATH
    "Reviewed enriched ledger for the explicitly frozen retail script inventory")
set(HP2_SCRIPT_UNIT_OWNERSHIP "" CACHE FILEPATH
    "Per-declaration Rust ownership/scenario/resume plan for that ledger")
set(HP2_SCRIPT_CLASS_OWNERSHIP "" CACHE FILEPATH
    "Declaring class-family ownership and reconciled wave denominators")
option(HP2_SCRIPT_INVENTORY_FINAL "Reject pending definitions in final script inventory qualification" OFF)
option(HP2_ENABLE_INTERACTIVE_MENU_TESTS
    "Register macOS retail menu tests that need a logged-in desktop" OFF)
set(HP2_RETAIL_TEST_INVENTORY "" CACHE FILEPATH
    "Verified retail file inventory for interactive menu smoke tests")

if(DEFINED ENV{CARGO_HOME} AND NOT "$ENV{CARGO_HOME}" STREQUAL "")
    set(HP2_CARGO_HOME "$ENV{CARGO_HOME}")
elseif(CMAKE_HOST_WIN32)
    # The product build and isolated CTest replay must use the same Cargo home.
    file(TO_CMAKE_PATH "$ENV{USERPROFILE}/.cargo" HP2_CARGO_HOME)
else()
    set(HP2_CARGO_HOME "$ENV{HOME}/.cargo")
endif()

# The Rust workspace builds the shipping products through corrosion: hp2_game_rust,
# hp2_ucc_rust, and the standalone hp2_import importer CLI. Each is imported and
# configured below; the former native (C++) engine target graph is gone.
corrosion_import_crate(MANIFEST_PATH "${PROJECT_SOURCE_DIR}/Cargo.toml"
        CRATES hp2-import)
    corrosion_import_crate(MANIFEST_PATH "${PROJECT_SOURCE_DIR}/Cargo.toml"
        CRATES hp2-ucc hp2-game NO_LINKER_OVERRIDE)
    set_property(TARGET hp2_ucc_rust PROPERTY HP2_NATIVE_FREE_CARGO_MANIFEST
        "${PROJECT_SOURCE_DIR}/crates/hp2-ucc/Cargo.toml")
    set_property(TARGET hp2_game_rust PROPERTY HP2_NATIVE_FREE_CARGO_MANIFEST
        "${PROJECT_SOURCE_DIR}/crates/hp2-game/Cargo.toml")
    set_property(TARGET hp2_import PROPERTY HP2_NATIVE_FREE_CARGO_MANIFEST
        "${PROJECT_SOURCE_DIR}/crates/hp2-import/Cargo.toml")
    hp2_enable_cargo_provenance(hp2_ucc_rust)
    hp2_enable_cargo_provenance(hp2_game_rust)
    hp2_enable_cargo_provenance(hp2_import)
    if(CMAKE_HOST_WIN32)
        foreach(_product IN ITEMS hp2_ucc_rust hp2_game_rust hp2_import)
            corrosion_set_env_vars(${_product} "CARGO_HOME=${HP2_CARGO_HOME}")
        endforeach()
    endif()
    corrosion_set_features(hp2_import FEATURES archive)
    # Corrosion's binary linker does not traverse CMake INTERFACE libraries.
    if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
        set_property(TARGET hp2_import PROPERTY INTERFACE_CORROSION_CARGO_PROFILE
            "$<$<NOT:$<OR:$<CONFIG:Debug>,$<CONFIG:>>>:release-importer>")
        # Pass the actual archives after the Rust objects. GNU ld otherwise
        # scans the -l arguments before it sees the importer's references.
        set(_hp2_import_archives archive_static zlibstatic hp2_bzip2 liblzma)
        add_dependencies(_cargo-build_hp2_import ${_hp2_import_archives})
        foreach(_archive IN LISTS _hp2_import_archives)
            corrosion_add_target_local_rustflags(hp2_import "-Clink-arg=$<TARGET_FILE:${_archive}>")
        endforeach()
    elseif(WIN32)
        # MSVC's linker resolves archives in any order. bcrypt is the system
        # library libarchive's random source needs (HP2Dependencies.cmake).
        corrosion_link_libraries(hp2_import
            archive_static zlibstatic hp2_bzip2 liblzma bcrypt)
        # hp2-game's build.rs writes this into the executable's VERSIONINFO, so the
        # packaged game carries the release version (the installer uses the same
        # PROJECT_VERSION) instead of the Cargo workspace version.
        corrosion_set_env_vars(hp2_game_rust "HP2_PRODUCT_VERSION=${PROJECT_VERSION}")
    else()
        corrosion_link_libraries(hp2_import
            archive_static zlibstatic hp2_bzip2 liblzma)
    endif()
    if(APPLE)
        # Rust window/audio crates link system frameworks, not bundled SDKs.
        corrosion_add_target_local_rustflags(hp2_game_rust
            "-Clink-arg=-mmacosx-version-min=${CMAKE_OSX_DEPLOYMENT_TARGET}")
    endif()

# Build every executable the behavioral test graph can invoke before CTest
# starts, so sanitizer/preset runs never register tests that point at missing
# binaries. Script-backed tests (Python) need no compiled target.
add_custom_target(hp2_verification_binaries
    DEPENDS hp2_import hp2_ucc_rust hp2_game_rust
    COMMENT "Building every executable referenced by the HP2 behavioral test graph"
)

# A test that needs game data is only registered when the configured data root
# actually provides it. Without this guard a fresh clone (no data, by design)
# registers tests that abort on a missing System/Default.ini, so a plain
# `ctest --preset macos-arm64` reports failures no checkout can fix. This is a
# configuration gap, not a skip: the tests exist wherever the data does. See
# Docs/BEHAVIOR_MATRIX.md for the data-profile contract.
set(HP2_TEST_DATA_PRESENT OFF)
if(EXISTS "${HP2_TEST_DATA_ROOT}/System/Default.ini")
    set(HP2_TEST_DATA_PRESENT ON)
endif()
message(STATUS "HP2 test data present at ${HP2_TEST_DATA_ROOT}: ${HP2_TEST_DATA_PRESENT}")

# Give every behavioral test an isolated, deterministic HOME. HP2 derives its
# writable Application Support tree from HOME; immutable package data is
# always selected explicitly with -datadir when runtime bootstrap is needed.
# Each test also owns a stable artifact directory exposed through
# HP2_ARTIFACT_DIR so structured reports, logs, and captures land in one
# predictable place instead of ad-hoc stdout.
function(hp2_add_behavior_test test_name target)
    set(_hp2_test_root "${CMAKE_BINARY_DIR}/Testing/HP2/${test_name}")
    set(_hp2_test_home "${_hp2_test_root}/Home")
    set(_hp2_test_tmp "${_hp2_test_root}/Tmp")
    set(_hp2_test_artifacts "${_hp2_test_root}/Artifacts")
    set(_hp2_test_xdg_config "${_hp2_test_home}/.config")
    set(_hp2_test_xdg_cache "${_hp2_test_home}/.cache")
    set(_hp2_test_xdg_data "${_hp2_test_home}/.local/share")
    file(MAKE_DIRECTORY "${_hp2_test_home}" "${_hp2_test_tmp}" "${_hp2_test_artifacts}"
        "${_hp2_test_xdg_config}" "${_hp2_test_xdg_cache}" "${_hp2_test_xdg_data}")

    if(UNIX)
        # Compiler-cache startup sockets must fit sockaddr_un even when the
        # checkout/artifact path is long. Keep the physical per-test Tmp tree;
        # expose it through a private, short alias rather than disable caching.
        if(NOT IS_DIRECTORY "${HP2_TEST_TMP_ALIAS_ROOT}")
            execute_process(COMMAND mktemp -d /tmp/hp2-tests.XXXXXXXX
                RESULT_VARIABLE _hp2_tmp_status
                OUTPUT_VARIABLE _hp2_tmp_root
                OUTPUT_STRIP_TRAILING_WHITESPACE)
            if(NOT _hp2_tmp_status STREQUAL "0")
                message(FATAL_ERROR "Cannot create private test temporary alias root")
            endif()
            set(HP2_TEST_TMP_ALIAS_ROOT "${_hp2_tmp_root}" CACHE INTERNAL
                "Private short aliases for per-test Unix temporary directories" FORCE)
        endif()
        string(SHA256 _hp2_tmp_id "${_hp2_test_tmp}")
        string(SUBSTRING "${_hp2_tmp_id}" 0 16 _hp2_tmp_id)
        set(_hp2_tmp_alias "${HP2_TEST_TMP_ALIAS_ROOT}/${_hp2_tmp_id}")
        if(NOT IS_SYMLINK "${_hp2_tmp_alias}")
            file(CREATE_LINK "${_hp2_test_tmp}" "${_hp2_tmp_alias}" SYMBOLIC
                RESULT _hp2_tmp_status)
            if(NOT _hp2_tmp_status STREQUAL "0")
                message(FATAL_ERROR "Cannot link test temporary directory: ${_hp2_tmp_status}")
            endif()
        endif()
        set(_hp2_test_tmp "${_hp2_tmp_alias}")
    endif()

    hp2_prepare_cargo_test_command(_hp2_test_command "${target}" ${ARGN})
    add_test(NAME "${test_name}" COMMAND ${_hp2_test_command})
    hp2_test_rustup_home(_hp2_test_rustup_home)
    set(_hp2_test_env
        "RUSTUP_HOME=${_hp2_test_rustup_home}"
        "HOME=${_hp2_test_home}"
        "TMPDIR=${_hp2_test_tmp}"
        # Isolate every XDG base directory too: a real desktop session's
        # $XDG_DATA_HOME would otherwise outrank the redirected $HOME when
        # HP2Paths resolves the writable Application Support tree on Linux,
        # leaking test state into (and reading stale state from) the host.
        "XDG_CONFIG_HOME=${_hp2_test_xdg_config}"
        "XDG_CACHE_HOME=${_hp2_test_xdg_cache}"
        "XDG_DATA_HOME=${_hp2_test_xdg_data}"
        "LC_ALL=C"
        "TZ=UTC"
        "HP2_TEST_NAME=${test_name}"
        "HP2_ARTIFACT_DIR=${_hp2_test_artifacts}"
    )
    if(HP2_ENABLE_ASAN_UBSAN)
        list(APPEND _hp2_test_env
            "HP2_SANITIZER=asan-ubsan"
            # Leak checks stay on; ASan reports land beside the other test
            # artifacts instead of stderr so structured reports stay parseable.
            "ASAN_OPTIONS=detect_leaks=1:log_path=${_hp2_test_artifacts}/asan"
        )
    elseif(HP2_ENABLE_TSAN)
        list(APPEND _hp2_test_env
            "HP2_SANITIZER=tsan"
            "TSAN_OPTIONS=halt_on_error=1"
        )
    endif()
    if(WIN32)
        # Windows resolves the profile, per-user data (%APPDATA% user/saves,
        # %LOCALAPPDATA% imported data) and temporary files from these variables,
        # not HOME/TMPDIR/XDG: point them into the same per-test tree so a test
        # never reads or writes the real profile. PYTHONUTF8=1 matches the UTF-8
        # mode Python already uses under LC_ALL=C on macOS/Linux. TEMP/TMP follow
        # TMPDIR; the AppData layout under Home matches
        # hp2_proc.windows_profile_environment for harness children.
        set(_hp2_test_appdata "${_hp2_test_home}/AppData/Roaming")
        set(_hp2_test_localappdata "${_hp2_test_home}/AppData/Local")
        file(MAKE_DIRECTORY "${_hp2_test_appdata}" "${_hp2_test_localappdata}")
        list(APPEND _hp2_test_env
            "USERPROFILE=${_hp2_test_home}"
            "APPDATA=${_hp2_test_appdata}"
            "LOCALAPPDATA=${_hp2_test_localappdata}"
            "TEMP=${_hp2_test_tmp}"
            "TMP=${_hp2_test_tmp}"
            "PYTHONUTF8=1"
        )
    endif()
    # Every test gets a data-profile label by default. CI selects with
    # `ctest -L data-none`, so a test with no LABELS property is silently
    # omitted from the run a data-less checkout can execute. Deriving the
    # label from the arguments - rather than a hand-maintained name list -
    # keeps a newly registered data-backed test from being dropped because
    # someone forgot a set_tests_properties line elsewhere in this file.
    set(_hp2_default_labels "fast;data-none")
    if(HP2_TEST_DATA_PRESENT)
        foreach(_hp2_arg IN LISTS ARGN)
            if(_hp2_arg MATCHES "HP2_TEST_DATA_ROOT"
               OR _hp2_arg MATCHES "^--?datadir="
               OR _hp2_arg MATCHES "^--?data-root=")
                set(_hp2_default_labels "integration;data-prototype")
                break()
            endif()
        endforeach()
    endif()
    set_tests_properties("${test_name}" PROPERTIES
        WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
        # Deterministic contracts must never hang a verification run; a
        # timeout is a first-class failure with retained artifacts.
        TIMEOUT 900
        ENVIRONMENT "${_hp2_test_env}"
        LABELS "${_hp2_default_labels}"
    )
endfunction()

find_package(Python3 REQUIRED COMPONENTS Interpreter)
    hp2_add_behavior_test(importer_parity "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/ImporterParityTests.py"
        "$<TARGET_FILE:hp2_import>"
        "${PROJECT_SOURCE_DIR}/Build/prepare_retail_data.py"
    )
    set_tests_properties(importer_parity PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(import_cli_contracts "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/ImportCliTests.py"
        "--importer" "$<TARGET_FILE:hp2_import>"
    )
    set_tests_properties(import_cli_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(import_path_process_contracts "${Python3_EXECUTABLE}" -B
        "${PROJECT_SOURCE_DIR}/Tests/ImportPathSafetyTests.py"
        "--importer" "$<TARGET_FILE:hp2_import>"
    )
    set_tests_properties(import_path_process_contracts PROPERTIES LABELS "fast;data-none")



# Deterministic build/observation fingerprint: writes out/<preset>/
# hp2-state.json at configure time (toolchain, capability gates, data
# availability) and offers a refreshable drift check target.
execute_process(
    COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/hp2_state.py"
            "--build-dir" "${CMAKE_BINARY_DIR}"
    RESULT_VARIABLE _hp2_state_result
    ERROR_VARIABLE _hp2_state_err
)
if(NOT _hp2_state_result EQUAL 0)
    message(WARNING "hp2_state failed (${_hp2_state_result}): ${_hp2_state_err}")
endif()

add_custom_target(hp2_state
    COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/hp2_state.py"
            "--build-dir" "${CMAKE_BINARY_DIR}" --check
    WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
    COMMENT "Validating hp2-state.json drift")

find_program(HP2_CARGO_EXECUTABLE cargo REQUIRED)

hp2_add_behavior_test(import_path_safety_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/import_path_safety_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-import
    --lib
    path_safety_
    --
    --test-threads=1
)
set_tests_properties(import_path_safety_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(import_library_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/import_library_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-import
    --lib
    --
    --test-threads=1
)
set_tests_properties(import_library_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(core_config_safety "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_config_safety/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=config_safety_contracts
    --
    --test-threads=1
)

hp2_add_behavior_test(core_owner_paths_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_owner_paths_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=runtime_owner_paths_success
    --test=runtime_owner_paths_five_paths
    --
    --test-threads=1
)
set_tests_properties(core_owner_paths_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(engine_settings_launcher_parity "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_settings_launcher_parity/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=settings_launcher_parity
    --
    --test-threads=1
)

hp2_add_behavior_test(engine_settings_config "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_settings_config/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=settings_config_contracts
    --
    --test-threads=1
)

# These focused tests share the existing settings Cargo cache to avoid another
# full workspace dependency tree. Cargo serializes concurrent writers itself.
set(HP2_STOCK_FPS_TEST_CARGO_DIR "${CMAKE_BINARY_DIR}/Testing/HP2/engine_settings_config/Cargo")
hp2_add_behavior_test(stock_fps_adapter_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib stock_fps_menu::tests -- --test-threads=1
)
set_tests_properties(stock_fps_adapter_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(stock_graphics_menu_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib stock_graphics_menu::tests -- --test-threads=1
)
set_tests_properties(stock_graphics_menu_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(ui_toolkit_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-ui -- --test-threads=1
)
set_tests_properties(ui_toolkit_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(ui_host_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_host::tests -- --test-threads=1
)
set_tests_properties(ui_host_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(ui_mirror_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_mirror:: -- --test-threads=1
)
set_tests_properties(ui_mirror_contracts PROPERTIES LABELS "fast;data-none")

if(HP2_ENABLE_INTERACTIVE_MENU_TESTS)
    if(NOT APPLE OR NOT HP2_TEST_DATA_PRESENT OR NOT EXISTS "${HP2_RETAIL_TEST_INVENTORY}")
        message(FATAL_ERROR "Interactive menu tests require macOS, retail data and HP2_RETAIL_TEST_INVENTORY")
    endif()
    foreach(_hp2_menu_dpi IN ITEMS 0 1)
        set(_hp2_menu_test "retail_native_menu_hidpi_${_hp2_menu_dpi}")
        hp2_add_behavior_test("${_hp2_menu_test}" "${Python3_EXECUTABLE}" -B
            "${PROJECT_SOURCE_DIR}/Tests/RetailNativeMenuSmoke.py"
            --engine-bin "$<TARGET_FILE:hp2_game_rust>"
            --data-root "${HP2_TEST_DATA_ROOT}"
            --inventory "${HP2_RETAIL_TEST_INVENTORY}"
            --artifact-dir "${CMAKE_BINARY_DIR}/Testing/HP2/${_hp2_menu_test}/Artifacts"
            --event-source cocoa --high-dpi "${_hp2_menu_dpi}")
        set_tests_properties("${_hp2_menu_test}" PROPERTIES
            LABELS "integration;data-retail;interactive;renderer;menu"
            RESOURCE_LOCK hp2_gpu RUN_SERIAL TRUE TIMEOUT 240)
    endforeach()
endif()
hp2_add_behavior_test(wgpu_mipmap_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-wgpu --lib mipmaps:: -- --test-threads=1
)
set_tests_properties(wgpu_mipmap_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(game_state_screen_trace_source_contracts "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/GameStateScreenTraceSourceTests.py")
set_tests_properties(game_state_screen_trace_source_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(ui_hud_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::tests -- --test-threads=1
)
set_tests_properties(ui_hud_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(retail_frontend_callback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib retail_frontend::tests
    -- --ignored --test-threads=1
)
set_tests_properties(retail_frontend_callback_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_hud_callback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::tests::retail_slide_hook_uses_canvas_and_releases_to_stock
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_hud_callback_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_fps_callback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib stock_fps_menu::tests::retail_notify_commits_only_the_tracked_checkbox_and_rolls_back_conflicts
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_fps_callback_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_mirror_callback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_mirror::tests::retail_control_input_routes_coordinates_and_releases_stock_handler
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_mirror_callback_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_pages_callback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_pages::tests::retail_input_routes_to_own_page_and_releases_navigation
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_pages_callback_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_enemy_health_callback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::enemy_health::tests::retail_enemy_health_installed_scale_error_and_guard_restoration
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_enemy_health_callback_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_challenge_callback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::challenge_score::tests::retail_points_callback_preserves_partial_effect_and_releases_stock
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_challenge_callback_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_count_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::status_groups::tests::retail_count_saved_font_survives_collecting_callback_until_error_unwinds
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_count_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_vendor_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::vendor::gc_witness::retail_vendor_selected_buttons_and_saved_font_survive_collecting_position_error
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_vendor_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_quid_score_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::quidditch_score::gc_witness::retail_draw_quid_score_saved_font_survives_collecting_scale_error
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_quid_score_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_quid_tally_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::quidditch_score::gc_witness::retail_draw_tally_housepoints_saved_font_survives_collecting_scale_error
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_quid_tally_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_mirror_paint_reentry_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_mirror::paint_reentry_witness::retail_control_click_during_mirrored_text_size_is_delivered_once
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_mirror_paint_reentry_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_pages_paint_reentry_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_pages::paint_reentry_witness::retail_slider_action_injected_during_page_text_size_is_delivered_once
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_pages_paint_reentry_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_group_item_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::status_groups::tests::retail_group_current_item_survives_collecting_position_error
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_group_item_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_ceremony_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::ceremony::gc_witness::retail_ceremony_score_font_survives_collecting_status_query_error
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_ceremony_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_subtitle_receiver_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::cutscene::gc_witness::retail_subtitle_receiver_survives_collecting_height_argument_error
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_subtitle_receiver_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_subtitle_canvas_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::gc_witness::retail_subtitle_saved_canvas_font_survives_indirect_scripted_texture_gc
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_subtitle_canvas_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_warning_canvas_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::popups::popup_lesson_gc_witness::retail_warning_saved_canvas_font_survives_indirect_scripted_texture_gc
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_warning_canvas_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_lesson_canvas_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::popups::popup_lesson_gc_witness::retail_lesson_saved_canvas_font_survives_indirect_scripted_texture_gc
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_lesson_canvas_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_warning_collecting_bitmap_gpu_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib
    ui_hud::popups::popup_lesson_gc_witness::retail_warning_collecting_bitmap_paint_completes_on_gpu
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_warning_collecting_bitmap_gpu_contracts PROPERTIES
    LABELS "integration;data-retail;gpu" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_lesson_collecting_bitmap_gpu_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib
    ui_hud::popups::popup_lesson_gc_witness::retail_lesson_collecting_bitmap_paint_completes_on_gpu
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_lesson_collecting_bitmap_gpu_contracts PROPERTIES
    LABELS "integration;data-retail;gpu" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_selector_canvas_font_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib ui_hud::spell_selector::gc_witness::retail_selector_saved_canvas_font_survives_indirect_scripted_texture_gc
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_selector_canvas_font_gc_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_native_context_result_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test native_context_result_contracts retail_external_native_context_result_widths
    -- --exact --ignored --test-threads=1
)
set_tests_properties(retail_native_context_result_contracts PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE)
# Synthetic actual-Core/Engine Context+native, no device, not a HUD cutover.
# The parent must invoke each exact CTest separately and serially, stopping at
# the first failure. RUN_SERIAL protects only one CTest invocation, not others.
foreach(_hp2_canvas_tile_case IN ITEMS
    canvas_canonical_466_null_texture
    canvas_canonical_466_null_texture_log_error
    canvas_canonical_466_style_none
    canvas_canonical_466_finish_error
    canvas_canonical_466_null_context
    canvas_canonical_466_null_context_strict
    canvas_canonical_468_null_texture
    canvas_canonical_468_null_texture_log_error
    canvas_canonical_468_style_none
    canvas_canonical_468_finish_error
    canvas_canonical_468_null_context
    canvas_canonical_468_null_context_strict
    canvas_canonical_468_zero_x
    canvas_canonical_468_zero_y
)
    hp2_add_behavior_test("${_hp2_canvas_tile_case}" "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib
        "canvas_vm_native::tile_vm_tests::${_hp2_canvas_tile_case}"
        -- --exact --ignored --test-threads=1
    )
    set_tests_properties("${_hp2_canvas_tile_case}" PROPERTIES
        LABELS "integration;data-none" RUN_SERIAL TRUE)
endforeach()
unset(_hp2_canvas_tile_case)
# Selected current-frame Core handoff; synthetic, not production geometry.
foreach(_hp2_canvas_selected_case IN ITEMS
    canvas_selected_466_null_texture
    canvas_selected_466_null_texture_log_error
    canvas_selected_466_style_none
    canvas_selected_466_finish_error
    canvas_selected_466_null_context
    canvas_selected_466_null_context_strict
)
    hp2_add_behavior_test("${_hp2_canvas_selected_case}" "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib
        "canvas_vm_native::tile_vm_tests::selected::${_hp2_canvas_selected_case}"
        -- --exact --ignored --test-threads=1
    )
    set_tests_properties("${_hp2_canvas_selected_case}" PROPERTIES
        LABELS "integration;data-none" RUN_SERIAL TRUE)
endforeach()
unset(_hp2_canvas_selected_case)
# Synthetic Context integer operands; no USize property/retail qualification.
foreach(_hp2_geometry_case IN ITEMS
    canvas_synthetic_geometry_constants
    canvas_synthetic_geometry_constants_null_icon
    canvas_synthetic_geometry_constants_finish_error
)
    hp2_add_behavior_test("${_hp2_geometry_case}" "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib
        "canvas_vm_native::tile_vm_tests::geometry::${_hp2_geometry_case}"
        -- --exact --ignored --test-threads=1
    )
    set_tests_properties("${_hp2_geometry_case}" PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
endforeach()
unset(_hp2_geometry_case)
# Prototype metadata and a real Texture; no retail or draw qualification.
hp2_add_behavior_test(canvas_prototype_usize_geometry "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib
    canvas_vm_native::tile_vm_tests::geometry::real_property::canvas_prototype_usize_geometry
    -- --exact --ignored --test-threads=1 --nocapture
)
set_tests_properties(canvas_prototype_usize_geometry PROPERTIES LABELS "integration;data-prototype" RUN_SERIAL TRUE)
# Fixed IntConstByte health-white-channel comparison; not retail admission.
hp2_add_behavior_test(canvas_white_channels_normal_comparison "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib
    "canvas_vm_native::tile_vm_tests::white_normal::canvas_white_channels_normal_comparison"
    -- --exact --ignored --test-threads=1
)
set_tests_properties(canvas_white_channels_normal_comparison PROPERTIES
    LABELS "integration;data-none" RUN_SERIAL TRUE)
foreach(_hp2_white_null_case IN ITEMS
    canvas_white_channels_all_null_sink
    canvas_white_channels_green_null_output_failure
)
    hp2_add_behavior_test("${_hp2_white_null_case}" "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib
        "canvas_vm_native::tile_vm_tests::white_normal::null_cases::${_hp2_white_null_case}"
        -- --exact --ignored --test-threads=1
    )
    set_tests_properties("${_hp2_white_null_case}" PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
endforeach()
unset(_hp2_white_null_case)
# Closed, fully-writing Function-local hotkey trees; not production admission.
hp2_add_behavior_test(canvas_hotkey_xy_normal_comparison "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib
    "canvas_vm_native::tile_vm_tests::hotkey_normal::hotkey_xy_normal_canonical_selected"
    -- --exact --ignored --test-threads=1
)
set_tests_properties(canvas_hotkey_xy_normal_comparison PROPERTIES
    LABELS "integration;data-none" RUN_SERIAL TRUE)
# Real event allocation witness, independent of mutable Function extent.
hp2_add_behavior_test(canvas_hotkey_scalar_local_witness "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib
    "canvas_vm_native::tile_vm_tests::hotkey_normal::hotkey_scalar_local_allocation_witness"
    -- --exact --ignored --test-threads=1
)
set_tests_properties(canvas_hotkey_scalar_local_witness PROPERTIES
    LABELS "integration;data-none" RUN_SERIAL TRUE)
# This policy is not wired into the HUD yet; do not label it a runtime cutover.
hp2_add_behavior_test(ui_health_policy_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test ui_health_policy -- --test-threads=1
)
set_tests_properties(ui_health_policy_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(stock_input_menu_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib stock_input_menu::tests -- --test-threads=1
)
set_tests_properties(stock_input_menu_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(stock_graphics_settings "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test stock_graphics_settings -- --test-threads=1
)
set_tests_properties(stock_graphics_settings PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(stock_graphics_gpu_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test stock_graphics_gpu -- --test-threads=1)
set_tests_properties(stock_graphics_gpu_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(stock_graphics_gpu_backend_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib stock_graphics_gpu_backend::tests -- --test-threads=1)
set_tests_properties(stock_graphics_gpu_backend_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(live_texture_detail_policy_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib live_texture_detail::policy::tests -- --test-threads=1)
set_tests_properties(live_texture_detail_policy_contracts PROPERTIES LABELS "fast;data-none")
if(HP2_TEST_DATA_PRESENT)
    hp2_add_behavior_test(stock_resolution_lifecycle_vm "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1 "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib stock_resolution_lifecycle::tests -- --test-threads=1)
    set_tests_properties(stock_resolution_lifecycle_vm PROPERTIES LABELS "fast;data-retail" RUN_SERIAL TRUE)
    hp2_add_behavior_test(stock_render_scale_slider_vm "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib stock_render_scale_control::tests::loaded_slider -- --ignored --test-threads=1)
    set_tests_properties(stock_render_scale_slider_vm PROPERTIES LABELS "fast;data-prototype")
    hp2_add_behavior_test(stock_input_owner_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1 "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib input_owner:: -- --test-threads=1)
    set_tests_properties(stock_input_owner_contracts PROPERTIES LABELS "fast;data-retail" RUN_SERIAL TRUE)
    hp2_add_behavior_test(retail_object_detail_vm "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1 "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib engine_exec_owner::object_detail_menu_vm_tests::retail_stock_handler_changes_reflected_player_and_renderer -- --exact --test-threads=1)
    set_tests_properties(retail_object_detail_vm PROPERTIES LABELS "fast;data-retail" RUN_SERIAL TRUE)
endif()

foreach(_hp2_python_contract IN ITEMS
    RetailStockSettingsContracts RetailStockAdvancedGraphicsContracts RetailStockGraphicsPopupContracts
    RetailDisplayModeContracts RetailAdvancedGraphicsFixtureTests RetailModernResolutionFixtureTests)
    hp2_add_behavior_test("${_hp2_python_contract}" "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/${_hp2_python_contract}.py")
    set_tests_properties("${_hp2_python_contract}" PROPERTIES LABELS "fast;data-none")
endforeach()
if(HP2_TEST_DATA_PRESENT)
    hp2_add_behavior_test(StockInputBytecodeTests "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/StockInputBytecodeTests.py")
    set_tests_properties(StockInputBytecodeTests PROPERTIES LABELS "fast;data-prototype")
endif()

# Render-scale checks use Cargo test binaries only; they never rebuild the game.
hp2_add_behavior_test(stock_render_scale_policy "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test=settings_policy_contracts render_scale_accepts_slider_steps_and_legacy_choice -- --test-threads=1
)
hp2_add_behavior_test(stock_render_scale_control "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib stock_render_scale_ -- --test-threads=1
)
# These include ignored tests that create a real GPU device. Serialize them
# with the other GPU behavior tests and reuse the shared Cargo test cache.
hp2_add_behavior_test(live_graphics_wrapper_gpu "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib
    render_device_owner::live_graphics_wrapper_tests -- --include-ignored --test-threads=1
)
set_tests_properties(live_graphics_wrapper_gpu PROPERTIES
    LABELS "integration;data-none;renderer;wgpu" RESOURCE_LOCK hp2_gpu TIMEOUT 600)
hp2_add_behavior_test(stock_render_scale_launcher_parity "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test=settings_launcher_parity -- --test-threads=1
)
hp2_add_behavior_test(perf_harness_contracts "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/PerfHarnessTests.py")
set_tests_properties(perf_harness_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(perf_baseline_tool_contracts "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/PerfBaselineToolTests.py")
set_tests_properties(perf_baseline_tool_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(stock_render_scale_replay_contracts "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/RetailStockRenderScaleContracts.py")
set_tests_properties(stock_render_scale_policy stock_render_scale_control stock_render_scale_launcher_parity stock_render_scale_replay_contracts
    PROPERTIES LABELS "fast;data-none")

# Focused stock resolution contracts. These do not launch the game or require
# SDL display hardware; the opt-in retail replay below covers the live menu.
hp2_add_behavior_test(stock_resolution_popup_callbacks "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib stock_menu_extensions::tests -- --test-threads=1
)
set_tests_properties(stock_resolution_popup_callbacks PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(stock_resolution_menu_policy "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib stock_resolution_menu::tests -- --test-threads=1
)
set_tests_properties(stock_resolution_menu_policy PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(stock_resolution_discovery_policy "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib camera_owner::sdl_display_exec::tests -- --test-threads=1
)
set_tests_properties(stock_resolution_discovery_policy PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(stock_resolution_replay_contracts "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/RetailModernResolutionContracts.py")
set_tests_properties(stock_resolution_replay_contracts PROPERTIES LABELS "fast;data-none")

option(HP2_ENABLE_RETAIL_RESOLUTION_VISUAL "Enable the windowed retail resolution replay and visual-review captures" OFF)
if(HP2_ENABLE_RETAIL_RESOLUTION_VISUAL)
    if(NOT EXISTS "${HP2_TEST_DATA_ROOT}/overlay-manifest.json")
        message(FATAL_ERROR "HP2_ENABLE_RETAIL_RESOLUTION_VISUAL requires a retail overlay manifest")
    endif()
    hp2_add_behavior_test(stock_resolution_retail_visual "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/RetailModernResolutionSmoke.py"
        "--data-root=${HP2_TEST_DATA_ROOT}"
        "--engine-bin=${CMAKE_BINARY_DIR}/hp2_game_rust${CMAKE_EXECUTABLE_SUFFIX}"
        --allow-window)
    set_tests_properties(stock_resolution_retail_visual PROPERTIES LABELS "data-retail;renderer;visual-review" RUN_SERIAL TRUE TIMEOUT 300)
endif()

# Pure trait forwarding only; no reflected object or prototype package is used.
foreach(_hp2_snapshot_host_case IN ITEMS
    snapshot_default_forwards_legacy_and_result_hosts
    locals_snapshot_default_forwards_existing_snapshot_override
)
    hp2_add_behavior_test("core_${_hp2_snapshot_host_case}" "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-core --features=script-reference --test=script_post_call_hook
        "snapshot_host::${_hp2_snapshot_host_case}" -- --exact --test-threads=1
    )
    set_tests_properties("core_${_hp2_snapshot_host_case}" PROPERTIES
        LABELS "integration;data-none" RUN_SERIAL TRUE)
endforeach()
unset(_hp2_snapshot_host_case)

hp2_add_behavior_test(core_script_execution_disabled "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=script_execution_disabled -- --test-threads=1
)
set_tests_properties(core_script_execution_disabled PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)

# The real VM hook fixture copies these prototype packages into the isolated
# artifact root; it does not require or claim verified retail data.
if(EXISTS "${PROJECT_SOURCE_DIR}/HarryPotter2/Unreal/System/Core.u"
   AND EXISTS "${PROJECT_SOURCE_DIR}/HarryPotter2/Unreal/System/Default.ini"
   AND EXISTS "${PROJECT_SOURCE_DIR}/HarryPotter2/Unreal/System/DefUser.ini")
    hp2_add_behavior_test(core_script_post_call_hook "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-core --features=script-reference --test=script_post_call_hook -- --test-threads=1
    )
    set_tests_properties(core_script_post_call_hook PROPERTIES LABELS "fast;data-prototype")
    hp2_add_behavior_test(core_script_argument_snapshot_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-core --features=script-reference --test=script_post_call_hook
        lazy_arguments::stock_and_scoped_lazy_arguments_preserve_reentry_context_and_failure
        -- --exact --test-threads=1
    )
    set_tests_properties(core_script_argument_snapshot_contracts PROPERTIES LABELS "fast;data-prototype")
endif()

# The assignment witness uses only fixture-owned bytecode in the real Core VM.
hp2_add_behavior_test(core_script_let_snapshot_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --features=script-reference --test=script_post_call_hook
    assignment_value::assignment_value_delegation_matches_stock_and_respects_live_destinations
    -- --exact --test-threads=1
)
set_tests_properties(core_script_let_snapshot_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(stock_fps_replay_contracts "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/RetailStockFpsContracts.py"
)
set_tests_properties(stock_fps_replay_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(wgpu_frame_checkpoint_filter "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-wgpu --lib checkpoint_filter -- --test-threads=1
)
set_tests_properties(wgpu_frame_checkpoint_filter PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(engine_settings_policy "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_settings_policy/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=settings_policy_contracts
    --
    --test-threads=1
)

hp2_add_behavior_test(input_binding_foundation "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_binding_foundation/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=binding_foundation
    --test=binding_capture_release
    --test=binding_parser_parity
)
set_tests_properties(input_binding_foundation PROPERTIES LABELS "unit;data-none")

hp2_add_behavior_test(display_fullscreen_mouse "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_fullscreen_mouse/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform --lib fullscreen_mouse_mapping
)
set_tests_properties(display_fullscreen_mouse PROPERTIES LABELS "unit;data-none")

hp2_add_behavior_test(input_binding_analysis "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_binding_foundation/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test=binding_analysis
)
set_tests_properties(input_binding_analysis PROPERTIES LABELS "unit;data-none")

hp2_add_behavior_test(input_binding_alias_guard "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_binding_foundation/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib binding_analysis::tests
)
set_tests_properties(input_binding_alias_guard PROPERTIES LABELS "unit;data-none")

hp2_add_behavior_test(input_binding_runtime "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_binding_foundation/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib input_binding_runtime::tests
    -- --test-threads=1
)
set_tests_properties(input_binding_runtime PROPERTIES LABELS "integration;data-prototype")

hp2_add_behavior_test(input_binding_rebind "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_binding_foundation/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib input_binding_runtime::rebind_tests
    -- --test-threads=1
)
set_tests_properties(input_binding_rebind PROPERTIES LABELS "integration;data-prototype")

hp2_add_behavior_test(input_binding_live_analysis "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_binding_foundation/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib binding_live_analysis::tests
    -- --test-threads=1
)
set_tests_properties(input_binding_live_analysis PROPERTIES LABELS "integration;data-prototype")

hp2_add_behavior_test(input_binding_config "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_binding_foundation/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=binding_config
)
set_tests_properties(input_binding_config PROPERTIES LABELS "unit;data-none")

hp2_add_behavior_test(core_parse_integer "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_parse_integer/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    parse_integer::tests::
    --
    --test-threads=1
)
hp2_add_behavior_test(core_parse_scalar "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_parse_scalar/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    parse_scalar
    --
    --test-threads=1
)
hp2_add_behavior_test(core_parse_guid "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_parse_guid/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    guid
    --
    --test-threads=1
)
hp2_add_behavior_test(core_guid_generation "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_guid_generation/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    guid
    --
    --test-threads=1
)
hp2_add_behavior_test(core_native_path "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_native_path/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    path
    --
    --test-threads=1
)
# Windows path forms (drive and UNC roots, extended-length prefixes). The helpers
# compile for tests on every host, so these run everywhere, not only on Windows.
# A filter that matches nothing must not pass silently.
foreach(_hp2_core_windows_paths
        "core_windows_path_forms|unix_file_manager::windows_path_tests::"
        "core_windows_root_forms|unix_path::windows_root_tests::")
    string(REPLACE "|" ";" _hp2_core_windows_paths "${_hp2_core_windows_paths}")
    list(GET _hp2_core_windows_paths 0 _hp2_core_windows_test)
    list(GET _hp2_core_windows_paths 1 _hp2_core_windows_filter)
    hp2_add_behavior_test(${_hp2_core_windows_test} "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_native_path/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test
        --locked
        --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-core
        --lib
        "${_hp2_core_windows_filter}"
        --
        --test-threads=1
    )
    set_tests_properties(${_hp2_core_windows_test} PROPERTIES
        LABELS "fast;data-none"
        FAIL_REGULAR_EXPRESSION "running 0 tests")
endforeach()
unset(_hp2_core_windows_paths)
unset(_hp2_core_windows_test)
unset(_hp2_core_windows_filter)
hp2_add_behavior_test(core_parse_object "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_parse_object/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    parse_object
    --
    --test-threads=1
)
hp2_add_behavior_test(core_pure_ansi "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_pure_ansi/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    ansi
    --
    --test-threads=1
)
hp2_add_behavior_test(core_trim_spaces "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_trim_spaces/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    ansi
    --
    --test-threads=1
)
hp2_add_behavior_test(core_memswap "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_memswap/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    mem
    --
    --test-threads=1
)
hp2_add_behavior_test(core_crc "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_crc/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    crc
    --
    --test-threads=1
)
hp2_add_behavior_test(core_spc "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_spc/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    spc
    --
    --test-threads=1
)
hp2_add_behavior_test(core_md5 "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_md5/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    md5
    --
    --test-threads=1
)
hp2_add_behavior_test(core_ceil_log_two "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_ceil_log_two/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    math
    --
    --test-threads=1
)
hp2_add_behavior_test(core_app_fext "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_app_fext/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    app_format
    --
    --test-threads=1
)
hp2_add_behavior_test(core_app_path_leaf "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_app_path_leaf/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    app_format
    --
    --test-threads=1
)
hp2_add_behavior_test(command_line_load "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/command_line_load/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    command
    --
    --test-threads=1
)
hp2_add_behavior_test(compact_index "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/compact_index/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    compact_index
    --
    --test-threads=1
)
hp2_add_behavior_test(fstring_archive "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/fstring_archive/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    fstring_archive
    --
    --test-threads=1
)
hp2_add_behavior_test(ftime_archive "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/ftime_archive/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    ftime_archive
    --
    --test-threads=1
)
hp2_add_behavior_test(rng_seed_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rng_seed_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    rng
    --
    --test-threads=1
)

hp2_add_behavior_test(engine_actor_anim "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_actor_anim/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    actor_anim::
)
set_tests_properties(engine_actor_anim PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_inline_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_inline_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    actor_inline_tests::
)
set_tests_properties(actor_inline_contracts PROPERTIES LABELS "fast;data-none")
# These unit tests open a game package before exercising their assertion.
# The data-none run must leave those to their existing data-backed contracts.
# List complete test names so mixed modules still run their synthetic cases.
set(_hp2_engine_data_backed_unit_tests
    actor_physics_owner::tests::hit_wall_delivers_both_packed_arguments_to_the_active_state_override
    actor_physics_owner::tests::startup_rebase_preserves_none_physics_until_base_change_is_requested
    actor_physics_owner::tests::interpolate_end_delivers_manager_and_bool_without_host_tail_padding
    actor_physics_owner::tests::interpolation_manager_virtual_physics_moves_its_real_owner
    audio_core_host::stream::sound_stream_owner_contracts::stock_ogg_stream_decodes_native_relative_and_absolute_names
    binding_live_analysis::tests::ordered_real_aliases_and_hidden_keys_are_included
    binding_live_analysis::tests::real_alias_cycle_and_release_command_are_indeterminate
    binding_live_analysis::tests::snapshot_limits_and_candidate_uncertainty_are_indeterminate
    binding_live_analysis::tests::unknown_live_binding_overrides_previously_found_overlap
    camera_owner::render_host_contracts::exec_macro_nested_order_and_synchronous_output_reentry
    camera_owner::render_host_contracts::exec_macro_error_keeps_prior_effects_and_skips_following_lines
    camera_owner::render_host_contracts::exec_macro_deep_includes_use_constant_native_stack
    camera_owner::render_host_contracts::viewport_exec_uses_its_own_player_even_without_actor_player_backlink
    camera_owner::render_host_contracts::package_loaded_viewport_actor_executes_inherited_console_command
    engine_exec_owner::object_detail_command_tests::retail_menu_mlod_commands_reach_live_renderer_and_reflected_pawn_property
    engine_exec_owner::object_detail_menu_vm_tests::retail_stock_handler_changes_reflected_player_and_renderer
    fractal_owner::tests::canonical_parametric_wave_mip_survives_lazy_reload_generation_and_lock
    fractal_owner::tests::canonical_water_reentry_wet_resample_and_ice_pixels
    game_load_map_owner::progress_contracts::load_failure_progress_copies_only_localized_title_and_error
    game_load_map_owner::game_options_contracts::game_override_survives_unrelated_options_and_preserves_class_validation
    game_load_map_owner::render_host_contracts::game_state_exclusion_matches_single_fstring_substrings
    input_binding_runtime::rebind_tests::alias_overlap_reports_hidden_key_without_editing_anything
    input_binding_runtime::rebind_tests::cycle_or_unknown_command_refuses_rebinding_even_if_overlap_exists
    input_binding_runtime::rebind_tests::existing_destination_command_is_unchanged_or_not_a_self_conflict
    input_binding_runtime::rebind_tests::safe_rebind_preserves_compound_and_hidden_bindings_in_object_and_disk
    input_binding_runtime::rebind_tests::stale_cache_and_external_publish_failure_leave_live_input_unchanged
    input_binding_runtime::tests::failed_publish_preserves_real_object_and_canonical_cache
    input_binding_runtime::tests::live_transaction_preserves_other_bindings_and_persists_in_user_cache
    input_binding_runtime::tests::mismatched_cache_and_case_only_changes_are_rejected
    input_owner::gameplay_tests::prototype_compiled_autojump_and_invert_mouse_save_pawn_config
    input_owner::inversion_tests::package_inversion_handler_repairs_only_persistence_operand
    input_owner::inversion_vm_tests::loaded_stock_page_inversion_ignores_auto_center_checkbox
    input_owner::render_host_contracts::cached_input_scales_only_input_axes_and_survives_eviction_and_reentry
    input_owner::set_binding_tests::stock_key_commands_edit_live_binding_and_user_cache
    input_owner::vm_binding_tests::pawn_vm_console_command_routes_to_viewport_and_persists_binding
    level_move_owner::render_host_contracts::moving_brush_checks_actor_class_not_model_class
    render_device_owner::render_host_contracts::surface_texture_bias_preserves_native_fused_dot_rounding
    render_owner::actor::dynamic::render_host_contracts::bsp_solid_planes_admit_front_chunks_independently_of_occlusion_hints
    render_owner::actor::dynamic::render_host_contracts::high_detail_actor_admission_preserves_the_reflected_high_bit
    render_owner::actor::sprite::render_host_contracts::weapon_attachment_updates_leave_pawn_movement_and_view_unchanged
    render_owner::actor::sprite::render_host_contracts::actor_sprite_hit_scopes_preserve_nested_viewport_ownership
    render_owner::lighting::render_host_contracts::pawn_spotlight_follows_view_rotation_instead_of_actor_rotation
    render_owner::lighting::render_host_contracts::pulsing_actor_glow_consumes_native_viewport_ftime
    replay_owner::render_host_contracts::replay_consumption_reports_decoded_frames_only_after_real_eof
    stock_display_menu::tests::destroyed_viewport_terminates_pending_session_without_claiming_rollback
    stock_resolution_lifecycle::tests::stock_functions_route_from_bytecode_before_their_bodies
)
set(_hp2_engine_unit_profile_args)
foreach(_test IN LISTS _hp2_engine_data_backed_unit_tests)
    list(APPEND _hp2_engine_unit_profile_args --skip "${_test}")
endforeach()
hp2_add_behavior_test(engine_data_none_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_data_none_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib --features=renderer-wgpu
    -- ${_hp2_engine_unit_profile_args}
    --test-threads=1
)
set_tests_properties(engine_data_none_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(engine_world_collision_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_world_collision_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine
    --no-default-features # Physics and animation replays do not install a script catalog.
    --test=actcol_fixtures
    --test=dynbsp_fixtures
    --test=mover_fixtures
    --test=mesh_fixtures
    --test=skeletal_scene
    --test=level_core_replay
    --test=uengine_replay
    --test=actor_unactor
    --
    --test-threads=1
)
set_tests_properties(engine_world_collision_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(engine_skeletal_math_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_skeletal_math_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --no-default-features --test=skeletal_math
    -- --test-threads=1
)
set_tests_properties(engine_skeletal_math_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(audio_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/audio_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    audio_tests::
)
set_tests_properties(audio_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_audio_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_audio_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_audio_contracts
)
set_tests_properties(actor_audio_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_spawn_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_spawn_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_spawn_contracts
)
set_tests_properties(actor_spawn_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_save_game_exists "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_save_game_exists/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    actor::save_game_exists_tests
)
set_tests_properties(actor_save_game_exists PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(save_slot_recovery_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/save_slot_recovery_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    save_slot_recovery::
    -- --test-threads=1
)
set_tests_properties(save_slot_recovery_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(retail_frontend_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/retail_frontend_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    retail_frontend_actions::
    -- --test-threads=1
)
set_tests_properties(retail_frontend_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(save_completion_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/retail_frontend_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib game_save_owner:: -- --test-threads=1
)
set_tests_properties(save_completion_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(load_map_clock_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib game_load_map::tests:: -- --test-threads=1
)
set_tests_properties(load_map_clock_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(load_failure_progress_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib
    game_load_map_owner::progress_contracts:: -- --test-threads=1
)
set_tests_properties(load_failure_progress_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(load_game_options_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib
    game_load_map_owner::game_options_contracts:: -- --test-threads=1
)
set_tests_properties(load_game_options_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(save_notification_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/retail_frontend_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib save_notification:: -- --test-threads=1
)
set_tests_properties(save_notification_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(crash_log_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/crash_log_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform
    --lib
    crash_reporter::log::tests::
    -- --test-threads=1
)
set_tests_properties(crash_log_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_iterator_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_iterator_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_iterator_contracts
)
set_tests_properties(actor_iterator_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_iterator_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_iterator_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_iterator_owner_contracts
)
set_tests_properties(actor_iterator_owner_contracts PROPERTIES LABELS "fast;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(pawn_native_ai_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/pawn_native_ai_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=pawn_native_ai_owner_contracts
)
set_tests_properties(pawn_native_ai_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(pawn_reach_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/pawn_reach_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=pawn_reach_owner_contracts
)
set_tests_properties(pawn_reach_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_audio_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_audio_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_audio_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(actor_audio_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(pawn_path_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/pawn_path_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=pawn_path_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(pawn_path_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(pawn_native_move_fixtures "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/pawn_native_move_fixtures/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=pawn_native_move_fixtures
    --
    --test-threads=1
)
set_tests_properties(pawn_native_move_fixtures PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(pawn_move_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/pawn_move_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=pawn_move_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(pawn_move_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_script_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_script_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_script_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(actor_script_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(console_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/console_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=console_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(console_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(scripted_texture_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/scripted_texture_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=scripted_texture_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(scripted_texture_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_file_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_file_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_file_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(actor_file_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(actor_file_transfer_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_file_transfer_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_file_transfer_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(actor_file_transfer_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(decal_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/decal_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=decal_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(decal_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(stat_log_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/stat_log_vm_native_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=stat_log_vm_native_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(stat_log_vm_native_owner_contracts PROPERTIES LABELS "fast;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(editor_transaction_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/editor_transaction_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=editor_transaction_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(editor_transaction_owner_contracts PROPERTIES LABELS "fast;data-none")
# Runtime crates own their system links; preserve caller flags without SDK archives.
string(ASCII 31 HP2_RUNTIME_RUSTFLAG_SEPARATOR)
set(HP2_RUNTIME_TEST_RUSTFLAGS "$ENV{CARGO_ENCODED_RUSTFLAGS}")
if(HP2_RUNTIME_TEST_RUSTFLAGS STREQUAL "" AND NOT "$ENV{RUSTFLAGS}" STREQUAL "")
    separate_arguments(HP2_RUNTIME_INHERITED_RUSTFLAGS UNIX_COMMAND "$ENV{RUSTFLAGS}")
    list(JOIN HP2_RUNTIME_INHERITED_RUSTFLAGS "${HP2_RUNTIME_RUSTFLAG_SEPARATOR}" HP2_RUNTIME_TEST_RUSTFLAGS)
endif()
if(APPLE)
    if(NOT HP2_RUNTIME_TEST_RUSTFLAGS STREQUAL "")
        string(APPEND HP2_RUNTIME_TEST_RUSTFLAGS "${HP2_RUNTIME_RUSTFLAG_SEPARATOR}")
    endif()
    string(APPEND HP2_RUNTIME_TEST_RUSTFLAGS "-Clink-arg=-mmacosx-version-min=${CMAKE_OSX_DEPLOYMENT_TARGET}")
    hp2_add_behavior_test(actor_screenshot_vm_native_owner_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_screenshot_vm_native_owner_contracts/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test
        --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog
        "--features=native-window,renderer-wgpu"
        --test=actor_screenshot_vm_native_owner_contracts
    )
    set_tests_properties(actor_screenshot_vm_native_owner_contracts PROPERTIES LABELS "runtime;data-none")
    hp2_add_behavior_test(display_fullscreen_gpu "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_fullscreen_gpu/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-wgpu --lib fullscreen_ -- --ignored --test-threads=1
    )
    set_tests_properties(display_fullscreen_gpu PROPERTIES
        LABELS "integration;data-none;renderer;wgpu" RESOURCE_LOCK hp2_gpu TIMEOUT 600)
    hp2_add_behavior_test(game_boot_unwind_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/game_boot_unwind_contracts/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-game --bin=hp2_game_rust
        boot_services::unwind_tests::
        -- --test-threads=1 --nocapture
    )
    set_tests_properties(game_boot_unwind_contracts PROPERTIES
        LABELS "integration;data-none"
    )
    hp2_add_behavior_test(game_first_run_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/game_boot_unwind_contracts/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-game --bin=hp2_game_rust
        first_run::tests::
        -- --test-threads=1
    )
    set_tests_properties(game_first_run_contracts PROPERTIES
        LABELS "fast;data-none"
        RESOURCE_LOCK game_boot_unwind_cargo
    )
    # Reporter lifetime uses the shipping Rust runtime resource owners.
    hp2_add_behavior_test(game_state_reporter_lifecycle_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/game_boot_unwind_contracts/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-game --bin=hp2_game_rust
        reporters::screen_trace_tests::
        -- --test-threads=1 --nocapture
    )
    set_tests_properties(game_state_reporter_lifecycle_contracts PROPERTIES
        LABELS "integration;data-none"
        RESOURCE_LOCK game_boot_unwind_cargo
    )
endif()

if(APPLE OR CMAKE_SYSTEM_NAME STREQUAL "Linux")
    hp2_add_behavior_test(wgpu_background_capture_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/wgpu_background_capture_contracts/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-wgpu --lib
        tests::capture_only_frame_initializes_png_capture_without_a_surface
        -- --exact --ignored)
    set_tests_properties(wgpu_background_capture_contracts PROPERTIES
        LABELS "integration;data-none;renderer;wgpu" RESOURCE_LOCK hp2_gpu TIMEOUT 600)
    hp2_add_behavior_test(verification_audio_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/verification_audio_contracts/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "HP2_DETERMINISTIC_VERIFICATION=1"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-audio --features=native-audio --lib -- --test-threads=1)
    set_tests_properties(verification_audio_contracts PROPERTIES LABELS "runtime;data-none" TIMEOUT 600)
    hp2_add_behavior_test(no_startup_launcher_contracts "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/NoStartupLauncherTests.py"
        "$<TARGET_FILE:hp2_game_rust>"
    )
    set_tests_properties(no_startup_launcher_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(stock_resolution_transaction_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --features=native-window-test-support,renderer-wgpu --lib stock_resolution_transaction::tests -- --test-threads=1)
    set_tests_properties(stock_resolution_transaction_contracts PROPERTIES LABELS "fast;data-none")
    if(HP2_TEST_DATA_PRESENT)
        hp2_add_behavior_test(stock_resolution_lifecycle_vm_native "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
            "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}" "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
            "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-engine --features=compiled-script-catalog --features=native-window-test-support,renderer-wgpu --lib stock_resolution_lifecycle::tests -- --test-threads=1)
        set_tests_properties(stock_resolution_lifecycle_vm_native PROPERTIES LABELS "fast;data-retail" RUN_SERIAL TRUE)
        hp2_add_behavior_test(retail_resolution_callback_contracts "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
            "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
            "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
            "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-engine --features=compiled-script-catalog --features=native-window-test-support,renderer-wgpu
            --test=native_display_transactions -- retail)
        set_tests_properties(retail_resolution_callback_contracts PROPERTIES
            LABELS "integration;data-retail" RUN_SERIAL TRUE)
        hp2_add_behavior_test(display_command_routing "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
            "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
            "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
            "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
            "${HP2_CARGO_EXECUTABLE}" test --locked --offline
            "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-engine --features=compiled-script-catalog --features=native-window-test-support,renderer-wgpu
            --test=native_display_transactions)
        set_tests_properties(display_command_routing PROPERTIES
            LABELS "integration;data-retail;renderer" RUN_SERIAL TRUE TIMEOUT 600)
    endif()
    hp2_add_behavior_test(stock_display_transition_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --features=native-window-test-support,renderer-wgpu --lib stock_display_transition::tests -- --test-threads=1)
    set_tests_properties(stock_display_transition_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(display_options_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --features=native-window-test-support,renderer-wgpu --lib display_options::tests -- --test-threads=1)
    set_tests_properties(display_options_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(platform_live_display_mode_native "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-platform --features=native-window --lib live_display_mode::tests -- --test-threads=1)
    set_tests_properties(platform_live_display_mode_native PROPERTIES LABELS "fast;data-none" TIMEOUT 120)
    hp2_add_behavior_test(game_controller_native_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}" "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-platform --features=native-window --lib
        input_pump::tests -- --test-threads=1)
    set_tests_properties(game_controller_native_contracts PROPERTIES LABELS "integration;data-none" TIMEOUT 120)
    hp2_add_behavior_test(stock_resolution_deferred_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/display_command_routing/Cargo"
        "CARGO_ENCODED_RUSTFLAGS=${HP2_RUNTIME_TEST_RUSTFLAGS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --features=native-window-test-support,renderer-wgpu --lib
        stock_resolution_deferred::tests -- --test-threads=1)
    set_tests_properties(stock_resolution_deferred_contracts PROPERTIES LABELS "fast;data-none")
endif()
# Bounded policy characterization, initially qualified on macOS only.
if(APPLE)
    hp2_add_behavior_test(render_lifecycle_failure_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/render_lifecycle_failure_contracts/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-render --lib
        lifecycle::tests::every_lifecycle_failure_returns_its_error_and_stops_at_that_leaf
        -- --exact --test-threads=1
    )
    set_tests_properties(render_lifecycle_failure_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(render_pre_render_failure_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/render_pre_render_failure_contracts/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-render --lib
        pre_render::tests::every_pre_render_failure_returns_its_error_and_stops_at_that_leaf
        -- --exact --test-threads=1
    )
    set_tests_properties(render_pre_render_failure_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(render_precache_failure_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/render_precache_failure_contracts/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-render --lib
        precache::tests::precache_stops_at_each_failed_query_without_later_callbacks
        -- --exact --test-threads=1
    )
    set_tests_properties(render_precache_failure_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(platform_client_post_edit_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/platform_client_post_edit_contracts/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-platform --lib client_policy::client_post_edit_contracts::
        -- --test-threads=1
    )
    set_tests_properties(platform_client_post_edit_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(platform_viewport_capture_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/platform_viewport_capture_contracts/Cargo"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-platform --lib viewport_policy::viewport_capture_contracts::
        -- --test-threads=1
    )
    set_tests_properties(platform_viewport_capture_contracts PROPERTIES LABELS "fast;data-none")
endif()
hp2_add_behavior_test(core_unix_file_manager "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_unix_file_manager/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    unix_file_manager_owner::tests
    --
    --test-threads=1
)
set_tests_properties(core_unix_file_manager PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(core_runtime_paths_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_runtime_paths_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    native_runtime_init::tests
    --
    --test-threads=1
)
set_tests_properties(core_runtime_paths_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(core_package_file_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_package_file_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    package_file_owner::tests
    --
    --test-threads=1
)
set_tests_properties(core_package_file_owner_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_color_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_color_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_color_contracts
)
set_tests_properties(actor_color_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_file_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_file_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_file_contracts
)
set_tests_properties(actor_file_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(package_map_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/package_map_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=package_map_contracts
)
set_tests_properties(package_map_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(path_scout_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/path_scout_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=path_scout_contracts
)
set_tests_properties(path_scout_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(path_creation_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/path_creation_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=path_creation_contracts
)
set_tests_properties(path_creation_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(path_maintenance_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/path_maintenance_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=path_maintenance_contracts
)
set_tests_properties(path_maintenance_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(path_build_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/path_build_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=path_build_contracts
)
set_tests_properties(path_build_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_lifecycle_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_lifecycle_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=object_lifecycle_contracts
)
set_tests_properties(object_lifecycle_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_gc_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=object_gc_contracts
)
set_tests_properties(object_gc_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_storage_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_storage_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=object_storage_contracts
)
set_tests_properties(object_storage_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(bit_archive_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/bit_archive_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=bits_replay
)
set_tests_properties(bit_archive_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(level_summary_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/level_summary_owner/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=level_summary_owner
    --
    --test-threads=1
)
set_tests_properties(level_summary_owner PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(model_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/model_owner/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=model_owner
    --
    --test-threads=1
)
set_tests_properties(model_owner PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(animation_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/animation_owner/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=animation_owner
    --
    --test-threads=1
)
set_tests_properties(animation_owner PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(spawn_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/spawn_owner/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=spawn_owner
    --
    --test-threads=1
)
set_tests_properties(spawn_owner PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(mesh_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/mesh_owner/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    --manifest-path=${CMAKE_SOURCE_DIR}/Cargo.toml
    --package=hp2-engine --features=compiled-script-catalog
    --test=mesh_owner
    --
    --test-threads=1
)
set_tests_properties(mesh_owner PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(skeletal_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/skeletal_owner/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    --manifest-path=${CMAKE_SOURCE_DIR}/Cargo.toml
    --package=hp2-engine --features=compiled-script-catalog
    --test=skeletal_owner
    --
    --test-threads=1
)
set_tests_properties(skeletal_owner PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(palette_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/palette_owner/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    --manifest-path=${CMAKE_SOURCE_DIR}/Cargo.toml
    --package=hp2-engine --features=compiled-script-catalog
    --test=palette_owner
    --
    --test-threads=1
)
set_tests_properties(palette_owner PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(texture_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/texture_owner/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    --manifest-path=${CMAKE_SOURCE_DIR}/Cargo.toml
    --package=hp2-engine --features=compiled-script-catalog
    --test=texture_owner
    --
    --test-threads=1
)
set_tests_properties(texture_owner PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(engine_bitmap_usize_metadata_contract "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_bitmap_usize_metadata_contract/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=bitmap_usize_metadata_contract
    prototype_engine_bitmap_usize_descriptor_contract
    --
    --exact
    --ignored
    --test-threads=1
    --nocapture
)
set_tests_properties(engine_bitmap_usize_metadata_contract PROPERTIES LABELS "integration;data-prototype" RUN_SERIAL TRUE)
hp2_add_behavior_test(font_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/font_owner_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=font_owner_contracts
)
set_tests_properties(font_owner_contracts PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(sound_owner "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/sound_owner/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    --manifest-path=${CMAKE_SOURCE_DIR}/Cargo.toml
    --package=hp2-engine --features=compiled-script-catalog
    --test=sound_owner
    --
    --test-threads=1
)
set_tests_properties(sound_owner PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(sound_stream_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/sound_stream_owner_contracts/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    --config=profile.test.opt-level=1
    --manifest-path=${CMAKE_SOURCE_DIR}/Cargo.toml
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    sound_stream_owner_contracts
    --
    --test-threads=1
)
set_tests_properties(sound_stream_owner_contracts PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(rust_core_runtime "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    # Full Core.u traverses deeply linked fields; optimize stack slots while retaining test-profile checks.
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=core_runtime
    --
    --test-threads=1
)
set_tests_properties(rust_core_runtime PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(core_gc_script_metadata_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    # Retain the optimized metadata traversal profile; only the input changes.
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=gc_script_metadata_preflight
    -- --test-threads=1 --nocapture
)
set_tests_properties(core_gc_script_metadata_contracts PROPERTIES LABELS "integration;data-retail")
hp2_add_behavior_test(core_script_package_identity "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=script_package_identity -- --test-threads=1
)
set_tests_properties(core_script_package_identity PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_vec_bridge "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=native_script_vec_bridge -- --test-threads=1
)
set_tests_properties(native_script_vec_bridge PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_stale_binding_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib script_runtime::stale_binding_tests::cached_stale_tokens_fail_before_hooks_or_body
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_stale_binding_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_binding_lifetime_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib script_runtime::stale_binding_tests::lifetime_tests::owned_function_teardown_and_slot_reuse_do_not_retain_compiled_body
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_binding_lifetime_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
# G8 S1: frame-free native ABI, precedence, bridge/compiled parity, retail Core GetEnum.
hp2_add_behavior_test(native_script_frame_free_native_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib frame_free_native::tests
    -- --include-ignored --test-threads=1
)
set_tests_properties(native_script_frame_free_native_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(retail_script_no_vm "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --no-default-features --features=retail-no-vm-contract --test retail_script_no_vm
    -- --test-threads=1
)
set_tests_properties(retail_script_no_vm PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
# G8 S1: retail Engine proof natives (optional presence, out copyback) against frozen frame adapters.
hp2_add_behavior_test(native_script_frame_free_engine_native_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test native_script_frame_free_engine_native_contracts
    retail_engine_frame_free_natives_match_their_frame_adapters
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_frame_free_engine_native_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
# G8 S3: Actor/trace/iterator natives from both callers (data-none) plus retail Engine.u declaration conformance.
hp2_add_behavior_test(native_script_frame_free_actor_core_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test native_script_frame_free_actor_contracts
    -- --include-ignored --test-threads=1
)
set_tests_properties(native_script_frame_free_actor_core_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
# G8 S4: retail Engine.u declarations of the animation/pawn-move/pawn-path natives, Sleep/PlayAnim/describeSpec from both callers.
hp2_add_behavior_test(native_script_frame_free_pawn_animation_native_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${HP2_STOCK_FPS_TEST_CARGO_DIR}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--config=profile.test.opt-level=1"
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test s4_retail_pawn_animation_natives
    retail_engine_s4_natives_match_retail_declarations_and_both_callers
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_frame_free_pawn_animation_native_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
# G8 integration: whole-registry reconciliation. Every FUNC_NATIVE declaration of the frozen retail
# Core/Engine/Editor packages binds exactly one frame-free backend except an enumerated allow-list.
# One cargo invocation runs the hp2-core half (direct bindings, 255 descriptors) and the hp2-engine
# half (production EngineOwner, all 11 packages, compiled-caller probe); --no-fail-fast runs both.
hp2_add_behavior_test(native_frame_free_registry_reconciliation "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "HP2_TEST_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --package=hp2-engine --features=hp2-engine/compiled-script-catalog --lib --no-fail-fast
    native_frame_free_registry_reconciliation_
    -- --ignored --test-threads=1
)
set_tests_properties(native_frame_free_registry_reconciliation PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_state_source_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib actor_tick_owner::actor_tick_profile_tests::retail_state_sources_are_admitted_before_latent_poll
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_state_source_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_replication_source_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib actor_tick_owner::actor_tick_profile_tests::retail_replication_class_source_is_admitted_before_evaluation
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_replication_source_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_replication_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib replication_contract_tests::retail_replication_contracts
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_replication_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 600)
hp2_add_behavior_test(native_script_frozen_lifetime_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib script_runtime::stale_binding_tests::frozen_lifetime_tests::frozen_function_retirement_does_not_authorize_recycled_slot
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_frozen_lifetime_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_actor_event_source_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib actor_tick_owner::actor_tick_profile_tests::retail_actor_event_source_precedes_begin_play_gate_and_hook
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_actor_event_source_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_actor_construction_source_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib actor_tick_owner::actor_tick_profile_tests::retail_actor_class_source_precedes_construction_and_postload
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_actor_construction_source_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_rpc_source_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib actor_rpc_owner::profile_tests::retail_rpc_condition_source_rejection_preserves_routing_state
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_rpc_source_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_channel_source_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib demo_owner::actor_channel_profile_tests::retail_channel_rejects_corrupt_condition_owner_before_cache_and_packet
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_channel_source_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_core_object_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib core_script_object_profile_tests::retail_object_vm_and_compiled_match
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_core_object_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_core_commandlet_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib core_script_commandlet_profile_tests::retail_commandlets_match_reference
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_core_commandlet_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_authored_empty_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib authored_empty_profile_tests::retail_authored_empty_vm_and_production_match
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_authored_empty_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 600)
hp2_add_behavior_test(native_script_local_message_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib local_message_profile_tests::retail_local_message_matches_reference
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_local_message_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 600)
set(_hp2_cfg_console retail_console_keyevent_original_cfg)
set(_hp2_cfg_harry_cast retail_harry_cast_original_cfg)
set(_hp2_cfg_quidditch retail_quidditch_tick_original_cfg)
foreach(_hp2_cfg_unit IN ITEMS console harry_cast quidditch)
    set(_hp2_cfg_target "native_script_original_${_hp2_cfg_unit}_cfg_contracts")
    hp2_add_behavior_test(${_hp2_cfg_target} "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        --config=profile.test.opt-level=1
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --lib
        "source_ambiguity_profile_tests::${_hp2_cfg_unit}::${_hp2_cfg_${_hp2_cfg_unit}}"
        -- --exact --ignored --test-threads=1
    )
    set_tests_properties(${_hp2_cfg_target} PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 600)
endforeach()
hp2_add_behavior_test(native_script_state_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml" --package=hp2-engine --features=compiled-script-catalog --lib
    actor_tick_owner::script_state_profile_tests::retail_state_sleep_stop_and_same_state_label_loop
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_state_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 600)
hp2_add_behavior_test(native_script_state_ownership_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml" --package=hp2-core --lib
    script_state -- --test-threads=1
)
set_tests_properties(native_script_state_ownership_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE TIMEOUT 600)
hp2_add_behavior_test(native_script_state_latent_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml" --package=hp2-engine --features=compiled-script-catalog --lib
    latent_poll::tests:: -- --test-threads=1
)
set_tests_properties(native_script_state_latent_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE TIMEOUT 600)
hp2_add_behavior_test(native_script_legacy_save_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml" --package=hp2-engine --features=compiled-script-catalog --lib
    actor_tick_owner::script_state_save_profile_tests::retail_state_legacy_save_contracts
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_legacy_save_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 600)
hp2_add_behavior_test(native_script_state_receiver_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml" --package=hp2-engine --features=compiled-script-catalog --lib
    actor_tick_owner::script_state_save_profile_tests::retail_state_receiver_abi_rejects_before_native_resume
    -- --exact --ignored --test-threads=1
)
set_tests_properties(native_script_state_receiver_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 600)
set(_hp2_script_inventory_flags)
if(HP2_SCRIPT_INVENTORY_FINAL)
    list(APPEND _hp2_script_inventory_flags --final)
endif()
hp2_add_behavior_test(retail_script_inventory "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/RetailScriptInventory.py"
    "--ledger=${HP2_SCRIPT_CONVERSION_LEDGER}"
    "--unit-plan=${HP2_SCRIPT_UNIT_OWNERSHIP}"
    "--class-plan=${HP2_SCRIPT_CLASS_OWNERSHIP}"
    "--data-root=${HP2_TEST_DATA_ROOT}"
    "--source-root=${PROJECT_SOURCE_DIR}"
    ${_hp2_script_inventory_flags}
)
set_tests_properties(retail_script_inventory PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
if(NOT EXISTS "${HP2_SCRIPT_CONVERSION_LEDGER}"
        OR NOT EXISTS "${HP2_SCRIPT_UNIT_OWNERSHIP}"
        OR NOT EXISTS "${HP2_SCRIPT_CLASS_OWNERSHIP}")
    set_tests_properties(retail_script_inventory PROPERTIES DISABLED TRUE)
    message(STATUS "retail_script_inventory blocked: explicit frozen ledger and ownership inputs required")
endif()
hp2_add_behavior_test(retail_script_campaign_contract "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/RetailScriptCampaign.py" self-test)
set_tests_properties(retail_script_campaign_contract PROPERTIES LABELS "fast;data-none")
# G10 campaign harness: authored New Game route on the frozen Rust VM executable
# versus the candidate native executable (Rust-vs-Rust; not the C++ oracle).
hp2_add_behavior_test(retail_script_campaign "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/RetailScriptCampaign.py" pair
    --pair=vm-baseline:native
    "--manifest=${PROJECT_SOURCE_DIR}/Tests/Fixtures/campaign/new-game-privet-intro.json"
    "--vm-baseline-bin=${HP2_SCRIPT_BASELINE_BIN}"
    "--native-bin=$<TARGET_FILE:hp2_game_rust>"
    "--data-root=${HP2_TEST_DATA_ROOT}"
    "--artifact-dir=${CMAKE_BINARY_DIR}/Testing/HP2/retail_script_campaign/Artifacts/run"
    --expect=same
)
set_tests_properties(retail_script_campaign PROPERTIES
    LABELS "integration;data-retail" RUN_SERIAL TRUE RESOURCE_LOCK hp2_gpu TIMEOUT 1800)
if(NOT EXISTS "${HP2_SCRIPT_BASELINE_BIN}")
    set_tests_properties(retail_script_campaign PROPERTIES DISABLED TRUE)
    message(STATUS "retail_script_campaign blocked: HP2_SCRIPT_BASELINE_BIN must name the frozen VM executable")
endif()
hp2_add_behavior_test(native_script_call_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=native_script_call_contracts -- --test-threads=1
)
set_tests_properties(native_script_call_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_output_only_return_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=native_script_call_contracts
    managed::output_only_return::lowered_output_only_string_is_not_read_or_written_before_return
    -- --exact --test-threads=1
)
set_tests_properties(native_script_output_only_return_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_diagnostic_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib script_diagnostics::tests::vm_and_frame_free_diagnostics_match -- --exact --test-threads=1
)
set_tests_properties(native_script_diagnostic_contracts PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(native_script_gc_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=native_script_gc_contracts -- --test-threads=1
)
set_tests_properties(native_script_gc_contracts PROPERTIES LABELS "integration;data-retail")
hp2_add_behavior_test(native_script_string_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=core_runtime
    console_arguments::owned_fstring_copy_preserves_counted_units_and_self_assignment
    -- --exact --test-threads=1
)
set_tests_properties(native_script_string_contracts PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(core_foreach_context_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=core_runtime
    canonical_foreach_evaluates_arguments_once_and_preserves_enclosing_control
    -- --exact --test-threads=1
)
set_tests_properties(core_foreach_context_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(core_extended_rng_trace_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib ansi_trace::extended_trace_tests -- --test-threads=1
)
set_tests_properties(core_extended_rng_trace_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(core_ansi_trace_process_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --test=ansi_trace_unansi -- --test-threads=1
)
set_tests_properties(core_ansi_trace_process_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(game_script_mode_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "CARGO_ENCODED_RUSTFLAGS=${HP2_GAME_TEST_RUSTFLAGS}"
    # Backend selection does not need an optimized copy of the generated catalog.
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-game --bin=hp2_game_rust --no-default-features --features=compiled-scripts
    boot_services::script_mode_tests::script_mode_selection_is_explicit
    -- --exact --test-threads=1
)
set_tests_properties(game_script_mode_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(game_script_interpreter_mode_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "CARGO_ENCODED_RUSTFLAGS=${HP2_GAME_TEST_RUSTFLAGS}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-game --bin=hp2_game_rust
    boot_services::script_mode_tests::script_mode_selection_is_explicit
    -- --exact --test-threads=1
)
set_tests_properties(game_script_interpreter_mode_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(native_script_gameplay_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test=native_script_gameplay_contracts -- --test-threads=1
)
set_tests_properties(native_script_gameplay_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
# Regenerating the checked-in AOT bodies from the frozen retail audit must reproduce them byte for byte.
hp2_add_behavior_test(script_aot_regeneration "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Build/script_aot.py" generate --all --states semantic
    --workspace-root "${PROJECT_SOURCE_DIR}/crates" --check
)
set_tests_properties(script_aot_regeneration PROPERTIES LABELS "integration;data-retail")
hp2_add_behavior_test(script_aot_input_contracts "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/ScriptAotInputTests.py"
)
set_tests_properties(script_aot_input_contracts PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(script_gameplay_ownership_contracts "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/ScriptGameplayOwnershipTests.py"
)
set_tests_properties(script_gameplay_ownership_contracts PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(native_script_flipendo_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib core_owner::flipendo_contracts:: -- --include-ignored --test-threads=1
)
set_tests_properties(native_script_flipendo_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(content_mod_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib content_profile::content_mod_contracts:: -- --test-threads=1
)
set_tests_properties(content_mod_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(content_mod_argument_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "CARGO_ENCODED_RUSTFLAGS=${HP2_GAME_TEST_RUSTFLAGS}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-game --bin=hp2_game_rust boot_services::mod_argument_tests:: -- --test-threads=1
)
set_tests_properties(content_mod_argument_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(content_mod_ini_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-ini --lib launcher::tests::strict_ -- --test-threads=1
)
set_tests_properties(content_mod_ini_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(content_package_override_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib content_profile::tests:: -- --test-threads=1
)
set_tests_properties(content_package_override_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(content_save_profile_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib content_save_profile -- --test-threads=1
)
set_tests_properties(content_save_profile_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(content_saved_package_admission_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib saved_package_context_resolver_and_linker -- --test-threads=1
)
set_tests_properties(content_saved_package_admission_contracts PROPERTIES LABELS "integration;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(content_texture_admission_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib content_profile::content_mod_contracts::indexed_textures_reject_guid_shape_and_unsupported_exports
    -- --ignored --exact --test-threads=1
)
set_tests_properties(content_texture_admission_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(content_texture_gpu_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib render_device_owner::content_texture_tests::retail_content_texture_reaches_gpu
    -- --ignored --exact --test-threads=1
)
set_tests_properties(content_texture_gpu_contracts PROPERTIES
    LABELS "integration;data-retail;renderer;wgpu" RESOURCE_LOCK hp2_gpu RUN_SERIAL TRUE TIMEOUT 900)
# Heap allocations made by one compiled retail event (HGame.DestroyTrigger.Trigger) versus the reference VM.
hp2_add_behavior_test(script_aot_allocation_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --test=script_aot_allocation -- --test-threads=1 --nocapture
)
set_tests_properties(script_aot_allocation_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
# V3 bulk per-binding differential. Chunks are dealt round-robin across HP2_SCRIPT_BINDING_DIFFERENTIAL_SHARDS
# serial tests (each about 0.3 s per binding of wall time, so three shards keep every test near ten minutes
# at about 5,500 bindings). Shard 0 also runs the negative control. Compare coverage across shards with
# Tests/ScriptBindingDifferentialSummary.py <shard reports...>.
set(HP2_SCRIPT_BINDING_DIFFERENTIAL_SHARDS 3 CACHE STRING "Shard count of the bulk script-binding differential")
set(HP2_SCRIPT_COVERAGE_MAP "${PROJECT_SOURCE_DIR}/out/task-script-rust/20261114T225236Z/G9-aot-01/AotDiff/cov-map-02/statement-map.tsv" CACHE FILEPATH "Retail script statement coverage map")
math(EXPR _hp2_diff_last "${HP2_SCRIPT_BINDING_DIFFERENTIAL_SHARDS} - 1")
foreach(_hp2_diff_shard RANGE 0 ${_hp2_diff_last})
    if(_hp2_diff_shard EQUAL 0)
        set(_hp2_diff_filter "")
    else()
        set(_hp2_diff_filter retail_bulk_vm_and_production_bindings_match)
    endif()
    hp2_add_behavior_test(native_script_binding_differential_shard${_hp2_diff_shard} "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "HP2_COVERAGE_MAP=${HP2_SCRIPT_COVERAGE_MAP}"
        "HP2_COVERAGE_SEEDS=${PROJECT_SOURCE_DIR}/Tests/ScriptBindingCoverageSeeds.tsv"
        "HP2_COVERAGE_FLOORS=${PROJECT_SOURCE_DIR}/Tests/ScriptBindingCoverageFloors.tsv"
        "HP2_DIFF_SHARD=${_hp2_diff_shard}/${HP2_SCRIPT_BINDING_DIFFERENTIAL_SHARDS}"
        "${HP2_CARGO_EXECUTABLE}" test --locked --offline
        --config=profile.test.opt-level=1
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog --test=script_binding_differential ${_hp2_diff_filter} -- --test-threads=1
    )
    set_tests_properties(native_script_binding_differential_shard${_hp2_diff_shard} PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE TIMEOUT 1500)
endforeach()
hp2_add_behavior_test(actor_iterator_unaligned_out_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_iterator_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_iterator_unaligned_out_contracts
)
set_tests_properties(actor_iterator_unaligned_out_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(retail_console_ini_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/rust_core_runtime/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=console_ini_hgame_loaded_get
    --test=console_ini_hgame_real_vm
    --test=console_ini_hgame_vm_global_set
    --test=console_ini_hgame_vm_other_options
    --test=console_ini_retail_selectors
    -- --test-threads=1
)
set_tests_properties(retail_console_ini_contracts PROPERTIES LABELS "integration;data-retail" RUN_SERIAL TRUE)
hp2_add_behavior_test(canonical_engine_package_load "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/canonical_engine_package_load/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=engine_package_load
    --
    --test-threads=1
)
set_tests_properties(canonical_engine_package_load PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(actor_physics_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_physics_owner_contracts/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    actor_physics_owner::tests
    --
    --test-threads=1
)
set_tests_properties(actor_physics_owner_contracts PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(canvas_native_text_scalar_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/canvas_native_text_scalar_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    render_device_owner::canvas_text_tchar_tests
    --
    --test-threads=1
)
set_tests_properties(canvas_native_text_scalar_contracts PROPERTIES LABELS "fast;data-none")

set(_hp2_performance_cache_features renderer-wgpu)
set(_hp2_performance_cache_filters
    stock_resolution_display::texture_layout_tests::selection_tracks_destroyed_and_reused_slots
    ui_hud::cutscene::subtitle_metrics_remeasure_and_invalidate
    render_device_owner::render_host_contracts::rgba7_expands_only_initialized_clamped_texels
)
if(APPLE)
    string(APPEND _hp2_performance_cache_features ",text-coretext")
    list(APPEND _hp2_performance_cache_filters
        render_device_owner::coretext_measure_key_tracks_font_and_layout_inputs)
endif()
list(LENGTH _hp2_performance_cache_filters _hp2_performance_cache_count)
hp2_add_behavior_test(runtime_performance_cache_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/runtime_performance_cache_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog "--features=${_hp2_performance_cache_features}" --lib
    -- --exact ${_hp2_performance_cache_filters} --test-threads=1
)
set_tests_properties(runtime_performance_cache_contracts PROPERTIES
    LABELS "fast;data-none"
    PASS_REGULAR_EXPRESSION "test result: ok\\. ${_hp2_performance_cache_count} passed;"
)
unset(_hp2_performance_cache_features)
unset(_hp2_performance_cache_filters)
unset(_hp2_performance_cache_count)

hp2_add_behavior_test(renderer_light_manager_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/renderer_light_manager_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    render_owner::light_manager_lifetime_tests
    --
    --test-threads=1
)
set_tests_properties(renderer_light_manager_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(renderer_host_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/renderer_host_contracts/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --features=renderer-wgpu
    --lib
    render_host_contracts
    --
    --test-threads=1
)
set_tests_properties(renderer_host_contracts PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(actor_sprite_hit_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_sprite_hit_owner_contracts/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --features=renderer-wgpu
    --lib
    actor_sprite_hit_scopes_preserve_nested_viewport_ownership
    --
    --test-threads=1
)
set_tests_properties(actor_sprite_hit_owner_contracts PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(fractal_owner_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/fractal_owner_contracts/Cargo"
    "HP2_CORE_DATA_ROOT=${HP2_UNREAL_ROOT}"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    --config=profile.test.opt-level=1
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    fractal_owner::tests
    --
    --test-threads=1
)
set_tests_properties(fractal_owner_contracts PROPERTIES LABELS "integration;data-prototype")
hp2_add_behavior_test(property_link_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/property_link_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=property_link_contracts
)
set_tests_properties(property_link_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(unix_signal_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/unix_signal_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=unix_signal_contracts
)
set_tests_properties(unix_signal_contracts PROPERTIES LABELS "integration;data-none")
hp2_add_behavior_test(vm_dispatch_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_dispatch_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_dispatch_contracts
)
set_tests_properties(vm_dispatch_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_state_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_state_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_state_contracts
)
set_tests_properties(vm_state_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(class_metadata_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/class_metadata_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=class_metadata_contracts
)
set_tests_properties(class_metadata_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(class_lifecycle_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/class_lifecycle_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=class_lifecycle_contracts
)
set_tests_properties(class_lifecycle_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(class_storage_kernel_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/class_storage_kernel_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib class_
)
set_tests_properties(class_storage_kernel_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(class_registration_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/class_registration_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=class_registration_contracts
)
set_tests_properties(class_registration_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_serialization_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_serialization_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=object_serialization_contracts
)
set_tests_properties(object_serialization_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(property_construction_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/property_construction_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=property_construction_contracts
)
set_tests_properties(property_construction_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(property_layout_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/property_layout_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=property_layout_contracts
)
set_tests_properties(property_layout_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(expression_archive_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/expression_archive_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=expression_archive_contracts
)
set_tests_properties(expression_archive_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(metadata_script_tail_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/metadata_script_tail_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib core_metadata::tests::native_call_at_script_end_peeks_and_rewinds_without_widening_operand_bounds
)
set_tests_properties(metadata_script_tail_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(metadata_reference_writeback_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/CargoCache"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib core_metadata::reference_tests:: -- --test-threads=1
)
set_tests_properties(metadata_reference_writeback_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(canonical_property_export_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/canonical_property_export_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib core_property_text::tests::full_export_preserves_default_comparison_and_data_delta_alias
)
set_tests_properties(canonical_property_export_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_config_reset_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/CargoCache"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib object_config::tests:: -- --test-threads=1
)
set_tests_properties(object_config_reset_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(output_device_file_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/CargoCache"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib output_device_file::tests:: -- --test-threads=1
)
set_tests_properties(output_device_file_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(ucc_registry_tuple_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/CargoCache"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core --lib core_ucc::tests::registry_tuple_delimiters_are_not_part_of_class_identity
    -- --exact --test-threads=1
)
set_tests_properties(ucc_registry_tuple_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(platform_speech_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/platform_speech_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform
    --lib speech::tests
)
set_tests_properties(platform_speech_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(verification_input_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/verification_input_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform
    --lib input_pump::tests
)
set_tests_properties(verification_input_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(modern_camera_visual_options_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/modern_camera_visual_options_contracts/Cargo"
    "CARGO_PROFILE_TEST_OPT_LEVEL=1"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib --
    ui_pages::tests::gamepad_invert_widget_persistence_and_failed_write
    ui_pages::tests::bloom_strength_widget_pointer_and_steps
    render_device_owner::live_graphics_wrapper_tests::bloom_strength_persistence_and_live_renderer
    --test-threads=1)
set_tests_properties(modern_camera_visual_options_contracts PROPERTIES
    LABELS "integration;data-none;renderer;wgpu" RUN_SERIAL TRUE RESOURCE_LOCK hp2_gpu TIMEOUT 600)
hp2_add_behavior_test(game_controller_options_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/game_controller_options_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform --lib -- game_controller::tests input_options::tests
    input_pump::tests::controller_invert_y_affects_only_processed_right_y --test-threads=1)
set_tests_properties(game_controller_options_contracts PROPERTIES LABELS "fast;data-none" RUN_SERIAL TRUE)
hp2_add_behavior_test(property_archive_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/property_archive_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=property_archive_contracts
)
set_tests_properties(property_archive_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_scalar_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_scalar_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_scalar_contracts
)
set_tests_properties(vm_scalar_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(property_tag_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/property_tag_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=property_tag_contracts
)
set_tests_properties(property_tag_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(property_value_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/property_value_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=property_value_contracts
)
set_tests_properties(property_value_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(network_archive_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/network_archive_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=network_archive_contracts
)
set_tests_properties(network_archive_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(startup_defaults_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/startup_defaults_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=startup_defaults_contracts
)
set_tests_properties(startup_defaults_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(cpp_property_layout_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/cpp_property_layout_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=cpp_property_layout_contracts
)
set_tests_properties(cpp_property_layout_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(transaction_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/transaction_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib transaction::tests
)
set_tests_properties(transaction_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_vector_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_vector_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_vector_contracts
)
set_tests_properties(vm_vector_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(property_text_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/property_text_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=property_text_contracts
)
set_tests_properties(property_text_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_convert_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_convert_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_convert_contracts
)
set_tests_properties(vm_convert_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_string_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_string_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_string_contracts
)
set_tests_properties(vm_string_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_variable_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_variable_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_variable_contracts
)
set_tests_properties(vm_variable_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_flow_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_flow_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_flow_contracts
)
set_tests_properties(vm_flow_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_call_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_call_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_call_contracts
)
set_tests_properties(vm_call_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_object_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_object_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_object_contracts
)
set_tests_properties(vm_object_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_registry_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_registry_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_registry_contracts
)
set_tests_properties(vm_registry_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_frame_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_frame_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_frame_contracts
)
set_tests_properties(vm_frame_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(vm_locals_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/vm_locals_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=vm_locals_contracts
)
set_tests_properties(vm_locals_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(array_storage_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/array_storage_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=array_storage_contracts
)
set_tests_properties(array_storage_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_collections_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_collections_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=object_collections_contracts
)
set_tests_properties(object_collections_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(string_storage_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/string_storage_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=string_storage_contracts
)
set_tests_properties(string_storage_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(map_storage_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/map_storage_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=map_storage_contracts
)
set_tests_properties(map_storage_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_properties_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_properties_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=object_properties_contracts
)
set_tests_properties(object_properties_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(object_construction_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_construction_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=object_construction_contracts
)
set_tests_properties(object_construction_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(package_file_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/package_file_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=package_file_contracts
)
set_tests_properties(package_file_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(file_persistence_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/file_persistence_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=file_persistence_contracts
)
set_tests_properties(file_persistence_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(file_stream_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/file_stream_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-audio
    --lib
    file_stream::tests
    --
    --test-threads=1
)
set_tests_properties(file_stream_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(mem_stack_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/mem_stack_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=mem_replay
    --test=mem_stack_contracts
)
set_tests_properties(mem_stack_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(scene_lighting_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/scene_lighting_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    -p hp2-render
    --test=scene_lighting_reentrancy
)
set_tests_properties(scene_lighting_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(linker_runtime_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/linker_runtime_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    linker_runtime::tests
)
set_tests_properties(linker_runtime_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(math_inline_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/math_inline_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    math::inline_contract_tests
)
set_tests_properties(math_inline_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(array_archive_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/array_archive_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    array_archive::tests
)
set_tests_properties(array_archive_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(package_flow_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/package_flow_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    package_flow::tests
)
set_tests_properties(package_flow_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(paths_bootstrap_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/paths_bootstrap_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-bootstrap-paths
    --lib
)
set_tests_properties(paths_bootstrap_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(runtime_init_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/runtime_init_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=runtime_init_contracts
)
set_tests_properties(runtime_init_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(core_name_replay "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_name_replay/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test=name_replay
)
set_tests_properties(core_name_replay PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(decal_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/decal_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=decal_contracts
)
set_tests_properties(decal_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_process_state_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_process_state_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=process_state_contracts
)
set_tests_properties(actor_process_state_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_remote_function_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_remote_function_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_rpc_contracts
)
set_tests_properties(actor_remote_function_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_unactor_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_unactor_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=actor_unactor
)
set_tests_properties(actor_unactor_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(actor_is_animating "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/actor_is_animating/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --lib
    actor::animation_tests
)
set_tests_properties(actor_is_animating PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(engine_path_define_paths "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_path_define_paths/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    path::tests::active_define_paths_connects_same_class_nodes_and_excludes_player_starts
    -- --exact
)
set_tests_properties(engine_path_define_paths PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(package_summary_archive "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/package_summary_archive/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    package_summary_archive::tests
)
set_tests_properties(package_summary_archive PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(class_dependency_archive "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/class_dependency_archive/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    class_dependency_archive::tests
)
set_tests_properties(class_dependency_archive PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(core_net_archive "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/core_net_archive/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    core_net_archive::tests
)
set_tests_properties(core_net_archive PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(linker_name_archive "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/linker_name_archive/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    linker_name_archive::tests
)
set_tests_properties(linker_name_archive PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(linker_record_archive "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/linker_record_archive/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    linker_record_archive::tests
)
set_tests_properties(linker_record_archive PROPERTIES LABELS "fast;data-none")

if(HP2_TEST_DATA_PRESENT)
    hp2_add_behavior_test(spell_interaction_manifest "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Build/spell_interaction_audit.py"
        "--repo-root=${PROJECT_SOURCE_DIR}"
        "--data-root=${HP2_TEST_DATA_ROOT}"
        "--output=${CMAKE_BINARY_DIR}/goldens/spell-interactions.json"
        --check
    )
    set_tests_properties(spell_interaction_manifest PROPERTIES
        WORKING_DIRECTORY "${CMAKE_BINARY_DIR}/Testing/HP2/spell_interaction_manifest"
    )
else()
    message(STATUS "Skipping data-backed tests: no System/Default.ini under ${HP2_TEST_DATA_ROOT}")
endif()
if(EXISTS "${PROJECT_SOURCE_DIR}/HarryPotter1/Unreal/System/Default.ini")
    add_custom_target(regenerate_goldens
        COMMAND "${CMAKE_COMMAND}" -E make_directory "${CMAKE_BINARY_DIR}/goldens"
        COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/package79_reference.py"
            "--repo-root=${PROJECT_SOURCE_DIR}"
            "--output=${CMAKE_BINARY_DIR}/goldens/package79-reference.json"
        COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/spell_interaction_audit.py"
            "--repo-root=${PROJECT_SOURCE_DIR}"
            "--data-root=${HP2_TEST_DATA_ROOT}"
            "--output=${CMAKE_BINARY_DIR}/goldens/spell-interactions.json"
        COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/package79_reference.py"
            "--data-root=${PROJECT_SOURCE_DIR}/HarryPotter1/Unreal"
            "--output=${CMAKE_BINARY_DIR}/goldens/hp1-package-audit.json"
        WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
        COMMENT "Regenerating machine-local goldens from the configured test data root")
else()
    add_custom_target(regenerate_goldens
        COMMAND "${CMAKE_COMMAND}" -E make_directory "${CMAKE_BINARY_DIR}/goldens"
        COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/package79_reference.py"
            "--repo-root=${PROJECT_SOURCE_DIR}"
            "--output=${CMAKE_BINARY_DIR}/goldens/package79-reference.json"
        COMMAND "${Python3_EXECUTABLE}" "${PROJECT_SOURCE_DIR}/Build/spell_interaction_audit.py"
            "--repo-root=${PROJECT_SOURCE_DIR}"
            "--data-root=${HP2_TEST_DATA_ROOT}"
            "--output=${CMAKE_BINARY_DIR}/goldens/spell-interactions.json"
        WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
        COMMENT "Regenerating machine-local goldens from the configured test data root (no HP1 data root present)")
endif()
if(HP2_TEST_DATA_PRESENT)
    hp2_add_behavior_test(spell_runtime_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/spell_runtime_contracts/Cargo"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "${HP2_CARGO_EXECUTABLE}" test
        --locked
        --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog
        --test
        spell_runtime_contracts
        --
        --test-threads=1
    )
    set_tests_properties(spell_runtime_contracts PROPERTIES LABELS "integration;data-prototype")
endif()
hp2_add_behavior_test(dxt1_codec "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/dxt1_codec/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-codecs
    dxt1
    --
    --test-threads=1
)
hp2_add_behavior_test(eaxa_decoder "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/eaxa_decoder/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-codecs
    eaxa
    --
    --test-threads=1
)
hp2_add_behavior_test(replay_roundtrip "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/replay_roundtrip/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test
    net_replay
    --
    --test-threads=1
)
hp2_add_behavior_test(config_ini_parse_semantics "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/config_ini_parse_semantics/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    parse_semantics
    --
    --test-threads=1
)
hp2_add_behavior_test(config_ini_typed_getters "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/config_ini_typed_getters/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    typed_getters
    --
    --test-threads=1
)
hp2_add_behavior_test(config_ini_set_and_write "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/config_ini_set_and_write/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    set_and_write
    --
    --test-threads=1
)
hp2_add_behavior_test(config_ini_rewrite_normalization "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/config_ini_rewrite_normalization/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    rewrite_normalization
    --
    --test-threads=1
)
hp2_add_behavior_test(config_ini_cache_filenames "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/config_ini_cache_filenames/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    cache_filenames
    --
    --test-threads=1
)
hp2_add_behavior_test(config_ini_unicode_roundtrip "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/config_ini_unicode_roundtrip/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --lib
    unicode_roundtrip
    --
    --test-threads=1
)
hp2_add_behavior_test(audio_lifecycle "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/audio_lifecycle/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-audio
    --lib
    --
    --test-threads=1
)
hp2_add_behavior_test(input_edge_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_edge_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test
    input_uncon
    --
    --test-threads=1
)
hp2_add_behavior_test(input_axis_order "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_axis_order/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test
    input_uncon
    --
    --test-threads=1
)
hp2_add_behavior_test(input_release_all "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/input_release_all/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test
    input_uncon
    --
    --test-threads=1
)
hp2_add_behavior_test(render_lumos_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/render_lumos_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-render
    --lib
    lumos_contract_tests
    --
    --test-threads=1
)
set_tests_properties(render_lumos_contracts PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(render_console_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/render_console_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-render
    --lib
    console
    --
    --test-threads=1
)
hp2_add_behavior_test(paused_mouse_history_contract "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/paused_mouse_history_contract/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog
    --test=lev_tic_level_replay
    paused_level_clears_mouse_history_before_menu_tick_and_preserves_gameplay
    --
    --test-threads=1
)
set_tests_properties(paused_mouse_history_contract PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(mouse_state_round_trip "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/mouse_state_round_trip/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform
    --lib
    mouse_state
    --
    --test-threads=1
)
hp2_add_behavior_test(window_chrome_round_trip "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/window_chrome_round_trip/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform
    --lib
    window_chrome
    --
    --test-threads=1
)
hp2_add_behavior_test(joystick_round_trip "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/joystick_round_trip/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-platform
    --lib
    joystick
    --
    --test-threads=1
)
hp2_add_behavior_test(data_identity_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/data_identity_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-bootstrap-paths
    --lib
    --
    --test-threads=1
)
hp2_add_behavior_test(game_test_contract "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/GameTestTests.py"
)
# Harness process ownership (Build/hp2_proc.py): real process-group/job checks on
# the host, plus mock-backed Windows Job Object policy that runs on every host.
hp2_add_behavior_test(harness_process_contract "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/HarnessProcessTests.py"
)
hp2_add_behavior_test(port_progress_contract "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/PortProgressTests.py"
)
set_tests_properties(port_progress_contract PROPERTIES LABELS "fast;data-none")
hp2_add_behavior_test(repair_save_contract "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/RepairSaveTests.py"
)
hp2_add_behavior_test(ucc_smoke_contract "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/UccSmokeTests.py"
)
if(TARGET hp2_ucc_rust)
    hp2_add_behavior_test(ucc_help_smoke "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/UccSmokeTests.py"
        --smoke "--ucc-binary=${CMAKE_BINARY_DIR}/hp2_ucc_rust${CMAKE_EXECUTABLE_SUFFIX}"
        "--data-root=${HP2_TEST_DATA_ROOT}"
    )
endif()
hp2_add_behavior_test(prototype_archive_contract "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/PrototypeArchiveTests.py"
)

# HP1 loader audit: the version-parameterized package reader in
# Build/package79_reference.py decodes every package under the HP1 data root
# (FileVersion 61-76, LicenseeVersion 0) and byte-verifies the machine-local
# audit golden under ${CMAKE_BINARY_DIR}/goldens (regenerate_goldens).
# Registration follows the renderer-smoke convention:
# gated at configure time on the HP1 data root; without it the test simply
# does not exist (a configuration gap, not a skip). The `data-hp1` label
# extends the OPERATIONS.md data-profile taxonomy; Docs gain it via
# Docs/HP1_MIGRATION.md Phase 1, not this file.
if(EXISTS "${PROJECT_SOURCE_DIR}/HarryPotter1/Unreal/System/Default.ini")
    hp2_add_behavior_test(hp1_loader_manifest "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Build/package79_reference.py"
        "--data-root=${PROJECT_SOURCE_DIR}/HarryPotter1/Unreal"
        "--output=${CMAKE_BINARY_DIR}/goldens/hp1-package-audit.json"
        --check
    )
    set_tests_properties(hp1_loader_manifest PROPERTIES LABELS "integration;data-hp1")
endif()
hp2_add_behavior_test(save_format_contract "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/SaveFormatTests.py"
)
if(EXISTS "${HP2_TEST_DATA_ROOT}/System/CUTSCENES")
    hp2_add_behavior_test(localization_contract "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/LocalizationTests.py"
        -v
        "--data-root=${HP2_TEST_DATA_ROOT}"
    )
endif()
if(EXISTS "${PROJECT_SOURCE_DIR}/dist/macos-arm64/HarryPotter2.app"
        AND EXISTS "${HP2_TEST_DATA_ROOT}/System/Default.ini")
    hp2_add_behavior_test(input_script_contract "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/InputScriptSmoke.py"
    )
    hp2_add_behavior_test(input_script_smoke "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/InputScriptSmoke.py"
        --smoke
        "--data-root=${HP2_TEST_DATA_ROOT}"
        --ticks=240
        --timeout=120
    )
    set_tests_properties(input_script_smoke PROPERTIES
        LABELS "integration;data-prototype"
        RESOURCE_LOCK hp2_gpu
    )
    hp2_add_behavior_test(canonical_input_script_smoke "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/InputScriptSmoke.py"
        --smoke
        "--data-root=${HP2_TEST_DATA_ROOT}"
        --ticks=240
        --timeout=120
        "--engine-bin=$<TARGET_FILE:hp2_game_rust>"
    )
    set_tests_properties(canonical_input_script_smoke PROPERTIES
        LABELS "integration;data-prototype"
        RESOURCE_LOCK hp2_gpu
    )
    hp2_add_behavior_test(canonical_save_reload_smoke "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/InputScriptSmoke.py"
        --smoke
        "--data-root=${HP2_TEST_DATA_ROOT}"
        --engine-bin=$<TARGET_FILE:hp2_game_rust>
        --map=Adv1Willow
        --fixture=Tests/Fixtures/input_script_save_reload.txt
        --bind "F5=SAVEGAME 9"
        --bind "F9=LOADGAME 9"
        --expect-user-file=Save9.usa
        --expect-map-load=Save9.usa
        --ticks=300
        --timeout=180
    )
    hp2_add_behavior_test(save_async_equivalence "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/SaveAsyncEquivalence.py"
        --engine-bin=$<TARGET_FILE:hp2_game_rust>
        "--data-root=${HP2_TEST_DATA_ROOT}"
        "--artifact-dir=${CMAKE_BINARY_DIR}/Testing/HP2/save_async_equivalence/Artifacts/run"
    )
    set_tests_properties(save_async_equivalence PROPERTIES
        LABELS "integration;data-prototype"
        RESOURCE_LOCK hp2_gpu
        TIMEOUT 600
    )
    set_tests_properties(canonical_save_reload_smoke PROPERTIES
        LABELS "integration;data-prototype"
        RESOURCE_LOCK hp2_gpu
    )
endif()
hp2_add_behavior_test(framing_baseline_contract "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/FramingBaselineTests.py"
)
set_tests_properties(framing_baseline_contract PROPERTIES LABELS "fast;data-none")

if(EXISTS "${PROJECT_SOURCE_DIR}/dist/macos-arm64/HarryPotter2.app"
        AND EXISTS "${HP2_TEST_DATA_ROOT}/System/Default.ini")
    hp2_add_behavior_test(determinism_double_run "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Tests/DeterminismDoubleRunTests.py"
        --app "${CMAKE_BINARY_DIR}/hp2_game_rust${CMAKE_EXECUTABLE_SUFFIX}"
        --ticks=300
    )
    set_tests_properties(determinism_double_run PROPERTIES
        LABELS "integration;data-prototype"
        RESOURCE_LOCK hp2_gpu
    )
endif()


hp2_add_behavior_test(native_typography_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/native_typography_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-render
    --lib
    native_text_layout
    --
    --test-threads=1
)
hp2_add_behavior_test(object_registry_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/object_registry_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test
    --locked
    --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-core
    --test
    class_registration_contracts
    --
    --test-threads=1
)

if(EXISTS "${HP2_UNREAL_ROOT}/System/Engine.u"
        AND EXISTS "${HP2_UNREAL_ROOT}/System/HGame.u"
        AND EXISTS "${HP2_UNREAL_ROOT}/System/UWindow.u")
    hp2_add_behavior_test(canvas_compatibility_contracts "${CMAKE_COMMAND}" -E env
        "CARGO_HOME=${HP2_CARGO_HOME}"
        "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/canvas_compatibility_contracts/Cargo"
        "HP2_CORE_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "${HP2_CARGO_EXECUTABLE}" test
        --locked
        --offline
        "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
        --package=hp2-engine --features=compiled-script-catalog
        --test
        canvas_compatibility_contracts
        --
        --test-threads=1
    )
    set_tests_properties(canvas_compatibility_contracts
        PROPERTIES LABELS "integration;data-prototype"
    )
endif()

# Deterministic renderer smoke tiers. The commit gate runs a fixed three-map
# subset; the full sweep is registered under the smoke-full label and
# excluded from default test presets because it launches every playable map.
# Both require the installed app bundle and prototype data at configure time;
# without them the tests are not silently skipped, they simply do not exist,
# which the verification docs call out as a configuration gap.
if(EXISTS "${PROJECT_SOURCE_DIR}/dist/macos-arm64/HarryPotter2.app"
        AND EXISTS "${HP2_TEST_DATA_ROOT}/System/Default.ini")
    hp2_add_behavior_test(renderer_smoke_maps "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Build/smoke_maps.py"
        "--renderer=wgpu"
        "--app=${CMAKE_BINARY_DIR}/hp2_game_rust${CMAKE_EXECUTABLE_SUFFIX}"
        "--maps=PrivetDr,Entry,Ch2Skurge"
        "--ticks=120"
        "--timeout=90"
        "--output=${CMAKE_BINARY_DIR}/Testing/HP2/renderer_smoke_maps/smoke-maps.json"
        "--data-root=${HP2_TEST_DATA_ROOT}"
    )
    if(HP2_ENABLE_FULL_MAP_SMOKE)
        hp2_add_behavior_test(renderer_smoke_full "${Python3_EXECUTABLE}"
            "${PROJECT_SOURCE_DIR}/Build/smoke_maps.py"
            "--renderer=wgpu"
            "--app=${CMAKE_BINARY_DIR}/hp2_game_rust${CMAKE_EXECUTABLE_SUFFIX}"
            "--ticks=300"
            "--output=${CMAKE_BINARY_DIR}/Testing/HP2/renderer_smoke_full/smoke-maps.json"
            "--data-root=${HP2_TEST_DATA_ROOT}"
        )
        set_tests_properties(renderer_smoke_full PROPERTIES
            LABELS "smoke;renderer;wgpu;smoke-full"
            RESOURCE_LOCK hp2_gpu
            TIMEOUT 14400
        )
    endif()
endif()

if(HP2_TEST_DATA_PRESENT AND TARGET hp2_game_rust)
    hp2_add_behavior_test(canonical_game_boot_entry "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Build/smoke_maps.py"
        "--renderer=wgpu"
        "--app=$<TARGET_FILE:hp2_game_rust>"
        "--maps=Entry"
        "--ticks=120"
        "--timeout=90"
        "--output=${CMAKE_BINARY_DIR}/Testing/HP2/canonical_game_boot_entry/Artifacts/smoke-maps.json"
        "--data-root=${HP2_TEST_DATA_ROOT}"
    )
    hp2_add_behavior_test(canonical_renderer_smoke_maps "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Build/smoke_maps.py"
        "--renderer=wgpu"
        "--app=$<TARGET_FILE:hp2_game_rust>"
        "--maps=PrivetDr,Entry,Ch2Skurge"
        "--ticks=120"
        "--timeout=90"
        "--output=${CMAKE_BINARY_DIR}/Testing/HP2/canonical_renderer_smoke_maps/Artifacts/smoke-maps.json"
        "--data-root=${HP2_TEST_DATA_ROOT}"
    )
    set_tests_properties(canonical_game_boot_entry canonical_renderer_smoke_maps PROPERTIES
        LABELS "integration;data-prototype"
        RESOURCE_LOCK hp2_gpu
        TIMEOUT 360
    )
endif()

# Full authored-checkpoint parity is intentionally macOS arm64-only: the
# independent oracle bundle and Rust game target must both be real artifacts.
if(APPLE
        AND CMAKE_SYSTEM_PROCESSOR MATCHES "^(arm64|aarch64)$"
        AND HP2_TEST_DATA_PRESENT
        AND TARGET hp2_game_rust
        AND EXISTS "${HP2_CPP_ORACLE_APP}")
    hp2_add_behavior_test(parity_paired_maps "${CMAKE_COMMAND}"
        "-DHP2_PYTHON=${Python3_EXECUTABLE}"
        "-DHP2_SOURCE_DIR=${PROJECT_SOURCE_DIR}"
        "-DHP2_ORACLE_APP=${HP2_CPP_ORACLE_APP}"
        "-DHP2_ENGINE_BIN=$<TARGET_FILE:hp2_game_rust>"
        "-DHP2_DATA_ROOT=${HP2_TEST_DATA_ROOT}"
        "-DHP2_OUTPUT_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/parity_paired_maps/Artifacts"
        -P "${PROJECT_SOURCE_DIR}/Build/parity_paired_maps.cmake"
    )
    set_tests_properties(parity_paired_maps PROPERTIES
        LABELS "integration;data-prototype;parity-full"
        RESOURCE_LOCK hp2_gpu
        TIMEOUT 14400
    )
endif()

# Label taxonomy: layer labels (fast|integration|smoke|visual|manual) plus a
# data-profile label (data-none|data-prototype|data-retail). Smoke tests keep
# the labels assigned in the smoke block above.
set_tests_properties(command_line_load
    compact_index fstring_archive ftime_archive dxt1_codec eaxa_decoder
    game_test_contract harness_process_contract repair_save_contract ucc_smoke_contract
    prototype_archive_contract
    PROPERTIES LABELS "fast;data-none"
)
if(HP2_TEST_DATA_PRESENT)
    set_tests_properties(spell_interaction_manifest spell_runtime_contracts
        PROPERTIES LABELS "integration;data-prototype"
    )
endif()
hp2_add_behavior_test(wgpu_world_scale_gpu "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/wgpu_surface_round_trip/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-wgpu --lib world_scale
    -- --include-ignored --test-threads=1
)
set_tests_properties(wgpu_world_scale_gpu PROPERTIES
    LABELS "integration;data-none;renderer;wgpu"
    RESOURCE_LOCK hp2_gpu
    TIMEOUT 600
)
if(APPLE)
        hp2_add_behavior_test(wgpu_draw_arena_gpu "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/wgpu_surface_round_trip/Cargo"
            "${HP2_CARGO_EXECUTABLE}" test
            --locked --offline
            "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-wgpu --lib draw_arena_
            -- --ignored --test-threads=1
        )
        set_tests_properties(wgpu_draw_arena_gpu PROPERTIES
            LABELS "integration;data-none;renderer;wgpu"
            RESOURCE_LOCK hp2_gpu
            TIMEOUT 600
        )
        hp2_add_behavior_test(wgpu_lumos_readback "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/wgpu_surface_round_trip/Cargo"
            "${HP2_CARGO_EXECUTABLE}" test
            --locked --offline
            "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-wgpu --lib lumos_
            -- --ignored --test-threads=1
        )
        set_tests_properties(wgpu_lumos_readback PROPERTIES
            LABELS "integration;data-none;renderer;wgpu"
            RESOURCE_LOCK hp2_gpu
            TIMEOUT 600
        )
        # The Metal surface round-trip that was Tests/WgpuSurfaceTests.cpp is
        # exercised by renderer_smoke_wgpu below; the pure-Rust wgpu unit
        # tests cover the capture/texture/parse contracts.
        hp2_add_behavior_test(wgpu_surface_round_trip "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/wgpu_surface_round_trip/Cargo"
            "${HP2_CARGO_EXECUTABLE}" test
            --locked
            --offline
            "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-wgpu
            --lib
            --
            --test-threads=1
        )
        hp2_add_behavior_test(texture_p8_bytes_contracts "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/texture_p8_bytes_contracts/Cargo"
            "${HP2_CARGO_EXECUTABLE}" test --locked --offline
            "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-wgpu --lib
            texture::tests::p8_owned_bytes_match_reference_and_expected_texels
            -- --exact --test-threads=1
        )
        set_tests_properties(texture_p8_bytes_contracts PROPERTIES LABELS "fast;data-none")
        # Explicitly execute the ignored device test. Missing GPU support is a
        # failure, not a skip. This is readback, not real surface presentation.
        hp2_add_behavior_test(texture_p8_upload_round_trip "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/texture_p8_upload_round_trip/Cargo"
            "${HP2_CARGO_EXECUTABLE}" test --locked --offline
            "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-wgpu --lib
            texture::tests::p8_owned_bytes_upload_round_trips_through_render_loop
            -- --ignored --exact --test-threads=1
        )
        set_tests_properties(texture_p8_upload_round_trip PROPERTIES
            LABELS "integration;data-none;renderer;wgpu"
            RESOURCE_LOCK hp2_gpu
            TIMEOUT 600
        )
        hp2_add_behavior_test(engine_p8_upload_contracts "${CMAKE_COMMAND}" -E env
            "CARGO_HOME=${HP2_CARGO_HOME}"
            "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/engine_p8_upload_contracts/Cargo"
            "${HP2_CARGO_EXECUTABLE}" test --locked --offline
            "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
            --package=hp2-engine --features=compiled-script-catalog --features=renderer-wgpu --lib
            render_device_owner::p8_upload_tests::engine_p8_upload_policy_cache_and_errors
            -- --ignored --exact --test-threads=1
        )
        set_tests_properties(engine_p8_upload_contracts PROPERTIES
            LABELS "integration;data-none;renderer;wgpu"
            RESOURCE_LOCK hp2_gpu
            TIMEOUT 600
        )
    endif()
    find_package(Python3 REQUIRED COMPONENTS Interpreter)
    # hp2_add_behavior_test (not a bare add_test): bare add_test sets no
    # HP2_ARTIFACT_DIR, so run_wgpu_smoke.py's own HP2_ARTIFACT_DIR
    # fallback (a fresh tempfile.mkdtemp()) would kick in instead,
    # and its log/report would never reach the per-test artifact
    # directory -- AGENTS.md Non-Negotiable #2 requires exactly that
    # path (caught on review).
    hp2_add_behavior_test(renderer_smoke_tool_contracts "${Python3_EXECUTABLE}" -B
        "${PROJECT_SOURCE_DIR}/Tests/WgpuSmokeToolTests.py"
    )
    set_tests_properties(renderer_smoke_tool_contracts PROPERTIES LABELS "fast;data-none")
    hp2_add_behavior_test(renderer_smoke_wgpu "${Python3_EXECUTABLE}"
        "${PROJECT_SOURCE_DIR}/Build/run_wgpu_smoke.py"
        "--build-dir=${CMAKE_BINARY_DIR}"
        "--engine-bin=$<TARGET_FILE:hp2_game_rust>"
        "--data-root=${HP2_TEST_DATA_ROOT}"
        "--ticks=300"
    )
    set_tests_properties(renderer_smoke_wgpu PROPERTIES
        LABELS "smoke;renderer;wgpu"
        RESOURCE_LOCK hp2_gpu
        TIMEOUT 600
        # A 60-tick run on the macOS test host produced zero presented frames
        # and 60 occluded frames; an observed 300-tick run presented 299.
        # Keep the longer window so SDL/Metal can expose the surface before
        # judging presentation, but retain the hard requirement: a clean boot
        # with no presented frames remains blocked, never skipped.
    )
