use super::*;
use std::cell::{Cell, RefCell};

#[repr(C)]
struct TestPoly {
    header: hp2_abi::render_scene::FSavedPoly,
    points: [*mut hp2_abi::render_particle::FTransform; 1],
}

struct SurfaceHost {
    surf: *mut FBspSurf,
    info: *mut FSurfaceInfo,
    facet: *mut FSurfaceFacet,
    flags: u32,
    lumos_on: bool,
    complex: RefCell<Vec<(u32, i32)>>,
}
impl DrawOps for SurfaceHost {
    unsafe fn push(&self, _: usize) -> Result<*mut u8> {
        Err(RenderError)
    }
    unsafe fn call(
        &self,
        op: DrawOperation,
        _: *mut FSceneNode,
        p: &mut Hp2ScenePipelineDrawPacket,
    ) -> Result {
        match op {
            DrawOperation::Surface => {
                p.p[0] = self.surf.cast();
                p.p[1] = self.info.cast();
                p.p[2] = self.facet.cast();
            }
            DrawOperation::Lumos => match p.n[5] {
                0 => {
                    p.n[0] = self.flags as i32;
                    p.n[1] = 1;
                }
                1 => p.n[3] = 1,
                2 => {
                    p.n[4] = i32::from(self.lumos_on);
                    p.f[0] = 512.0;
                }
                _ => panic!("unexpected Lumos query"),
            },
            DrawOperation::Distance => p.f[0] = 204.8,
            DrawOperation::Complex => self.complex.borrow_mut().push((p.n[0] as u32, p.n[1])),
            DrawOperation::GetDefaultTexture
            | DrawOperation::Texture
            | DrawOperation::Lock
            | DrawOperation::Unlock
            | DrawOperation::Frame
            | DrawOperation::Transform
            | DrawOperation::HitPush
            | DrawOperation::HitPop
            | DrawOperation::Debug => {}
            _ => panic!("unexpected surface operation: {op:?}"),
        }
        Ok(())
    }
}

fn submitted_surface(flags: u32, lumos_on: bool) -> Vec<(u32, i32)> {
    // The saved polygon has one live tail pointer, as in the real ABI.
    let mut point: hp2_abi::render_particle::FTransform = unsafe { std::mem::zeroed() };
    let mut poly = TestPoly { header: unsafe { std::mem::zeroed() }, points: [&mut point] };
    poly.header.num_pts = 1;
    let mut facet: FSurfaceFacet = unsafe { std::mem::zeroed() };
    facet.polys = &mut poly.header;
    let mut surf: FBspSurf = unsafe { std::mem::zeroed() };
    surf.poly_flags = flags;
    surf.i_light_map = -1;
    let mut info: FSurfaceInfo = unsafe { std::mem::zeroed() };
    info.poly_flags = flags;
    let mut draw: FBspDrawList = unsafe { std::mem::zeroed() };
    let host = SurfaceHost {
        surf: &mut surf,
        info: &mut info,
        facet: &mut facet,
        flags,
        lumos_on,
        complex: RefCell::new(Vec::new()),
    };
    unsafe { surface(&host, std::ptr::null_mut(), &mut draw, 2) }.unwrap();
    host.complex.into_inner()
}

#[test]
fn hardware_surface_submission_preserves_persistent_and_fading_lumos() {
    let marker = super::super::LUMOS | 0x8000 | 8;
    let appear = 0x00200000;
    let activated = super::super::LUMOS_ON;
    let occlude = 0x80000000;
    for lumos_on in [false, true] {
        assert!(submitted_surface(marker | appear, lumos_on).is_empty());
        assert_eq!(
            submitted_surface(marker | appear | activated | occlude, lumos_on),
            vec![(marker | appear | activated, 127)]
        );
        assert_eq!(submitted_surface(marker, lumos_on), vec![(marker | occlude, 0)]);
        // The existing f32 distance calculation truncates this value to 127.
        assert_eq!(
            submitted_surface(marker | activated | occlude, lumos_on),
            vec![(marker | activated, 127)]
        );
    }
}

