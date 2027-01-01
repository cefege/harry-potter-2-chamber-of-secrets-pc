//! Engine-side behavior ports. C++ retains object layout, virtual dispatch,
//! and platform services; Rust owns migrated algorithms and receives opaque
//! Unreal state through explicit service tables at each FFI boundary.

pub mod actcol;
pub mod actor;
pub mod actor_anim;
pub mod actor_audio;
pub mod actor_color;
pub mod actor_files;
mod actor_files_owner;
mod actor_file_vm_native;
pub mod actor_iterator;
mod actor_iterator_vm_native;
pub mod actor_rep;
pub mod actor_rpc;
pub mod actor_spawn;
pub mod audio;
pub mod audio_owner;
pub mod cam_mgr;
pub mod camera;
pub mod camera_owner;
pub mod camera_exec;
pub mod camera_lifecycle;
pub mod camera_math;
pub mod canvas;
pub mod canvas_text;
mod canvas_vm_native;
pub mod console;
pub mod coords;
pub mod decal;
mod decal_owner;
mod decal_vm_native;
pub mod demo_pending;
pub mod pending_notify_owner;
pub mod dynbsp;
pub mod font;
mod font_owner;
pub mod fpoly;
pub mod game_engine;
pub mod engine_vm_native;
#[cfg(feature = "compiled-script-catalog")]
pub mod compiled_script;
pub mod script_layout;
pub mod game_exec;
pub mod gameplay;
pub mod game_info;
pub mod game_init;
pub mod game_load_map;
pub mod game_save;
pub mod game_tick;
pub mod game_travel;
pub mod game_travel_owner;
pub mod gesture;
pub mod input;
pub mod binding_foundation;
pub mod binding_analysis;
// The live-binding transaction is not wired to any UI yet; only the
// `input_binding_runtime` / `input_binding_rebind` CTests exercise it.
#[cfg(all(test, feature = "compiled-script-catalog"))]
mod binding_live_analysis;
pub mod binding_config;
#[cfg(all(test, feature = "compiled-script-catalog"))]
mod input_binding_runtime;
pub mod input_owner;
pub mod lev_tic;
pub mod lev_tic_actor;
pub mod lev_tic_demo;
pub mod lev_tic_net;
pub mod levact;
pub mod level;
pub mod level_lifecycle;
pub mod level_net;
pub mod level_notify_owner;
pub mod level_persist;
pub mod level_spawn_actor;
pub mod level_spawn_play_actor;
pub mod level_summary;
pub mod lod_mesh_archive;
pub mod lodmesh;
pub mod math;
pub mod mesh;
pub mod model;
pub mod model_archive;
pub mod model_struct_archive;
pub mod model_archive_io;
pub mod mover;
pub mod mpeg_header;
pub mod native_guard;
pub mod platform_owner;
pub mod net_bunch;
pub mod net_chan;
pub mod net_conn;
pub mod net_conn_abi;
pub mod net_demo;
pub mod net_download;
pub mod net_driver;
pub mod net_driver_abi;
pub mod net_pending;
pub mod service_failure;
pub mod net_replay;
pub mod net_replay_wire;
pub mod net_sequence;
pub mod palette;
pub mod params;
pub mod particle;
pub mod particle_fx;
pub mod particle_fx_owner;
pub mod path;
mod particle_list_owner;
pub mod pawn;
pub mod pawn_native_ai;
pub mod pawn_native_files;
pub mod pawn_native_input;
pub mod pawn_native_move;
pub mod pawn_reach;
pub mod pawn_sense;
pub mod physic;
pub mod player;
pub mod prim;
pub mod reach;
pub mod render_iterator;
pub mod route;
pub mod scr_tex;
pub mod settings_policy;
pub mod settings_config;
mod stock_fps_menu;
mod stock_graphics_settings;
mod stock_graphics_gpu;
mod stock_graphics_gpu_backend;
mod stock_graphics_menu;
mod input_options;
pub mod display_options;
mod stock_input_menu;
mod ui_accessibility;
mod ui_host;
mod ui_hud;
mod ui_console_views;
mod ui_mirror;
mod retail_frontend;
mod retail_frontend_actions;
mod ui_pages;
mod ui_vm;
mod ui_theme;
mod stock_graphics_dispatch;
#[cfg(feature = "native-window")]
mod stock_display_transition;
#[cfg(feature = "native-window")]
mod stock_display_menu;
#[cfg(feature = "native-window")]
mod stock_display_control;
#[cfg(feature = "renderer-wgpu")]
mod stock_render_scale_transaction;
#[cfg(feature = "renderer-wgpu")]
mod stock_render_scale_control;
mod stock_menu_extensions;
mod live_texture_detail;
mod stock_resolution_deferred;
mod stock_resolution_display;
mod stock_resolution_menu;
#[cfg(any(all(test, feature = "compiled-script-catalog"), feature = "native-window"))]
mod stock_resolution_lifecycle;
#[cfg(feature = "native-window-test-support")]
pub mod stock_resolution_transaction;
#[cfg(all(feature = "native-window", not(feature = "native-window-test-support")))]
mod stock_resolution_transaction;
mod stock_resolution_popup;
pub mod services;
pub mod skeletal;
pub mod stat_log;
pub mod static_packages;
pub mod tbfile;
pub mod tex;
pub mod texture_runtime;
pub mod trace;
pub mod uengine;
pub mod url;
pub mod url_owner;
pub mod vec;
pub mod wind;
pub mod wind_owner;

