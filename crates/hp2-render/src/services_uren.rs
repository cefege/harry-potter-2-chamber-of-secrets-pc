//! Engine services the UnRender port (`UnRender.cpp`, class `URender`) reaches
//! through `GUrenServices`. Passed per call, like `Hp2RenderServices`; nothing
//! is installed globally. The C++ side defines `UrenServicesTable` and
//! `GUrenServices` in `HarryPotter2/Unreal/Render/Src/UnRender.cpp`.
//!
//! Conventions:
//! - Engine objects are `*mut c_void`. Cast to the mirror in
//!   `hp2_abi::render_scene` (or `hp2_abi::render_span`) at the use site. The
//!   C++ header that owns each layout pins it with `static_assert`.
//! - `Hp2UrenGlobals` holds **addresses** of C++ statics (`&GFrame`,
//!   `&URender::DynamicsCache`, ...), not their values. C++ may reassign or
//!   `appRealloc` them, so Rust reads through the address each time. Each field
//!   names the address and the type behind it.
//! - Types here use only primitives and `c_void`, so
//!   cbindgen can emit them into `hp2_rs.h`.
//! - Not exposed: `GCache.Status(TCHAR*)` (stats text, `Core/Inc/UnCache.h:88`).
//!   Its `TCHAR` buffer width is a C++ build detail, so that path stays in C++.

use std::ffi::c_void;

/// Addresses of C++ statics that UnRender.cpp and the URender state share.
/// Filled once by the C++ side (`UrenGlobals`, `UnRender.cpp`) and valid for the
/// process lifetime. Every field is the address of the named symbol.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Hp2UrenGlobals {
    /// `&GFrame`: `FSceneNode**`. Current scene frame (`Render/Src/UnRender.cpp`).
    pub frame: *mut c_void,
    /// `&GNodes`: `FBspNode**`. Model node array.
    pub nodes: *mut c_void,
    /// `&GSurfs`: `FBspSurf**`. Model surface array.
    pub surfs: *mut c_void,
    /// `&GVerts`: `FVert**`. Model vertex array.
    pub verts: *mut c_void,
    /// `&GPoints`: `TArray<FVector>**`. Model point array.
    pub points: *mut c_void,
    /// `&GStat`: `FStats*` (`CORE_API extern FStats GStat`, `Core/Inc/UnStat.h:157`).
    /// Rust increments counters here; its layout must be mirrored before use.
    pub stat: *mut c_void,
    /// `&GSecondsPerCycle`: `FLOAT*` (`CORE_API extern FLOAT`, `Core/Inc/UnGnuG.h:615`).
    pub seconds_per_cycle: *mut c_void,
    /// `&GDynMem`: `FMemStack*` (`RENDER_API extern FMemStack GDynMem, GSceneMem`,
    /// `Render/Inc/Render.h:195`; defined in `Render.cpp:17`).
    pub dyn_mem: *mut c_void,
    /// `&GSceneMem`: `FMemStack*` (`Render/Inc/Render.h:195`).
    pub scene_mem: *mut c_void,
    /// `&GMem`: `FMemStack*` (`CORE_API extern FMemStack GMem`, `Core/Inc/Core.h:539`).
    pub gmem: *mut c_void,
    /// `&URender::VectorMem`: `FMemStack*` (`Render/Inc/Render.h:452`, C++-owned).
    pub vector_mem: *mut c_void,
    /// `&URender::DynamicsCache`: `TArray<URender::FDynamicsCache>*`
    /// (`Render/Inc/Render.h:445`, C++-owned; indexed by `iNode`).
    pub dynamics_cache: *mut c_void,
    /// `&URender::NumDynLightSurfs`: `INT*` (`Render/Inc/Render.h:375`, C++-owned).
    pub num_dyn_light_surfs: *mut c_void,
    /// `&URender::NumDynLightLeaves`: `INT*` (`Render/Inc/Render.h:376`, C++-owned).
    pub num_dyn_light_leaves: *mut c_void,
    /// `&URender::MaxSurfLights`: `INT*` (`Render/Inc/Render.h:377`, C++-owned).
    pub max_surf_lights: *mut c_void,
    /// `&URender::MaxLeafLights`: `INT*` (`Render/Inc/Render.h:378`, C++-owned).
    pub max_leaf_lights: *mut c_void,
    /// `URender::DynLightSurfs`: `INT[MAX_DYN_LIGHT_SURFS]` (2048) array base
    /// (`Render/Inc/Render.h:373,379`, C++-owned). Same address as `&DynLightSurfs[0]`.
    pub dyn_light_surfs: *mut c_void,
    /// `URender::DynLightLeaves`: `INT[MAX_DYN_LIGHT_LEAVES]` (1024) array base
    /// (`Render/Inc/Render.h:374,380`, C++-owned).
    pub dyn_light_leaves: *mut c_void,
    /// `&URender::SurfLights`: `FActorLink***` (`Render/Inc/Render.h:381`, C++-owned;
    /// `appRealloc`'d, so read through the address).
    pub surf_lights: *mut c_void,
    /// `&URender::LeafLights`: `FVolActorLink***` (`Render/Inc/Render.h:382`, C++-owned;
    /// `appRealloc`'d, so read through the address).
    pub leaf_lights: *mut c_void,
}