struct OcclusionHost {
    allocations: RefCell<Vec<Box<[u128]>>>,
    points: [*mut hp2_abi::render_particle::FTransform; 3],
    updates: RefCell<Vec<i32>>,
    span_available: Cell<bool>,
}
impl crate::scene_pipeline::OcclusionOps for OcclusionHost {
    unsafe fn push(
        &self,
        _: *mut c_void,
        bytes: usize,
        _: i32,
        _: u32,
    ) -> std::result::Result<*mut u8, RenderError> {
        let mut allocation = vec![0u128; bytes.div_ceil(16)].into_boxed_slice();
        let pointer = allocation.as_mut_ptr().cast();
        self.allocations.borrow_mut().push(allocation);
        Ok(pointer)
    }
    unsafe fn checked_size(&self, bytes: usize, _: u32) -> std::result::Result<usize, RenderError> {
        Ok(bytes)
    }
    unsafe fn call(
        &self,
        operation: crate::scene_pipeline::OcclusionOperation,
        _: *mut crate::scene_pipeline::Hp2ScenePipelineData,
        p: &mut crate::scene_pipeline::Hp2ScenePipelineArgs,
    ) -> std::result::Result<(), RenderError> {
        use crate::scene_pipeline::OcclusionOperation as O;
        match operation {
            O::InitializeDrawList => unsafe {
                p.pointers[0].cast::<FBspDrawList>().write(std::mem::zeroed())
            },
            O::WarpInfo => {
                p.integers[0] = 0;
                p.pointers[1] = std::ptr::null_mut();
                p.pointers[2] = std::ptr::null_mut();
            }
            O::SkyInfo => p.pointers[0] = std::ptr::null_mut(),
            O::ViewZone => p.integers[0] = 0,
            O::SurfaceVisible => p.integers[0] = 1,
            O::Clip => {
                p.integers[0] = 3;
                p.pointers[0] = self.points.as_ptr().cast_mut().cast();
            }
            O::Raster => {
                p.integers[0] = 1;
                p.integers[1] = 0;
                p.integers[2] = 1;
                p.integers[3] = 0;
                p.integers[4] = 1;
            }
            O::CopySpan => {
                let update = p.integers[0];
                self.updates.borrow_mut().push(update);
                let visible = self.span_available.get();
                if update != 0 && visible {
                    self.span_available.set(false);
                }
                p.integers[0] = visible as i32;
            }
            O::ZoneActor => p.pointers[0] = std::ptr::null_mut(),
            O::ObjectIndex => p.integers[0] = 0,
            O::Statistics
            | O::Snapshot
            | O::AllocateDynamics
            | O::Initialize
            | O::InitializeSpan
            | O::AllocateSpan
            | O::ReleaseSpan => {}
            _ => panic!("unexpected occlusion operation: {operation:?}"),
        }
        Ok(())
    }
}

