//! `ScreenActorsOps` for the Core load-map operations: the travelling and persistent
//! actor screening leaves.

use super::*;

impl crate::level::ScreenActorsOps for CoreScreenActorsOps<'_> {
    type Error = RuntimeError;
    unsafe fn screen_trace(
        &self,
        event: &'static str,
        actor: *mut std::ffi::c_void,
        text: *mut std::ffi::c_void,
        value: i32,
    ) {
        game_state_trace(event, || {
            // The callback can destroy the actor. Never dereference it on return.
            let name = if actor.is_null() || event == "resolve_end" {
                None
            } else {
                Some(unsafe { self.access.object_full_name(actor.cast()) }.map_err(|error| error.to_string()))
            };
            let units =
                if text.is_null() { None } else { Some(string_units(unsafe { &*text.cast::<TArrayRaw>() })) };
            format!(
                "level={:p} actor={actor:p} name_utf32={name:?} text_utf32={units:?} value={value}",
                self.level
            )
        });
    }
    unsafe fn actors_num(&self, level: *mut std::ffi::c_void) -> RuntimeResult<i32> {
        unsafe { crate::level_owner::actor_count(level.cast()) }
    }
    unsafe fn actors_get(
        &self,
        level: *mut std::ffi::c_void,
        index: i32,
    ) -> RuntimeResult<*mut std::ffi::c_void> {
        unsafe { Ok(crate::level_owner::actor_at(level.cast(), index).cast()) }
    }
    unsafe fn actor_is_player(&self, actor: *mut std::ffi::c_void) -> RuntimeResult<i32> {
        if actor.is_null() {
            return Ok(0);
        }
        let pawn = self.access.native_class("Engine.Pawn")?;
        let result = unsafe {
            crate::actor::is_player_with(actor.cast(), |candidate, _| {
                Ok(hp2_core::object_model::is_a(candidate, pawn.cast()))
            })
        }
        .map_err(|_| RuntimeError::new("Failed to resolve AActor::IsPlayer class"))?;
        Ok(i32::from(result))
    }
    unsafe fn fstring_caps(
        &self,
        dst: *mut std::ffi::c_void,
        src: *mut std::ffi::c_void,
    ) -> RuntimeResult<()> {
        let units = uppercase_units(&string_units(unsafe { &*src.cast::<TArrayRaw>() }));
        let mut units = units;
        units.push(0);
        unsafe { self.access.assign_fstring(dst.cast(), &units) }
    }
    unsafe fn pawn_current_game_state(
        &self,
        pawn: *mut std::ffi::c_void,
    ) -> RuntimeResult<*mut std::ffi::c_void> {
        Ok(unsafe {
            ptr::addr_of_mut!((*pawn.cast::<hp2_abi::engine::generated::APlayerPawn>()).current_game_state)
                .cast()
        })
    }
    unsafe fn fstring_eq_chars(&self, text: *mut std::ffi::c_void, chars: *const u32) -> RuntimeResult<i32> {
        let value = string_units(unsafe { &*text.cast::<TArrayRaw>() })
            .into_iter()
            .take_while(|u| *u != 0)
            .collect::<Vec<_>>();
        Ok(i32::from(value == read_units(chars)))
    }
    unsafe fn pawn_game_state_master_list(
        &self,
        pawn: *mut std::ffi::c_void,
    ) -> RuntimeResult<*mut std::ffi::c_void> {
        Ok(unsafe {
            ptr::addr_of_mut!(
                (*pawn.cast::<hp2_abi::engine::generated::APlayerPawn>()).game_state_master_list
            )
            .cast()
        })
    }
    unsafe fn fstring_instr_fstring(
        &self,
        text: *mut std::ffi::c_void,
        sub: *mut std::ffi::c_void,
    ) -> RuntimeResult<i32> {
        let a = string_units(unsafe { &*text.cast::<TArrayRaw>() })
            .into_iter()
            .take_while(|u| *u != 0)
            .collect::<Vec<_>>();
        let b = string_units(unsafe { &*sub.cast::<TArrayRaw>() })
            .into_iter()
            .take_while(|u| *u != 0)
            .collect::<Vec<_>>();
        Ok(find_units(&a, &b).map_or(-1, |i| i as i32))
    }
    unsafe fn screen_invalid_state(&self, pawn: *mut std::ffi::c_void) -> RuntimeResult<()> {
        let category = self.access.intern_str("Log", FindName::Add)?;
        let text = if pawn.is_null() {
            "**** Can't find a valid player!!!! "
        } else {
            "**** Caution: The player pawn has an Invalid CurrentGameState for this package Load."
        };
        self.access.emit_log(category, &text.chars().map(u32::from).collect::<Vec<_>>())
    }
    unsafe fn fstring_assign_chars(
        &self,
        dst: *mut std::ffi::c_void,
        chars: *const u32,
    ) -> RuntimeResult<()> {
        let mut units = read_units(chars);
        units.push(0);
        unsafe { self.access.assign_fstring(dst.cast(), &units) }
    }
    unsafe fn actor_group_chars(&self, actor: *mut std::ffi::c_void) -> RuntimeResult<*const u32> {
        let name = self.access.intern_str("Group", FindName::Find)?;
        let property_class = self.access.native_class("Property")?;
        let field =
            unsafe { self.access.find_field((*actor.cast::<UObject>()).class.cast(), name, property_class) };
        if field.is_null() {
            return Err(RuntimeError::new("Actor.Group property is missing during state screening"));
        }
        let offset = unsafe { (*field.cast::<hp2_abi::engine::generated::UProperty>()).offset };
        if offset < 0 {
            return Err(RuntimeError::new("Negative Actor.Group property offset"));
        }
        let fname = unsafe {
            actor
                .cast::<u8>()
                .add(offset as usize)
                .cast::<hp2_abi::engine::generated::FName>()
                .read_unaligned()
        };
        let mut text = self.access.name_text(fname.index)?;
        if text.last() != Some(&0) {
            text.push(0);
        }
        let mut storage = self.group_storage.borrow_mut();
        storage.push(text);
        Ok(storage.last().unwrap().as_ptr())
    }
    unsafe fn actor_exclude_game_states(
        &self,
        actor: *mut std::ffi::c_void,
    ) -> RuntimeResult<*mut std::ffi::c_void> {
        Ok(unsafe { ptr::addr_of_mut!((*actor.cast::<AActor>()).exclude_game_states).cast() })
    }
    unsafe fn fstring_len(&self, text: *mut std::ffi::c_void) -> RuntimeResult<i32> {
        Ok(string_units(unsafe { &*text.cast::<TArrayRaw>() }).into_iter().take_while(|u| *u != 0).count()
            as i32)
    }
    unsafe fn exclude_caps_contains(
        &self,
        exclude: *mut std::ffi::c_void,
        state: *mut std::ffi::c_void,
    ) -> RuntimeResult<i32> {
        let text = unsafe { ptr::read_unaligned(exclude.cast::<TArrayRaw>()) };
        if text.num < 0 || (text.num > 0 && text.data.is_null()) {
            return Err(RuntimeError::new("Invalid Actor.ExcludeGameStates"));
        }
        // ExcludeGameStates is one FString, not an array of strings. The
        // screening policy has already uppercased the current game state.
        let excluded = if text.num == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(text.data.cast::<u32>(), text.num as usize) }
        };
        let state = unsafe { &*state.cast::<TArrayRaw>() };
        let wanted = if state.num <= 0 || state.data.is_null() {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(state.data.cast::<u32>(), state.num as usize) }
        };
        let wanted = &wanted[..wanted.iter().position(|unit| *unit == 0).unwrap_or(wanted.len())];
        Ok(i32::from(contains_units(&uppercase_units(excluded), wanted)))
    }
    unsafe fn fstring_instr_chars(
        &self,
        text: *mut std::ffi::c_void,
        chars: *const u32,
    ) -> RuntimeResult<i32> {
        let text = string_units(unsafe { &*text.cast::<TArrayRaw>() })
            .into_iter()
            .take_while(|u| *u != 0)
            .collect::<Vec<_>>();
        Ok(find_units(&text, &read_units(chars)).map_or(-1, |i| i as i32))
    }
    unsafe fn is_editor(&self) -> RuntimeResult<i32> {
        Ok(i32::from(self.access.process_mode().is_editor))
    }
    unsafe fn actor_set_hidden_ed(&self, actor: *mut std::ffi::c_void, value: i32) -> RuntimeResult<()> {
        unsafe {
            (*actor.cast::<AActor>()).set_b_hidden_ed(value != 0);
        }
        Ok(())
    }
    unsafe fn fstring_mid(
        &self,
        dst: *mut std::ffi::c_void,
        src: *mut std::ffi::c_void,
        start: i32,
        count: i32,
    ) -> RuntimeResult<()> {
        let units = string_units(unsafe { &*src.cast::<TArrayRaw>() })
            .into_iter()
            .take_while(|u| *u != 0)
            .collect::<Vec<_>>();
        let begin = (start.max(0) as usize).min(units.len());
        let end = begin.saturating_add(count.max(0) as usize).min(units.len());
        let mut output = units[begin..end].to_vec();
        output.push(0);
        unsafe { self.access.assign_fstring(dst.cast(), &output) }
    }
    unsafe fn pawn_game_state_token_len(&self, pawn: *mut std::ffi::c_void) -> RuntimeResult<i32> {
        Ok(unsafe { (*pawn.cast::<hp2_abi::engine::generated::APlayerPawn>()).game_state_token_len })
    }
    unsafe fn fstring_eq_fstring(
        &self,
        first: *mut std::ffi::c_void,
        second: *mut std::ffi::c_void,
    ) -> RuntimeResult<i32> {
        let a = string_units(unsafe { &*first.cast::<TArrayRaw>() }).into_iter().take_while(|u| *u != 0);
        let b = string_units(unsafe { &*second.cast::<TArrayRaw>() }).into_iter().take_while(|u| *u != 0);
        Ok(i32::from(a.eq(b)))
    }
    unsafe fn actor_set_in_current_game_state(
        &self,
        actor: *mut std::ffi::c_void,
        value: i32,
    ) -> RuntimeResult<()> {
        unsafe {
            (*actor.cast::<AActor>()).set_b_in_current_game_state(value != 0);
        }
        Ok(())
    }
    unsafe fn actor_event_on_resolve_game_state(&self, actor: *mut std::ffi::c_void) -> RuntimeResult<()> {
        unsafe {
            self.access.execute_named_event(actor.cast(), "OnResolveGameState")?;
        }
        Ok(())
    }
    unsafe fn object_get_name(
        &self,
        dst: *mut std::ffi::c_void,
        object: *mut std::ffi::c_void,
    ) -> RuntimeResult<()> {
        let mut name =
            self.access.name_text(i32::from_ne_bytes(unsafe { (*object.cast::<UObject>()).name }))?;
        if name.last() != Some(&0) {
            name.push(0);
        }
        unsafe { self.access.assign_fstring(dst.cast(), &name) }
    }
    unsafe fn screen_invalid_token(
        &self,
        actor_name: *mut std::ffi::c_void,
        token: *mut std::ffi::c_void,
    ) -> RuntimeResult<()> {
        let category = self.access.intern_str("Error", FindName::Add)?;
        let actor = utf32_to_string(&string_units(unsafe { &*actor_name.cast::<TArrayRaw>() }))?;
        let token = utf32_to_string(&string_units(unsafe { &*token.cast::<TArrayRaw>() }))?;
        let message =
            format!("*** GameState ERROR Actor: {actor} has an invalid GameState Token: {token}!!!");
        self.access.emit_log(category, &message.chars().map(u32::from).collect::<Vec<_>>())
    }
}
