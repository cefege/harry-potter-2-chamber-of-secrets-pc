# Opt in per build tree. Cargo manages fingerprints and locks within this cache.
option(HP2_SHARED_TEST_CARGO_CACHE "Share a Cargo target directory among behavior tests" OFF)

# Resolve before CTest replaces HOME. Toolchains are immutable build inputs, not
# per-test writable application state; do not download one into every test home.
function(hp2_test_rustup_home out_var)
    if(DEFINED ENV{RUSTUP_HOME} AND NOT "$ENV{RUSTUP_HOME}" STREQUAL "")
        set(_home "$ENV{RUSTUP_HOME}")
    elseif(CMAKE_HOST_WIN32)
        # rustup's Windows default; HOME is usually unset outside POSIX shells.
        file(TO_CMAKE_PATH "$ENV{USERPROFILE}/.rustup" _home)
    else()
        set(_home "$ENV{HOME}/.rustup")
    endif()
    set(${out_var} "${_home}" PARENT_SCOPE)
endfunction()

# Preserve test commands except for the opt-in shared Cargo cache and the
# reference feature required by Core/Engine reference test registrations.
function(hp2_prepare_cargo_test_command out_var)
    # Reference-based Core/Engine tests opt in here, not in product builds.
    # The compiled-only integration contract deliberately runs without it.
    set(_reference_package "")
    set(_reference_exception FALSE)
    set(_reference_features "")
    set(_reference_test FALSE)
    set(_cargo_index 1)
    if(ARGC GREATER 4 AND "${ARGV1}" STREQUAL "${CMAKE_COMMAND}"
       AND "${ARGV2}" STREQUAL "-E" AND "${ARGV3}" STREQUAL "env")
        set(_cargo_index 4)
        while(_cargo_index LESS ARGC AND "${ARGV${_cargo_index}}" MATCHES "^[^=]+=")
            math(EXPR _cargo_index "${_cargo_index} + 1")
        endwhile()
    endif()
    math(EXPR _test_index "${_cargo_index} + 1")
    math(EXPR _args_index "${_test_index} + 1")
    if(_args_index LESS ARGC AND DEFINED HP2_CARGO_EXECUTABLE
       AND "${ARGV${_cargo_index}}" STREQUAL "${HP2_CARGO_EXECUTABLE}"
       AND "${ARGV${_test_index}}" STREQUAL "test")
        set(_previous "")
        math(EXPR _last "${ARGC} - 1")
        foreach(_index RANGE ${_args_index} ${_last})
            set(_arg "${ARGV${_index}}")
            if(_arg STREQUAL "--")
                break()
            endif()
            if(_arg MATCHES "^--package=(hp2-core|hp2-engine)$")
                set(_reference_package "${CMAKE_MATCH_1}")
            elseif((_previous STREQUAL "--package" OR _previous STREQUAL "-p")
                   AND _arg MATCHES "^hp2-(core|engine)$")
                set(_reference_package "${_arg}")
            elseif(_arg MATCHES "^-php2-(core|engine)$")
                set(_reference_package "hp2-${CMAKE_MATCH_1}")
            endif()
            if(_arg STREQUAL "--test=retail_script_no_vm"
               OR (_previous STREQUAL "--test" AND _arg STREQUAL "retail_script_no_vm"))
                set(_reference_exception TRUE)
            endif()
            if(_arg MATCHES "(^|[=, ])(hp2-core/|hp2-engine/)?script-reference($|[, ])")
                list(APPEND _reference_features "${_arg}")
            endif()
            set(_previous "${_arg}")
        endforeach()
        set(_reference_present FALSE)
        foreach(_feature IN LISTS _reference_features)
            if(_feature MATCHES "(^|[=, ])(${_reference_package}/)?script-reference($|[, ])")
                set(_reference_present TRUE)
            endif()
        endforeach()
        if(_reference_package AND NOT _reference_exception AND NOT _reference_present)
            set(_reference_test TRUE)
        endif()
    endif()

    set(_rewrite FALSE)
    if(HP2_SHARED_TEST_CARGO_CACHE AND ARGC GREATER 4
       AND "${ARGV1}" STREQUAL "${CMAKE_COMMAND}"
       AND "${ARGV2}" STREQUAL "-E" AND "${ARGV3}" STREQUAL "env")
        set(_index 4)
        while(_index LESS ARGC)
            set(_arg "${ARGV${_index}}")
            if(NOT _arg MATCHES "^[^=]+=")
                if(NOT _arg STREQUAL "")
                    set(_rewrite TRUE)
                endif()
                break()
            endif()
            math(EXPR _index "${_index} + 1")
        endwhile()
    endif()

    set(_result "")
    set(_in_env ${_rewrite})
    if(ARGC GREATER 1)
        math(EXPR _last "${ARGC} - 1")
        foreach(_index RANGE 1 ${_last})
            set(_arg "${ARGV${_index}}")
            if(_in_env AND _index GREATER_EQUAL 4)
                if(NOT _arg MATCHES "^[^=]+=")
                    set(_in_env FALSE)
                elseif(_arg MATCHES "^CARGO_TARGET_DIR=")
                    set(_arg "CARGO_TARGET_DIR=${CMAKE_BINARY_DIR}/Testing/HP2/CargoCache")
                endif()
            endif()
            # CMake lists use semicolons as separators, including in values.
            string(REPLACE ";" "\\;" _arg "${_arg}")
            list(APPEND _result "${_arg}")
            if(_reference_test AND _index EQUAL _test_index)
                list(APPEND _result "--features=${_reference_package}/script-reference")
            endif()
        endforeach()
    endif()
    set(${out_var} "${_result}" PARENT_SCOPE)
