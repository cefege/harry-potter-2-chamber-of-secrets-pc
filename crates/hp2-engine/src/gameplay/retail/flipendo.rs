//! Frozen HChar ABI and exact native-call/reentry ordering for authored Flipendo.

use crate::gameplay::flipendo::{self, FlipendoTuning};
use hp2_abi::{
    FVector,
    engine::generated::{UFunction, UObject},
};
use hp2_core::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    script_aot::{Args, Frame, FunctionScope, rd, rd_bool, wr},
    script_call::NativeCall,
};

// These offsets and native IDs belong to the generated descriptor's validated
// retail schema, not to the authored policy. Call storage remains Frame-owned.
const LOCATION: usize = 396;
const VELOCITY: usize = 444;
const PLAYER_HARRY: usize = 1912;
const PUSHABLE: usize = 2328;
const HORIZONTAL_FORCE: usize = 2332;
const VERTICAL_FORCE: usize = 2336;
const SET_PHYSICS: u16 = 3970;
const MULTIPLY_VECTOR: u16 = 212;
const NORMAL_VECTOR: u16 = 226;
const SUBTRACT_VECTOR: u16 = 216;

pub(crate) struct Target<'a, 'c> {
    frame: Frame<'a, FunctionScope<'a, 'c>>,
    tuning: FlipendoTuning,
}

impl<'a, 'c> Target<'a, 'c> {
    /// # Safety
    /// Only the common call owner's validated binding entry may construct this
    /// target. Receiver, parameter/local storage and reflected fields must match
    /// the generated frozen descriptor for HChar.HandleSpellFlipendo.
    unsafe fn new(
        access: CoreAccess<'a>,
        object: *mut UObject,
        function: *mut UFunction,
        call: &'a mut NativeCall<'c>,
    ) -> RuntimeResult<Self> {
        let tuning = access
            .owner_context::<crate::core_owner::EngineState>()
            .ok_or_else(|| RuntimeError::new("Flipendo requires its Engine owner"))?
            .flipendo_tuning;
        // SAFETY: the validated entry supplies the original call owner's storage.
        Ok(Self { frame: unsafe { Frame::enter(access, object, function, call) }, tuning })
    }

    pub(crate) fn notify_parent(&self) -> RuntimeResult<()> {
        let f = &self.frame;
        f.step()?;
        // SAFETY: exact superclass identity and parameter offsets are validated
        // by the generated signature; invoke roots storage across callbacks.
        unsafe {
            (|| {
                let callee = f.resolve_exact(f.object, "HGame.HPawn.HandleSpellFlipendo")?;
                let _ = f.invoke::<_, 24, 4>(
                    callee,
                    f.object,
                    5,
                    16,
                    None,
                    |a| {
                        f.note("spell");
                        a.object(rd::<*mut UObject>(f.local(0)))?;
                        f.note("vHitLocation");
                        a.vector(rd::<FVector>(f.local(8)))?;
                        Ok(())
                    },
                    |r, _| rd::<u32>(r) & 1 != 0,
                )?;
                Ok(())
            })()
            .map_err(|error| f.operand_error(28, error).with_context("stepping Core VM bytecode"))
        }
    }

    pub(crate) fn is_pushable(&self) -> RuntimeResult<bool> {
        let f = &self.frame;
        f.step()?;
        let field = f.lv(f.field_of(f.object, PUSHABLE), "bFlipPushable", 1);
        // SAFETY: descriptor validation includes the packed boolean word/mask.
        Ok(unsafe { rd_bool(field.addr, 1) })
    }

    pub(crate) fn enter_falling_physics(&self) -> RuntimeResult<()> {
        let f = &self.frame;
        f.step()?;
        // SAFETY: native resolution validates SetPhysics' original one-byte ABI.
        unsafe {
            (|| {
                let callee = f.resolve_native(SET_PHYSICS)?;
                f.invoke::<_, 1, 0>(callee, f.object, 30, 33, None, |a| a.byte(2), |_, _| ())
            })()
            .map_err(|error| error.with_context("stepping Core VM bytecode"))
        }
    }