// CopySpan models one fully overlapping span; traversal and binning are real.
fn occluded_surfaces(flags: &[u32], capabilities: u32) -> (Vec<i32>, Vec<(usize, i32, u32)>) {
    use crate::scene_pipeline::{self as scene, Hp2ScenePipelineData};
    let mut point: hp2_abi::render_particle::FTransform = unsafe { std::mem::zeroed() };
    let host = OcclusionHost {
        allocations: RefCell::new(Vec::new()),
        points: [&mut point; 3],
        updates: RefCell::new(Vec::new()),
        span_available: Cell::new(true),
    };
    let mut node_data: Vec<FBspNode> = (0..flags.len())
        .map(|i| {
            let mut node: FBspNode = unsafe { std::mem::zeroed() };
            node.plane.x = 1.0;
            node.i_back = -1;
            node.i_front = -1;
            node.i_plane = if i + 1 < flags.len() { (i + 1) as i32 } else { -1 };
            node.i_surf = i as i32;
            node.i_render_bound = -1;
            node.i_collision_bound = -1;
            node.num_vertices = 3;
            node
        })
        .collect();
    let mut surf_data: Vec<FBspSurf> = flags
        .iter()
        .map(|&flags| {
            let mut surf: FBspSurf = unsafe { std::mem::zeroed() };
            surf.poly_flags = flags;
            surf
        })
        .collect();
    let mut nodes: TArrayRaw = unsafe { std::mem::zeroed() };
    nodes.data = node_data.as_mut_ptr().cast();
    nodes.array_num = flags.len() as i32;
    nodes.array_max = nodes.array_num;
    let mut surfs: TArrayRaw = unsafe { std::mem::zeroed() };
    surfs.data = surf_data.as_mut_ptr().cast();
    surfs.array_num = flags.len() as i32;
    surfs.array_max = surfs.array_num;
    let mut dyn_cache: Vec<FDynamicsCache> =
        (0..flags.len()).map(|_| unsafe { std::mem::zeroed() }).collect();
    let mut dynamics: TArrayRaw = unsafe { std::mem::zeroed() };
    dynamics.data = dyn_cache.as_mut_ptr().cast();
    dynamics.array_num = flags.len() as i32;
    dynamics.array_max = dynamics.array_num;
    let mut zones: [FZoneProperties; 64] = unsafe { std::mem::zeroed() };
    let mut span: hp2_abi::render_span::FSpanBuffer = unsafe { std::mem::zeroed() };
    span.valid_lines = 1;
    let mut frame: FSceneNode = unsafe { std::mem::zeroed() };
    frame.coords.origin.x = 2.0;
    frame.span = &mut span;
    let mut volumetric: *mut FVolActorLink = std::ptr::null_mut();
    let mut stamp = 0u32;
    let mut nodes_draw = 0u32;
    let mut polys_draw = 0u32;
    let mut data: Hp2ScenePipelineData = unsafe { std::mem::zeroed() };
    data.frame = (&mut frame as *mut FSceneNode).cast();
    data.nodes = (&mut nodes as *mut TArrayRaw).cast();
    data.surfs = (&mut surfs as *mut TArrayRaw).cast();
    data.dynamics = (&mut dynamics as *mut TArrayRaw).cast();
    data.zones = zones.as_mut_ptr().cast();
    data.first_volumetric = (&mut volumetric as *mut *mut FVolActorLink).cast();
    data.stamp = &mut stamp;
    data.nodes_draw = &mut nodes_draw;
    data.polys_draw = &mut polys_draw;
    data.capabilities = capabilities;
    unsafe { scene::occlude_bsp_with(&mut data, &host) }.unwrap();
    let mut drawn = Vec::new();
    for bin in 0..3 {
        let mut entry = frame.draw[bin];
        while !entry.is_null() {
            unsafe {
                drawn.push((bin, (*entry).i_surf, (*entry).poly_flags));
                entry = (*entry).next;
            }
        }
    }
    (host.updates.into_inner(), drawn)
}

fn occluded_surface(flags: u32, capabilities: u32) -> (Vec<i32>, Option<(usize, u32)>) {
    let (updates, drawn) = occluded_surfaces(&[flags], capabilities);
    (updates, drawn.first().map(|&(bin, _, flags)| (bin, flags)))
}

#[test]
fn texture_or_extra_flags_can_prevent_occlusion_promotion() {
    use crate::scene_pipeline::{LUMOS, LUMOS_ENABLED, LUMOS_ON, PLAYER, occlusion_surface_flags};
    let caps = PLAYER | LUMOS_ENABLED;
    let marker = LUMOS | 0x8000 | 8;
    for added in [LUMOS_ON, 0x00200000, 1, 2, 4, 0x80, 0x10000000] {
        assert_eq!(occlusion_surface_flags(marker, marker | added, caps), marker | added);
    }
}

#[test]
fn overlapping_bsp_surfaces_respect_span_update_and_traversal_order() {
    use crate::scene_pipeline::{LUMOS, LUMOS_ENABLED, LUMOS_ON, PLAYER};
    let caps = PLAYER | LUMOS_ENABLED;
    let inactive = LUMOS | 0x8000 | 8;
    let active = inactive | LUMOS_ON;
    let backing = 0x8000 | 8;
    let (updates, draws) = occluded_surfaces(&[inactive, backing], caps);
    assert_eq!(updates, vec![1, 1]);
    assert_eq!(draws, vec![(1, 0, inactive)]);
    let (updates, draws) = occluded_surfaces(&[active, backing], caps);
    assert_eq!(updates, vec![0, 1]);
    assert_eq!(draws, vec![(1, 1, backing), (2, 0, active)]);
    for lumos in [inactive, active] {
        let (updates, draws) = occluded_surfaces(&[backing, lumos], caps);
        assert_eq!(updates[0], 1);
        assert_eq!(draws, vec![(1, 0, backing)]);
    }
}