endfunction()

# Build once up front: every distinct Cargo build behind the behavior tests gets a
# `cargo_build_<dir>_<package>_<hash>` setup test that runs `cargo test --no-run` with
# the same environment, packages, features, profile flags and target selection (test
# name filters and harness arguments dropped). Behavior tests require their build's
# fixture (CTest pulls it into focused runs, whatever -R/-L selected) and DEPEND on
# every fixture sharing their physical target directory, so a test never waits on
# Cargo's directory lock while another build compiles (Cargo releases that lock
# before it runs test binaries). Fixtures in one directory share a RESOURCE_LOCK so
# each timeout measures only its own compile; the first one in a directory pays for
# the shared dependencies. Keep Build/ctest_cargo_inventory.py in step.
set(HP2_CARGO_PREBUILD_TIMEOUT 3600 CACHE STRING
    "Timeout in seconds for each cargo_build_* fixture that compiles a test build")
mark_as_advanced(HP2_CARGO_PREBUILD_TIMEOUT)
# Environment that reaches rustc, build scripts or the toolchain choice. Runtime-only
# variables (HOME, TMPDIR, HP2_* data roots) do not change what Cargo compiles.
set(_HP2_CARGO_BUILD_ENV_REGEX
    "^(RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|RUSTDOCFLAGS|CARGO_ENCODED_RUSTDOCFLAGS|RUSTC|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|RUSTUP_TOOLCHAIN|RUSTUP_HOME|CARGO_HOME|CARGO_INCREMENTAL|CARGO_BUILD_[A-Z0-9_]+|CARGO_PROFILE_[A-Z0-9_]+|CARGO_TARGET_[A-Z0-9_]+_(LINKER|RUNNER|RUSTFLAGS)|CC|CXX|CFLAGS|CXXFLAGS|LDFLAGS|SDKROOT|MACOSX_DEPLOYMENT_TARGET|HP2_PRODUCT_VERSION|PATH)=")

