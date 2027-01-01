cmake_minimum_required(VERSION 3.24)

include("${CMAKE_CURRENT_LIST_DIR}/Build/CMake/HP2NativeFree.cmake")

project(HarryPotter2Native
    VERSION 0.2.2
    LANGUAGES C
)

if(APPLE)
    set(HP2_TARGET_ARCH arm64 CACHE INTERNAL "Target architecture")

    if(NOT CMAKE_SYSTEM_NAME STREQUAL "Darwin")
        message(FATAL_ERROR "HarryPotter2Native supports Darwin only.")
    endif()

    if(NOT CMAKE_HOST_SYSTEM_NAME STREQUAL "Darwin" OR
       NOT CMAKE_HOST_SYSTEM_PROCESSOR MATCHES "^(arm64|aarch64)$")
        message(FATAL_ERROR "HarryPotter2Native must be configured natively on an arm64 Darwin host.")
    endif()

    if(NOT CMAKE_OSX_ARCHITECTURES STREQUAL "arm64")
        message(FATAL_ERROR
            "HarryPotter2Native is arm64-only; configure with CMAKE_OSX_ARCHITECTURES=arm64.")
    endif()

    if(NOT CMAKE_OSX_DEPLOYMENT_TARGET STREQUAL "15.0")
        message(FATAL_ERROR
            "HarryPotter2Native targets macOS 15.0; configure with CMAKE_OSX_DEPLOYMENT_TARGET=15.0.")
    endif()
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    if(NOT CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64|x86_64|AMD64)$")
        message(FATAL_ERROR "HarryPotter2Native supports Linux on aarch64 and x86_64 only.")
    endif()
    if(CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64)$")
        set(HP2_TARGET_ARCH arm64 CACHE INTERNAL "Target architecture")
    else()
        set(HP2_TARGET_ARCH x64 CACHE INTERNAL "Target architecture")
    endif()
elseif(WIN32)
    # Windows builds use the MSVC ABI (cl.exe, or clang-cl in its MSVC mode).
    # The architecture comes from the compiler the developer shell selected,
    # never from the host processor: an x64 shell on an ARM64 machine builds x64.
    if(NOT MSVC)
        message(FATAL_ERROR
            "HarryPotter2Native supports Windows with the MSVC toolchain only; "
            "configure from a Visual Studio developer environment (see Docs/BUILDING.md).")
    endif()
    if(CMAKE_C_COMPILER_ARCHITECTURE_ID STREQUAL "x64")
        set(HP2_TARGET_ARCH x64 CACHE INTERNAL "Target architecture")
        set(_hp2_windows_rust_target x86_64-pc-windows-msvc)
    elseif(CMAKE_C_COMPILER_ARCHITECTURE_ID STREQUAL "ARM64")
        set(HP2_TARGET_ARCH arm64 CACHE INTERNAL "Target architecture")
        set(_hp2_windows_rust_target aarch64-pc-windows-msvc)
    else()
        message(FATAL_ERROR
            "HarryPotter2Native supports Windows on x64 and ARM64 only; the C compiler "
            "targets '${CMAKE_C_COMPILER_ARCHITECTURE_ID}'.")
    endif()
    # The Rust products and the importer's C archive libraries must target the
    # same architecture, or the importer cannot link.
    if(DEFINED Rust_CARGO_TARGET AND NOT Rust_CARGO_TARGET STREQUAL _hp2_windows_rust_target)
        message(FATAL_ERROR
            "Rust_CARGO_TARGET is '${Rust_CARGO_TARGET}', but the MSVC developer environment "
            "targets ${HP2_TARGET_ARCH} (${_hp2_windows_rust_target}). Open the matching "
            "developer shell or use the matching windows-* preset.")
    endif()
    set(Rust_CARGO_TARGET "${_hp2_windows_rust_target}" CACHE STRING "Rust target triple")
    # Static C runtime everywhere: .cargo/config.toml links the Rust products
    # with +crt-static, and the importer's C libraries must use the same CRT.
    if(NOT CMAKE_MSVC_RUNTIME_LIBRARY STREQUAL "MultiThreaded")
        message(FATAL_ERROR
            "Windows builds link the static C runtime; configure with "
            "CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded (the windows-* presets set it).")
    endif()
    unset(_hp2_windows_rust_target)