mod actor_owner;
mod actor_rpc_owner;
mod actor_tick_owner;
mod animation_owner;
pub mod brush_owner;
pub mod engine_owner;
pub mod exec_output;
pub mod collision_owner;
pub mod dynbsp_owner;
pub mod mover_owner;
mod navigation_owner;
mod trigger_owner;
mod info_owner;
mod game_info_owner;
pub mod level_owner;
pub mod level_lifecycle_owner;
pub mod level_spawn_actor_owner;
mod level_persist_owner;
pub mod level_player_owner;
pub mod actor_physics_owner;
pub mod level_trace_owner;
pub mod warp_owner;
pub mod level_zone_owner;
pub mod level_encroachment_owner;
pub mod level_move_owner;
pub mod replay_owner;
pub mod game_engine_owner;
pub mod file_cache_owner;
mod game_init_owner;
mod game_exec_owner;
mod game_save_owner;
mod save_notification;
mod save_slot_recovery;
mod game_draw_owner;
mod game_tick_owner;
mod level_tick_owner;
mod level_tick_demo_owner;
mod level_tick_network_owner;
mod game_load_map_owner;
pub mod network_owner;
pub mod player_owner;
pub mod player_exec_owner;
pub mod render_device_owner;
pub mod pawn_native_files_owner;
pub mod pawn_native_ai_owner;
pub mod pawn_reach_owner;
pub mod route_owner;
pub mod pawn_native_move_owner;
mod pawn_path_vm_native;
mod pawn_move_vm_native;
mod actor_anim_owner;
mod actor_script_vm_native;
pub mod script_console;
mod console_vm_native;
mod script_console_owner;
mod scripted_texture_owner;
mod scripted_texture_vm_native;
mod trace_texture_owner;
mod trace_texture_vm_native;
mod stat_log_owner;
mod stat_log_io_owner;
mod stat_log_vm_native;
pub mod editor_transaction_owner;
pub mod level_exec_owner;
pub mod engine_exec_owner;
#[cfg(any(feature = "retail-bytecode", feature = "compiled-script-catalog"))]
pub mod ucc_owner;
pub mod render_owner;
pub mod console_owner;
pub mod canvas_owner;
mod audio_core_host;
mod actor_audio_core;
mod actor_audio_vm_native;
pub mod connection_owner;
pub mod connection_player_owner;
pub mod channel_owner;
pub mod actor_channel_owner;
pub mod file_channel_owner;
pub mod download_owner;
pub mod demo_owner;
pub mod package_map_level_owner;
pub mod level_listen_owner;
pub mod level_net_owner;
mod pawn_owner;
pub mod live_trace_owner;
mod core_owner;
pub mod content_profile;
mod mesh_owner;
mod model_owner;
mod palette_owner;
mod primitive_owner;
mod primitive_shape_owner;
mod skeletal_owner;
mod sound_owner;
mod texture_owner;
mod fractal_owner;
mod fractal_water_owner;
pub use core_owner::EngineOwner;
#[cfg(feature = "compiled-script-catalog")]
pub use core_owner::production_script_bindings;
pub use core_owner::{
    actor_slot_dump_available, observe_actor_slot_dump, ActorAllActorsEvent, ActorAllActorsObserver,
    ActorLifecycleEvent, ActorLifecycleObserver, ActorMovementEvent, ActorMovementObserver,
    ActorSlotDumpEvent, ActorSlotDumpObserver, ActorSpawnedObserver, FireTraceEvent,
    FireTraceObserver, SpawnInstrumentation, SpawnInstrumentationEvent,
};
pub use fractal_owner::{fire_texture_probe_step, FireTextureProbeStep};

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod core_script_object_profile_tests;
#[cfg(any(test, all(feature = "native-window-test-support", feature = "compiled-script-catalog")))]
#[path = "../tests/support/fixture_assets.rs"]
mod fixture_assets;
#[cfg(all(test, feature = "compiled-script-catalog"))]
mod core_script_commandlet_profile_tests;
#[cfg(all(test, feature = "compiled-script-catalog"))]
mod authored_empty_profile_tests;
#[cfg(all(test, feature = "compiled-script-catalog"))]
mod local_message_profile_tests;
#[cfg(all(test, feature = "compiled-script-catalog"))]
mod replication_contract_tests;

#[cfg(test)]
mod source_ambiguity_profile_tests;
#[cfg(all(test, feature = "compiled-script-catalog"))]
mod native_registry_reconciliation_tests;

pub mod latent_poll;