# Plans the prebuild for one prepared test command (the output of
# hp2_prepare_cargo_test_command). `logical_dir` is the CARGO_TARGET_DIR the
# registration asked for, before the opt-in shared cache rewrote it. Outputs:
#   <prefix>_KEY       fixture key, empty when the command is not a plannable `cargo test`
#   <prefix>_COMMAND   `cmake -E env ... cargo test --no-run <build flags>` without targets
#   <prefix>_TARGETS   the test's target selectors; "<default>" when it selects none
#   <prefix>_PHYSICAL  the CARGO_TARGET_DIR the test really uses
function(hp2_plan_cargo_prebuild prefix logical_dir)
    foreach(_out KEY COMMAND TARGETS PHYSICAL)
        set(${prefix}_${_out} "" PARENT_SCOPE)
    endforeach()
    set(_cmd ${ARGN})
    list(LENGTH _cmd _n)
    if(_n LESS 6)
        return()
    endif()
    list(GET _cmd 0 _a0)
    list(GET _cmd 1 _a1)
    list(GET _cmd 2 _a2)
    if(NOT _a0 STREQUAL "${CMAKE_COMMAND}" OR NOT _a1 STREQUAL "-E" OR NOT _a2 STREQUAL "env")
        return()
    endif()
    set(_env "")
    set(_build_env "")
    set(_physical "")
    # Every behavior test already runs with this toolchain home (ENVIRONMENT).
    hp2_test_rustup_home(_default_rustup_home)
    set(_index 3)
    while(_index LESS _n)
        list(GET _cmd ${_index} _arg)
        if(NOT _arg MATCHES "^[^=]+=")
            break()
        endif()
        if(_arg MATCHES "^CARGO_TARGET_DIR=(.*)$")
            set(_physical "${CMAKE_MATCH_1}")
            list(APPEND _env "CARGO_TARGET_DIR=${logical_dir}")
        elseif(_arg STREQUAL "RUSTUP_HOME=${_default_rustup_home}")
            # Same value as the test environment: not a different build.
        elseif(_arg MATCHES "${_HP2_CARGO_BUILD_ENV_REGEX}")
            list(APPEND _env "${_arg}")
            list(APPEND _build_env "${_arg}")
        endif()
        math(EXPR _index "${_index} + 1")
    endwhile()
    math(EXPR _test_index "${_index} + 1")
    if(_physical STREQUAL "" OR _test_index GREATER_EQUAL _n)
        return()
    endif()
    list(GET _cmd ${_index} _cargo)
    list(GET _cmd ${_test_index} _subcommand)
    if(NOT _cargo STREQUAL "${HP2_CARGO_EXECUTABLE}" OR NOT _subcommand STREQUAL "test")
        return()
    endif()

    set(_keep "")
    set(_signature "")
    set(_features "")
    set(_targets "")
    set(_packages "")
    set(_pending "")
    math(EXPR _index "${_test_index} + 1")
    while(_index LESS _n)
        list(GET _cmd ${_index} _arg)
        math(EXPR _index "${_index} + 1")
        if(_arg STREQUAL "--")
            break()
        endif()
        if(_pending STREQUAL "-Z")
            return() # Unstable flags are not planned; the test builds for itself.
        elseif(_pending)
            set(_arg "${_pending}=${_arg}")
            set(_pending "")
        elseif(_arg MATCHES "^(-p|-F|-j|-Z|--package|--features|--config|--profile|--target|--manifest-path|--test|--bin|--example|--bench|--exclude|--jobs|--message-format|--color|--target-dir)$")
            set(_pending "${_arg}")
            continue()
        endif()
        # One spelling per flag, so equal builds produce equal keys and commands.
        if(_arg MATCHES "^-p=?(.+)$")
            set(_arg "--package=${CMAKE_MATCH_1}")
        elseif(_arg MATCHES "^-F=?(.+)$")
            set(_arg "--features=${CMAKE_MATCH_1}")
        endif()
        if(_arg MATCHES "^--target-dir" OR _arg MATCHES "^-Z")
            return() # Explicit directory or unstable flags: the test builds for itself.
        elseif(_arg MATCHES "^(--lib|--bins|--tests|--examples|--benches|--all-targets|--doc)$"
               OR _arg MATCHES "^--(test|bin|example|bench)=")
            list(APPEND _targets "${_arg}")
        elseif(_arg MATCHES "^(--locked|--offline|--frozen)$")
            list(APPEND _keep "${_arg}") # Kept for the command; no effect on the build.
        elseif(_arg MATCHES "^(--no-run|--no-fail-fast|-q|--quiet|-v|--verbose|--jobs=.*|-j=?.*|--message-format=.*|--color=.*)$")
            # Neither part of the build nor needed by a --no-run build.
        elseif(_arg MATCHES "^--features=(.*)$")
            list(APPEND _keep "${_arg}")
            string(REGEX REPLACE "[ ,]+" ";" _split "${CMAKE_MATCH_1}")
            list(APPEND _features ${_split})
        elseif(_arg MATCHES "^--package=(.*)$")
            list(APPEND _keep "${_arg}")
            list(APPEND _packages "${CMAKE_MATCH_1}")
            list(APPEND _signature "${_arg}")
        elseif(_arg MATCHES "^-")
            # Features/profile/config/manifest flags, and any unknown flag, are build inputs.
            list(APPEND _keep "${_arg}")
            list(APPEND _signature "${_arg}")
        endif()
        # Anything else is a test-name filter: it selects tests, not the build.
    endwhile()
    if(_pending OR NOT _packages)
        return() # A dangling flag or a workspace-wide run: not planned.
    endif()

    list(REMOVE_ITEM _features "")
    list(REMOVE_DUPLICATES _features)
    list(SORT _features)
    list(SORT _build_env)
    list(SORT _signature)
    if(NOT _targets)
        set(_targets "<default>")
    endif()
    # One fixture per build and target selection: a focused run compiles exactly
    # what its test would have compiled, never a sibling's extra test binaries.
    set(_target_key ${_targets})
    list(REMOVE_DUPLICATES _target_key)
    list(SORT _target_key)
    string(SHA1 _hash "${_cargo}|${_build_env}|${_signature}|${_features}|${_target_key}")
    string(SUBSTRING "${_hash}" 0 8 _hash)
    # Short, readable fixture names: the directory and the first package.
    file(TO_CMAKE_PATH "${logical_dir}" _dir)
    if(_dir MATCHES "/Testing/HP2/Cargo/([^/]+)$")
        set(_dir "${CMAKE_MATCH_1}")
    elseif(_dir MATCHES "/Testing/HP2/([^/]+)/Cargo$")
        set(_dir "${CMAKE_MATCH_1}")
    elseif(_dir MATCHES "/([^/]+)$")
        set(_dir "${CMAKE_MATCH_1}")
    endif()
    list(GET _packages 0 _package)
    string(REGEX REPLACE "[^A-Za-z0-9]+" "_" _slug "${_dir}_${_package}")
    set(_command "${CMAKE_COMMAND}" -E env ${_env} "${_cargo}" test --no-run ${_keep})
    set(${prefix}_KEY "${_slug}_${_hash}" PARENT_SCOPE)
    set(${prefix}_COMMAND "${_command}" PARENT_SCOPE)
    set(${prefix}_TARGETS "${_targets}" PARENT_SCOPE)
    set(${prefix}_PHYSICAL "${_physical}" PARENT_SCOPE)