else()
    message(FATAL_ERROR "HarryPotter2Native supports Darwin, Linux and Windows only.")
endif()

set(CMAKE_EXPORT_COMPILE_COMMANDS ON)

option(HP2_ENABLE_ASAN_UBSAN "Enable AddressSanitizer and UndefinedBehaviorSanitizer" OFF)
option(HP2_ENABLE_TSAN "Enable ThreadSanitizer" OFF)
option(HP2_ENABLE_FULL_MAP_SMOKE
    "Register the full playable-map renderer sweep (long; opt-in preset)"
    OFF
)

if(HP2_ENABLE_ASAN_UBSAN AND HP2_ENABLE_TSAN)
    message(FATAL_ERROR "ASan+UBSan and TSan configurations are mutually exclusive.")
endif()

list(APPEND CMAKE_MODULE_PATH "${CMAKE_CURRENT_SOURCE_DIR}/Build/CMake")

include(HP2Sources)

# Keep FetchContent projects from registering their own test suites. CTest is
# enabled only after the pinned dependencies have been configured so the root
# project owns the complete, stable set of behavioral tests.
set(BUILD_TESTING OFF CACHE BOOL "Disable third-party tests" FORCE)
include(HP2Dependencies)
set(BUILD_TESTING ON CACHE BOOL "Build HP2 behavioral tests" FORCE)
include(CTest)

include(HP2CargoTestCache)
include(HP2Targets)
include(HP2Install)

# Record the mixed products as well as the Rust importer. Recording a product
# does not certify it: native engine owners must fail the dependency guard.
hp2_native_free_manifest(
    OUTPUT "${CMAKE_BINARY_DIR}/hp2-native-free-manifest.json"
    PRODUCTS hp2_game_rust hp2_ucc_rust hp2_import
)

hp2_test_rustup_home(_hp2_native_free_rustup_home)
hp2_add_behavior_test(native_free_import "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "RUSTUP_HOME=${_hp2_native_free_rustup_home}"
    "RUSTC_WRAPPER="
    "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Build/check_native_free.py"
    --build-dir "${CMAKE_BINARY_DIR}"
    --product hp2_import
    --report "${CMAKE_BINARY_DIR}/Testing/HP2/native_free_import/Artifacts/native-free.json"
)
hp2_add_behavior_test(native_free_ucc "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "RUSTUP_HOME=${_hp2_native_free_rustup_home}"
    "RUSTC_WRAPPER="
    "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Build/check_native_free.py"
    --build-dir "${CMAKE_BINARY_DIR}"
    --product hp2_ucc_rust
    --report "${CMAKE_BINARY_DIR}/Testing/HP2/native_free_ucc/Artifacts/native-free.json"
)
hp2_add_behavior_test(native_free_game "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "RUSTUP_HOME=${_hp2_native_free_rustup_home}"
    "RUSTC_WRAPPER="
    "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Build/check_native_free.py"
    --build-dir "${CMAKE_BINARY_DIR}"
    --product hp2_game_rust
    --report "${CMAKE_BINARY_DIR}/Testing/HP2/native_free_game/Artifacts/native-free.json"
)
hp2_add_behavior_test(native_free_producer_contracts
    "${Python3_EXECUTABLE}"
    "${PROJECT_SOURCE_DIR}/Tests/NativeFreeProducerTests.py"
)

# Keep agent guidance executable: the fixture suite covers fail-closed required
# test selection; the live check validates current Cargo references and skills.
hp2_add_behavior_test(agent_contracts
    "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/AgentContractTests.py"
)
get_filename_component(_hp2_agent_cargo_bin "${HP2_CARGO_EXECUTABLE}" DIRECTORY)
if(CMAKE_HOST_WIN32)
    # Windows PATH entries are separated by ';', which is also CMake's list
    # separator: keep the value one argument until the test command is generated.
    file(TO_NATIVE_PATH "${_hp2_agent_cargo_bin}" _hp2_agent_cargo_bin)
    string(REPLACE ";" "$<SEMICOLON>" _hp2_agent_path "${_hp2_agent_cargo_bin};$ENV{PATH}")
else()
    set(_hp2_agent_path "${_hp2_agent_cargo_bin}:$ENV{PATH}")
