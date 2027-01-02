//! Original Cast CFG witnesses; no compiled Cast implementation is installed.
use std::{
    cell::{Cell, RefCell},
    ptr,
};

use super::{Fixture, take_logs};
use hp2_abi::engine::generated::{UFunction, UObject};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CompiledCallPhase, CoreAccess, RuntimeResult, VmObservation},
    rng_private,
};

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static COUNTS: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
    static CALLBACKS: Cell<[*mut UFunction; 3]> = const { Cell::new([ptr::null_mut(); 3]) };
    static EVENTS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static DRAWS: RefCell<Vec<(i32, i32, i32)>> = const { RefCell::new(Vec::new()) };
}
fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    match event {
        VmObservation::FunctionEnter { function, .. } if function == TARGET.get() => {
            let mut counts = COUNTS.get();
            counts[0] += 1;
            COUNTS.set(counts);
        }
        VmObservation::CompiledCall { phase: CompiledCallPhase::FunctionEnter, function, .. }
            if function == TARGET.get() =>
        {
            let mut counts = COUNTS.get();
            counts[1] += 1;
            COUNTS.set(counts);
        }
        VmObservation::Rand { raw, bound, index, .. } => {
            DRAWS.with(|draws| draws.borrow_mut().push((raw, bound, index)))
        }
        _ => {}
    }
    Ok(())
}
unsafe fn capture(
    _: CoreAccess<'_>,
    _: *mut UObject,
    function: *mut UFunction,
    _: *const u8,
    _: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    let index = CALLBACKS
        .get()
        .iter()
        .position(|candidate| *candidate == function)
        .expect("selected downstream void callback");
    EVENTS.with(|events| events.borrow_mut().push(index));
    Ok(ScriptPreCallDecision::Consume)
}
// Observe the real canonical PlaySound policy through its player-facing
// subtitle callback, not the legacy GNatives table. Restore the prior option.
struct SubtitleMode<'a>(CoreAccess<'a>, bool);
impl<'a> SubtitleMode<'a> {
    fn enabled(access: CoreAccess<'a>) -> Self {
        let mode = Self(access, crate::ui_accessibility::always_subtitles(access));
        crate::ui_accessibility::set_always_subtitles(access, true).expect("enable real subtitle policy");
        mode
    }
}
impl Drop for SubtitleMode<'_> {
    fn drop(&mut self) {
        crate::ui_accessibility::set_always_subtitles(self.0, self.1).expect("restore prior subtitle option");
    }
}
unsafe fn cast(f: &Fixture, harry: *mut UObject, function: *mut UFunction) {
    COUNTS.set([0, 0]);
    EVENTS.with(|v| v.borrow_mut().clear());
    DRAWS.with(|v| v.borrow_mut().clear());
    take_logs();
    unsafe { f.access().execute_event(harry, function, ptr::null_mut(), ptr::null_mut()) }
        .expect("original Cast execution");
    assert_eq!(COUNTS.get(), [1, 0], "the actual frozen Cast body must execute in the VM");
}