endfunction()

# Called by hp2_add_behavior_test for every registration; records plannable builds.
function(hp2_record_cargo_prebuild test_name logical_dir)
    if(logical_dir STREQUAL "" OR "--no-run" IN_LIST ARGN)
        return()
    endif()
    hp2_plan_cargo_prebuild(_plan "${logical_dir}" ${ARGN})
    if(_plan_KEY STREQUAL "")
        return()
    endif()
    set(_key "${_plan_KEY}")
    get_property(_known GLOBAL PROPERTY HP2_CARGO_PREBUILD_KEYS)
    if(NOT _key IN_LIST _known)
        set_property(GLOBAL APPEND PROPERTY HP2_CARGO_PREBUILD_KEYS "${_key}")
        set_property(GLOBAL PROPERTY "HP2_CARGO_PREBUILD_${_key}_COMMAND" "${_plan_COMMAND}")
        set_property(GLOBAL PROPERTY "HP2_CARGO_PREBUILD_${_key}_PHYSICAL" "${_plan_PHYSICAL}")
    endif()
    set_property(GLOBAL APPEND PROPERTY "HP2_CARGO_PREBUILD_${_key}_TESTS" "${test_name}")
    set_property(GLOBAL APPEND PROPERTY "HP2_CARGO_PREBUILD_${_key}_TARGETS" ${_plan_TARGETS})