endif()
hp2_add_behavior_test(agent_navigation_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "RUSTUP_HOME=${_hp2_native_free_rustup_home}"
    "PATH=${_hp2_agent_path}"
    "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Build/check_agent_contracts.py"
    --repo "${PROJECT_SOURCE_DIR}"
)
set_tests_properties(agent_contracts agent_navigation_contracts PROPERTIES
    LABELS "fast;data-none"
)

hp2_add_behavior_test(file_hash_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "RUSTUP_HOME=${_hp2_native_free_rustup_home}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/file_hash_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-file-hash --lib -- --test-threads=1
)
set_tests_properties(file_hash_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(fractal_ice_alias_contracts "${CMAKE_COMMAND}" -E env
    "CARGO_HOME=${HP2_CARGO_HOME}"
    "RUSTUP_HOME=${_hp2_native_free_rustup_home}"
    "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/fractal_ice_alias_contracts/Cargo"
    "${HP2_CARGO_EXECUTABLE}" test --locked --offline
    "--manifest-path=${PROJECT_SOURCE_DIR}/Cargo.toml"
    --package=hp2-engine --features=compiled-script-catalog --lib fractal_water_owner::ice_resample_tests
    -- --test-threads=1
)
set_tests_properties(fractal_ice_alias_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(cargo_test_cache_contracts
    "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/CargoCachePolicyTests.py"
)
set_tests_properties(cargo_test_cache_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(oracle_path_contracts
    "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/OraclePathTests.py"
)
set_tests_properties(oracle_path_contracts PROPERTIES LABELS "fast;data-none")

hp2_add_behavior_test(oracle_preflight_contracts
    "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/OraclePreflightTests.py"
)
set_tests_properties(oracle_preflight_contracts PROPERTIES LABELS "fast;data-none")

# Synthetic launch mocks exercise each caller; none qualifies a native oracle.
hp2_add_behavior_test(oracle_static_movement_contracts
    "${Python3_EXECUTABLE}" -B "${PROJECT_SOURCE_DIR}/Tests/StaticMovementGateTests.py")
hp2_add_behavior_test(oracle_lifecycle_contracts
    "${Python3_EXECUTABLE}" -B "${PROJECT_SOURCE_DIR}/Tests/LifecycleGateTests.py")
hp2_add_behavior_test(oracle_world_collision_contracts
    "${Python3_EXECUTABLE}" -B "${PROJECT_SOURCE_DIR}/Tests/WorldCollisionGateTests.py")
hp2_add_behavior_test(oracle_startup_rng_harness_contracts
    "${Python3_EXECUTABLE}" -B "${PROJECT_SOURCE_DIR}/Tests/StartupRngPhaseHarnessTests.py")
hp2_add_behavior_test(oracle_creature_generator_harness_contracts
    "${Python3_EXECUTABLE}" -B "${PROJECT_SOURCE_DIR}/Tests/CreatureGeneratorHarnessTests.py")
hp2_add_behavior_test(oracle_global_tick_harness_contracts
    "${Python3_EXECUTABLE}" -B "${PROJECT_SOURCE_DIR}/Tests/GlobalTickHarnessTests.py")
hp2_add_behavior_test(oracle_fire_texture_harness_contracts
    "${Python3_EXECUTABLE}" -B "${PROJECT_SOURCE_DIR}/Tests/FireTextureHarnessTests.py")
set_tests_properties(
    oracle_static_movement_contracts oracle_lifecycle_contracts oracle_world_collision_contracts
    oracle_startup_rng_harness_contracts oracle_creature_generator_harness_contracts
    oracle_global_tick_harness_contracts oracle_fire_texture_harness_contracts
    PROPERTIES LABELS "fast;data-none"
)

hp2_add_behavior_test(bundle_integrity_contracts
    "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/BundleIntegrityTests.py"
)
set_tests_properties(bundle_integrity_contracts PROPERTIES LABELS "fast;data-none")

# Windows packaging gate (file list, PE machine, no dynamic C runtime imports),
# exercised with synthetic PE images so it runs on every host.
hp2_add_behavior_test(windows_package_contracts
    "${Python3_EXECUTABLE}" -B
    "${PROJECT_SOURCE_DIR}/Tests/WindowsPackageTests.py"
)
set_tests_properties(windows_package_contracts PROPERTIES LABELS "fast;data-none")