    // Build the multiply argument inside its rooted call, and likewise the
    // normal/subtract arguments. Native callbacks may mutate every source field;
    // hoisting any read changes observable behavior.
    fn push_arguments(&self, args: &mut Args<'a>) -> RuntimeResult<()> {
        let f = &self.frame;
        // SAFETY: all three native signatures and stack bounds are frozen facts;
        // fields are read only after the preceding synchronous call returns.
        unsafe {
            let normal = f.resolve_native(NORMAL_VECTOR)?;
            let direction = f.invoke::<_, 24, 12>(
                normal,
                f.object,
                41,
                63,
                None,
                |a| {
                    let subtract = f.resolve_native(SUBTRACT_VECTOR)?;
                    let delta = f.invoke::<_, 36, 12>(
                        subtract,
                        f.object,
                        42,
                        62,
                        None,
                        |a| {
                            f.note("Location");
                            a.vector(rd::<FVector>(f.field_of(f.object, LOCATION)))?;
                            let harry_location = (|| {
                                f.note("PlayerHarry");
                                let harry = rd::<*mut UObject>(f.field_of(f.object, PLAYER_HARRY));
                                if harry.is_null() {
                                    f.none_context(53)?;
                                    f.note("");
                                    Ok(FVector { x: 0.0, y: 0.0, z: 0.0 })
                                } else {
                                    f.note("Location");
                                    Ok(rd::<FVector>(f.field_of(harry, LOCATION)))
                                }
                            })()
                            .map_err(|error| f.operand_error(25, error))?;
                            a.vector(harry_location)
                        },
                        |r, _| rd::<FVector>(r),
                    )?;
                    a.vector(delta)
                },
                |r, _| rd::<FVector>(r),
            )?;
            args.vector(direction)?;
            f.note("fFlipPushForceXY");
            let force = rd::<f32>(f.field_of(f.object, HORIZONTAL_FORCE));
            args.float(if self.tuning.horizontal_scale == 1.0 {
                force
            } else {
                force * self.tuning.horizontal_scale
            })
        }
    }

    pub(crate) fn push_away_from_harry(&self) -> RuntimeResult<()> {
        let f = &self.frame;
        f.step()?;
        // SAFETY: Velocity is a live constructed vector validated by the receiver
        // schema. Forwarding its destination preserves partial writes on error.
        unsafe {
            (|| {
                let velocity = f.lv(f.field_of(f.object, VELOCITY), "Velocity", 0);
                let multiply = f.resolve_native(MULTIPLY_VECTOR)?;
                f.invoke_into::<28, 12>(
                    multiply,
                    f.object,
                    40,
                    69,
                    None,
                    velocity.addr,
                    12,
                    "Core.StructProperty",
                    Some("Core.Object.Vector"),
                    |args| self.push_arguments(args),
                )
            })()
            .map_err(|error| f.operand_error(15, error).with_context("stepping Core VM bytecode"))
        }
    }

    pub(crate) fn apply_vertical_force(&self) -> RuntimeResult<()> {
        let f = &self.frame;
        f.step()?;
        let velocity = f.lv(f.field_of(f.object, VELOCITY), "Velocity", 0);
        let z = f.lv(velocity.addr.wrapping_add(8), "Z", 0);
        f.note("fFlipPushForceZ");
        // SAFETY: validated receiver fields; read occurs after multiply returns.
        unsafe {
            let force = rd::<f32>(f.field_of(f.object, VERTICAL_FORCE));
            wr(
                z.addr,
                if self.tuning.vertical_scale == 1.0 { force } else { force * self.tuning.vertical_scale },
            );
        }
        Ok(())
    }

    fn finish(&mut self, result: bool) -> RuntimeResult<()> {
        self.frame.step()?;
        self.frame
            .ret_bool(result)
            .map_err(|error| self.frame.operand_error(39, error).with_context("stepping Core VM bytecode"))
    }
}

/// # Safety
/// Entry is installed only with the generated frozen metadata descriptor; the
/// common call owner must validate receiver/layout and retain call roots.
pub(crate) unsafe fn entry(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    // SAFETY: forwarded common binding-entry contract, confined to this adapter.
    let mut target = unsafe { Target::new(access, object, function, call)? };
    let result = flipendo::handle(&mut target)?;
    target.finish(result)
}