endfunction()

# Deferred to the end of the top-level directory (see HP2Targets.cmake), after every
# registration and its set_tests_properties calls.
function(hp2_add_cargo_prebuild_fixtures)
    get_property(_keys GLOBAL PROPERTY HP2_CARGO_PREBUILD_KEYS)
    foreach(_key IN LISTS _keys)
        get_property(_tests GLOBAL PROPERTY "HP2_CARGO_PREBUILD_${_key}_TESTS")
        set(_enabled "")
        foreach(_test IN LISTS _tests)
            get_test_property("${_test}" DISABLED _disabled)
            if(NOT _disabled)
                list(APPEND _enabled "${_test}")
            endif()
        endforeach()
        if(NOT _enabled)
            continue()
        endif()
        get_property(_command GLOBAL PROPERTY "HP2_CARGO_PREBUILD_${_key}_COMMAND")
        get_property(_targets GLOBAL PROPERTY "HP2_CARGO_PREBUILD_${_key}_TARGETS")
        get_property(_physical GLOBAL PROPERTY "HP2_CARGO_PREBUILD_${_key}_PHYSICAL")
        # Every test of a key selects the same targets; "<default>" means none.
        list(REMOVE_DUPLICATES _targets)
        list(REMOVE_ITEM _targets "<default>")
        set(_fixture "cargo_build_${_key}")
        hp2_add_behavior_test("${_fixture}" ${_command} ${_targets})
        string(SHA1 _dir_id "${_physical}")
        string(SUBSTRING "${_dir_id}" 0 12 _dir_id)
        set_tests_properties("${_fixture}" PROPERTIES
            FIXTURES_SETUP "${_fixture}"
            RESOURCE_LOCK "hp2_cargo_target_${_dir_id}"
            TIMEOUT "${HP2_CARGO_PREBUILD_TIMEOUT}"
            # Not a data-profile test: `ctest -L data-none` pulls it in through
            # FIXTURES_REQUIRED only when a selected test needs this build.
            LABELS "build;cargo-build")
        set_property(GLOBAL APPEND PROPERTY "HP2_CARGO_PREBUILD_DIR_${_dir_id}" "${_fixture}")
        set(_enabled_${_key} "${_enabled}")
        set(_dir_of_${_key} "${_dir_id}")
    endforeach()
    foreach(_key IN LISTS _keys)
        if(NOT DEFINED _dir_of_${_key})
            continue()
        endif()
        get_property(_siblings GLOBAL PROPERTY "HP2_CARGO_PREBUILD_DIR_${_dir_of_${_key}}")
        foreach(_test IN LISTS _enabled_${_key})
            set_property(TEST "${_test}" APPEND PROPERTY FIXTURES_REQUIRED "cargo_build_${_key}")
            set_property(TEST "${_test}" APPEND PROPERTY DEPENDS ${_siblings})
        endforeach()
    endforeach()
endfunction()