#[test]
fn bsp_occlusion_promotes_only_inactive_opaque_disappearing_surfaces() {
    use crate::scene_pipeline::{EDITOR, LUMOS_ENABLED, LUMOS_ON, PLAYER, SPAN};
    let marker = super::super::LUMOS | 0x8000 | 8;
    let caps = PLAYER | LUMOS_ENABLED;
    let (updates, draw) = occluded_surface(marker, caps);
    assert_eq!(updates, vec![1]);
    assert_eq!(draw, Some((1, marker)), "draw flags must retain the Lumos marker");
    for flags in [
        marker | 0x00200000,
        marker | LUMOS_ON,
        marker | 1,
        marker | 2,
        marker | 4,
        marker | 0x80,
        marker | 0x10000000,
        marker & !0x00800000,
    ] {
        let (updates, draw) = occluded_surface(flags, caps);
        // Without PLAYER_CTRL the existing poly mask clears INV before
        // storing draw flags; it must still prevent Lumos promotion.
        assert_eq!(updates, vec![0], "flags {flags:#x}");
        assert_eq!(draw, Some((2, flags & !1)));
    }
    for capabilities in [LUMOS_ENABLED, PLAYER, caps | EDITOR, caps | SPAN] {
        let (updates, draw) = occluded_surface(marker, capabilities);
        assert_eq!(updates, vec![0], "capabilities {capabilities:#x}");
        assert_eq!(draw, Some((2, marker)));
    }
}

struct Host {
    is_player: bool,
    state_calls: Cell<u32>,
}
impl DrawOps for Host {
    unsafe fn push(&self, _: usize) -> Result<*mut u8> {
        Err(RenderError)
    }
    unsafe fn call(
        &self,
        op: DrawOperation,
        _: *mut FSceneNode,
        p: &mut Hp2ScenePipelineDrawPacket,
    ) -> Result {
        assert!(op == LUMOS);
        match p.n[5] {
            1 => p.n[3] = i32::from(self.is_player),
            2 => {
                self.state_calls.set(self.state_calls.get() + 1);
                if p.n[3] != 0 {
                    p.n[4] = 1;
                    p.f[0] = 512.0;
                }
            }
            _ => panic!("unexpected lumos query"),
        }
        Ok(())
    }
}

#[test]
fn unactivated_appearing_surface_is_the_only_hardware_skip() {
    let marker = super::super::LUMOS;
    let appear = 0x00200000;
    let activated = super::super::LUMOS_ON;
    assert!(pending_lumos_appear(marker | appear));
    assert!(pending_lumos_appear(marker | appear | 0x8000 | 8));
    assert!(!pending_lumos_appear(marker | appear | activated));
    assert!(!pending_lumos_appear(marker));
    assert!(!pending_lumos_appear(marker | activated));
    assert!(!pending_lumos_appear(appear | 0x40));
    assert!(!pending_lumos_appear(appear | 0x00800000));
    assert!(!pending_lumos_appear(appear));
}

#[test]
fn lumos_state_query_preserves_player_identity() {
    let host = Host { is_player: true, state_calls: Cell::new(0) };
    let state = unsafe { lumos_player(&host, std::ptr::null_mut()) }.unwrap().unwrap();
    assert_eq!(state.n[4], 1);
    assert_eq!(state.f[0], 512.0);
    assert_eq!(host.state_calls.get(), 1);
    let nonplayer = Host { is_player: false, state_calls: Cell::new(0) };
    assert!(unsafe { lumos_player(&nonplayer, std::ptr::null_mut()) }.unwrap().is_none());
    assert_eq!(nonplayer.state_calls.get(), 0);
}
