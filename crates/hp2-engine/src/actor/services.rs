//! `Hp2ActorServices` leaf wrappers: each native callback checked and its status mapped.

use super::*;

impl Hp2ActorServices {
    pub(super) unsafe fn level_has_hash(&self, level: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe { i32::from(!(*level.cast::<ULevel>()).hash.is_null()) })
    }
    pub(super) unsafe fn level_hash_add_actor(
        &self,
        level: *mut c_void,
        actor: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.level_hash_add_actor)(level, actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn level_hash_remove_actor(
        &self,
        level: *mut c_void,
        actor: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.level_hash_remove_actor)(level, actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_is_a(&self, obj: *const c_void, class_id: u32) -> Result<i32, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.actor_is_a)(obj, class_id, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn level_far_move_actor(
        &self,
        level: *mut c_void,
        actor: *mut c_void,
        dest: *const c_void,
        test: i32,
        no_check: i32,
    ) -> Result<i32, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status =
            unsafe { (self.level_far_move_actor)(level, actor, dest, test, no_check, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn level_move_actor_to_rotation(
        &self,
        level: *mut c_void,
        actor: *mut c_void,
        rot: *const c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.level_move_actor_to_rotation)(level, actor, rot) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(crate) unsafe fn actor_move_smooth(
        &self,
        actor: *mut c_void,
        delta: *const c_void,
    ) -> Result<i32, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.actor_move_smooth)(actor, delta, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(crate) unsafe fn actor_set_physics(&self, actor: *mut c_void, phys: u8) -> Result<(), i32> {
        let status = unsafe { (self.actor_set_physics)(actor, phys) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_bump(&self, actor: *mut c_void, other: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_bump)(actor, other) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_detach(&self, base: *mut c_void, actor: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_detach)(base, actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_attach(&self, base: *mut c_void, actor: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_attach)(base, actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_base_change(&self, actor: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_base_change)(actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_lost_child(
        &self,
        owner: *mut c_void,
        actor: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_lost_child)(owner, actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_gained_child(
        &self,
        owner: *mut c_void,
        actor: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_gained_child)(owner, actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn level_demo_rec_has_server_connection(&self, level: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe {
            let demo_rec_driver = (*level.cast::<ULevel>()).base.demo_rec_driver.cast::<UDemoRecDriver>();
            i32::from(!(*demo_rec_driver).base.server_connection.is_null())
        })
    }
    pub(super) unsafe fn level_viewport0_actor_pri(&self, level: *mut c_void) -> Result<*mut c_void, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.level_viewport0_actor_pri)(level, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn level_net_average_frame_time(&self, level: *mut c_void) -> Result<f32, i32> {
        Ok(unsafe {
            let net_driver = (*level.cast::<ULevel>()).base.net_driver.cast::<UNetDriver>();
            let server_connection = (*net_driver).server_connection.cast::<UNetConnection>();
            (*server_connection).average_frame_time
        })
    }
    pub(super) unsafe fn check_failed(&self, expr: *const c_char, line: i32) -> Result<(), i32> {
        let status = unsafe { (self.check_failed)(expr, line) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_touch(&self, actor: *mut c_void, other: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_touch)(actor, other) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_untouch(
        &self,
        actor: *mut c_void,
        other: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_untouch)(actor, other) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn is_editor(&self) -> Result<i32, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.is_editor)(out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn gcache_flush(&self) -> Result<(), i32> {
        let status = unsafe { (self.gcache_flush)() };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn level_engine_primitive(
        &self,
        level: *mut c_void,
        slot: u8,
    ) -> Result<*mut c_void, i32> {
        Ok(unsafe {
            let engine = (*level.cast::<ULevel>()).base.engine.cast::<UGameEngine>();
            match slot {
                1 => (*engine).o_cylinder,
                2 => (*engine).r#box,
                4 => (*engine).oval_cylinder,
                5 => (*engine).o_oval_cylinder,
                _ => (*engine).cylinder,
            }
        })
    }
    pub(super) unsafe fn primitive_validate_actor(
        &self,
        prim: *mut c_void,
        actor: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.primitive_validate_actor)(prim, actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn level_begun_play(&self, level_info: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe { i32::from((*level_info.cast::<ALevelInfo>()).b_begun_play()) })
    }
    pub(super) unsafe fn uobject_process_event(
        &self,
        obj: *mut c_void,
        func: *mut c_void,
        parms: *mut c_void,
        result: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.uobject_process_event)(obj, func, parms, result) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn uobject_destroy(&self, obj: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.uobject_destroy)(obj) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn render_interface_destroy(&self, ri: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.render_interface_destroy)(ri) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn object_conditional_destroy(&self, obj: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.object_conditional_destroy)(obj) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn object_set_transactional(&self, obj: *mut c_void) -> Result<(), i32> {
        unsafe {
            (*obj.cast::<UObject>()).object_flags |= RF_TRANSACTIONAL;
        }
        Ok(())
    }
    pub(super) unsafe fn actor_class_is_localized(&self, actor: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe {
            let class = (*actor.cast::<UObject>()).class.cast::<UClass>();
            i32::from((*class).class_flags & CLASS_LOCALIZED != 0)
        })
    }
    pub(super) unsafe fn actor_load_localized(&self, actor: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_load_localized)(actor) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn uobject_post_load(&self, obj: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.uobject_post_load)(obj) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn model_polys(&self, model: *mut c_void) -> Result<*mut c_void, i32> {
        Ok(unsafe { (*model.cast::<UModel>()).polys })
    }
    pub(super) unsafe fn player_actor(&self, player: *mut c_void) -> Result<*mut c_void, i32> {
        Ok(unsafe { (*player.cast::<UPlayer>()).actor })
    }
    pub(super) unsafe fn player_set_actor(&self, player: *mut c_void, actor: *mut c_void) -> Result<(), i32> {
        unsafe {
            (*player.cast::<UPlayer>()).actor = actor;
        }
        Ok(())
    }
    pub(super) unsafe fn actor_event_possess(&self, pawn: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_event_possess)(pawn) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn actor_log_possessed(&self, pawn: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.actor_log_possessed)(pawn) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn mesh_collision_extent(
        &self,
        mesh: *mut c_void,
        actor: *mut c_void,
        out: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.mesh_collision_extent)(mesh, actor, out) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn brush_collision_extent(
        &self,
        brush: *mut c_void,
        actor: *mut c_void,
        out: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.brush_collision_extent)(brush, actor, out) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn mesh_render_bounding_box(
        &self,
        mesh: *mut c_void,
        actor: *mut c_void,
        exact: i32,
        out: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.mesh_render_bounding_box)(mesh, actor, exact, out) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn brush_render_bounding_box_coords(
        &self,
        brush: *mut c_void,
        actor: *mut c_void,
        exact: i32,
        out: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.brush_render_bounding_box_coords)(brush, actor, exact, out) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn object_set_debug_serialize(&self, obj: *mut c_void) -> Result<(), i32> {
        unsafe {
            (*obj.cast::<UObject>()).object_flags |= RF_DEBUG_SERIALIZE;
        }
        Ok(())
    }
    pub(super) unsafe fn object_class(&self, obj: *mut c_void) -> Result<*mut c_void, i32> {
        Ok(unsafe { (*obj.cast::<UObject>()).class })
    }
    pub(super) unsafe fn class_is_uclass_static(&self, cls: *mut c_void) -> Result<i32, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.class_is_uclass_static)(cls, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn archive_preload(&self, ar: *mut c_void, obj: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.archive_preload)(ar, obj) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn archive_is_loading(&self, ar: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe { i32::from((*ar.cast::<FArchive>()).ar_is_loading != 0) })
    }
    pub(super) unsafe fn archive_is_saving(&self, ar: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe { i32::from((*ar.cast::<FArchive>()).ar_is_saving != 0) })
    }
    pub(super) unsafe fn archive_is_trans(&self, ar: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe { i32::from((*ar.cast::<FArchive>()).ar_is_trans != 0) })
    }
    pub(super) unsafe fn object_serialize_tagged_persistent(
        &self,
        obj: *mut c_void,
        ar: *mut c_void,
    ) -> Result<(), i32> {
        let status = unsafe { (self.object_serialize_tagged_persistent)(obj, ar) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn object_serialize_bin(&self, obj: *mut c_void, ar: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.object_serialize_bin)(obj, ar) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn object_properties_size(&self, obj: *mut c_void) -> Result<usize, i32> {
        Ok(unsafe {
            let class = (*obj.cast::<UObject>()).class.cast::<UClass>();
            (*class).properties_size as usize
        })
    }
    pub(super) unsafe fn archive_count_bytes(&self, ar: *mut c_void, size: usize) -> Result<(), i32> {
        let status = unsafe { (self.archive_count_bytes)(ar, size) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn trace_line_texture_hit(
        &self,
        actor: *mut c_void,
        trace_end: *const c_void,
        trace_start: *const c_void,
        out_location: *mut c_void,
    ) -> Result<*mut c_void, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe {
            (self.trace_line_texture_hit)(actor, trace_end, trace_start, out_location, out.as_mut_ptr())
        };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn actor_x_level_model(&self, actor: *mut c_void) -> Result<*mut c_void, i32> {
        Ok(unsafe { (*(*actor.cast::<AActor>()).x_level.cast::<ULevel>()).model })
    }
    pub(super) unsafe fn bsp_surf_texture(&self, surf: *mut c_void) -> Result<*mut c_void, i32> {
        Ok(unsafe { (*surf.cast::<FBspSurf>()).texture })
    }
    pub(super) unsafe fn bsp_surf_poly_flags(&self, surf: *mut c_void) -> Result<u32, i32> {
        Ok(unsafe { (*surf.cast::<FBspSurf>()).poly_flags })
    }
    pub(super) unsafe fn texture_poly_flags(&self, texture: *mut c_void) -> Result<u32, i32> {
        Ok(unsafe { (*texture.cast::<UTexture>()).poly_flags })
    }
    pub(super) unsafe fn bsp_surf_decal_count(&self, surf: *mut c_void) -> Result<i32, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.bsp_surf_decal_count)(surf, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn bsp_surf_v_normal(&self, surf: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe { (*surf.cast::<FBspSurf>()).v_normal })
    }
    pub(super) unsafe fn bsp_surf_p_base(&self, surf: *mut c_void) -> Result<i32, i32> {
        Ok(unsafe { (*surf.cast::<FBspSurf>()).p_base })
    }
    pub(super) unsafe fn model_vector(&self, model: *mut c_void, index: i32) -> Result<*const c_void, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.model_vector)(model, index, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn model_point(&self, model: *mut c_void, index: i32) -> Result<*const c_void, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.model_point)(model, index, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn bsp_surf_decal(&self, surf: *mut c_void, index: i32) -> Result<*mut c_void, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.bsp_surf_decal)(surf, index, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn decal_vertices(&self, decal: *mut c_void) -> Result<*const c_void, i32> {
        Ok(unsafe { (*decal.cast::<FDecal>()).vertices.as_ptr().cast::<c_void>() })
    }
    pub(super) unsafe fn decal_actor_texture(&self, decal: *mut c_void) -> Result<*mut c_void, i32> {
        Ok(unsafe { (*(*decal.cast::<FDecal>()).actor.cast::<AActor>()).texture })
    }
    pub(super) unsafe fn actor_get_primitive(&self, actor: *mut c_void) -> Result<*mut c_void, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.actor_get_primitive)(actor, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn object_is_valid(&self, obj: *mut c_void) -> Result<i32, i32> {
        let mut out = std::mem::MaybeUninit::uninit();
        let status = unsafe { (self.object_is_valid)(obj, out.as_mut_ptr()) };
        if status != 0 {
            return Err(status);
        }
        Ok(unsafe { out.assume_init() })
    }
    pub(super) unsafe fn actor_end_touch(
        &self,
        actor: *mut c_void,
        other: *mut c_void,
        no_notify: i32,
    ) -> Result<(), i32> {
        let status = unsafe { (self.actor_end_touch)(actor, other, no_notify) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    pub(super) unsafe fn render_interface_remove_root(&self, ri: *mut c_void) -> Result<(), i32> {
        let status = unsafe { (self.render_interface_remove_root)(ri) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
    /// `this->performPhysics(DeltaSeconds)` through the live C++ vtable
    /// (`AActor`/`APawn`/`AInterpolationManager` each override it).
    pub(crate) unsafe fn actor_perform_physics(
        &self,
        actor: *mut c_void,
        delta_seconds: f32,
    ) -> Result<(), i32> {
        let status = unsafe { (self.actor_perform_physics)(actor, delta_seconds) };
        if status != 0 {
            return Err(status);
        }
        Ok(())
    }
}