#[test]
#[ignore = "requires authenticated frozen retail and isolated artifacts"]
fn retail_harry_cast_original_cfg() {
    let f = Fixture::new("harry-cast");
    // SAFETY: all reflected objects, fields and functions remain owned by this
    // actual reference engine. No target body or actor event gate is replaced.
    unsafe {
        // Core's standalone default is int; the frozen retail INI selects its
        // localized sound packages. Use that real setting, never an asset alias.
        let language = f
            .access()
            .config_get_units(hp2_core::lit!("Engine.Engine"), hp2_core::lit!("Language"))
            .unwrap()
            .expect("frozen retail language setting");
        f.access().set_language(&language).expect("initialize real retail asset locale");
        let harry = f.make("HGame.harry");
        let wand = f.make("HGame.baseWand");
        let spell = f.make("HGame.spellSwordFire");
        let hud = f.make("HGame.HPHud");
        let function = f.function("HGame.harry.Cast");
        let cast_spell = f.function("HGame.baseWand.CastSpell");
        let turn_off = f.function("HGame.harry.TurnOffSpellCursor");
        let subtitle = f.function("HGame.HPHud.SetSubtitleText");
        TARGET.set(function);
        CALLBACKS.set([cast_spell, turn_off, subtitle]);
        assert_eq!((*function).parms_size, 0);
        f.write(harry, "Weapon", "ObjectProperty", wand);
        f.write(harry, "BossTarget", "ObjectProperty", harry);
        f.write(wand, "LastCastedSpell", "ObjectProperty", spell);
        f.set_flag(wand, "bAutoSelectSpell", false);
        f.write(harry, "MyHud", "ObjectProperty", hud);
        f.write(f.info.cast(), "PlayerHarryActor", "ObjectProperty", harry);
        f.access().set_vm_observer(Some(observe));
        let _callbacks = f
            .access()
            .install_script_pre_observer(
                "harry-cast-bounded-voids",
                &[cast_spell, turn_off, subtitle],
                capture,
            )
            .unwrap();
        let _subtitles = SubtitleMode::enabled(f.access());

        // Export10317/body1a563ae438dd9e3d18590c4d01a8a8c9ac7dd3fc93549136da7cc906f3b20d00:
        // 0x00c false -> 0x2aa Return, not normal casting at0x2ac.
        for (time, duel, current) in [(0.5_f32, false, 0i32), (1.0, true, 0), (2.0, false, 0), (2.0, true, 7)]
        {
            f.write(harry, "fTimeAfterHit", "FloatProperty", time);
            f.set_flag(harry, "bInDuelingMode", duel);
            f.write(harry, "CurrentDuelSpell", "IntProperty", current);
            f.write(harry, "Target", "ObjectProperty", ptr::null_mut::<UObject>());
            rng_private::srand(1);
            cast(&f, harry, function);
            assert!(
                f.read::<*mut UObject>(harry, "Target", "ObjectProperty").is_null(),
                "positive hit time must not enter normal casting"
            );
            assert!(EVENTS.with(|v| v.borrow().is_empty()));
            assert!(DRAWS.with(|v| v.borrow().is_empty()));
            assert_eq!(rng_private::rand(), 16807, "blocked cast consumes no RNG");
        }
        // Both 0x10a (spell0) and0x1f1 (spell1) join0x270 before sound.
        for (current, bound) in [(0i32, 6i32), (1, 6), (2, 3)] {
            f.write(harry, "fTimeAfterHit", "FloatProperty", 2.0_f32);
            f.set_flag(harry, "bInDuelingMode", true);
            f.write(harry, "CurrentDuelSpell", "IntProperty", current);
            rng_private::srand(1);
            cast(&f, harry, function);
            assert_eq!(DRAWS.with(|v| v.borrow().clone()), vec![(16807, bound, 16807 % bound)]);
            assert_eq!(
                EVENTS.with(|v| v.borrow().clone()),
                vec![2],
                "each recognized duel spell completes real PlaySound policy and delivers its actual localized subtitle; original VM logs: {:?}",
                take_logs()
            );
            assert_eq!(rng_private::rand(), 282475249, "only one incantation RNG draw");
        }
        // 0x000 false -> 0x2ac must assign Target, cast, scale the live spell
        // then turn off the cursor. The bounded void callees preserve this order.
        for time in [0.0_f32, -0.5_f32] {
            f.write(harry, "fTimeAfterHit", "FloatProperty", time);
            f.write(harry, "Target", "ObjectProperty", ptr::null_mut::<UObject>());
            f.write(spell, "SeekSpeed", "FloatProperty", 8.0_f32);
            rng_private::srand(1);
            cast(&f, harry, function);
            assert_eq!(f.read::<*mut UObject>(harry, "Target", "ObjectProperty"), harry);
            assert_eq!(f.read::<f32>(spell, "SeekSpeed", "FloatProperty").to_bits(), 2.0_f32.to_bits());
            assert_eq!(EVENTS.with(|v| v.borrow().clone()), vec![0, 1]);
            assert!(DRAWS.with(|v| v.borrow().is_empty()));
            assert_eq!(rng_private::rand(), 16807);
        }
        f.access().set_vm_observer(None);
    }
}
