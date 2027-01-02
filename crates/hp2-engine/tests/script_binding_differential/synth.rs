//! Deterministic typed input synthesis shared by both execution modes.
//!
//! Inputs derive only from (binding identity, seed index) and the fixture's own
//! deterministic state, so the VM and production runs receive identical values.
use std::collections::BTreeMap;

use hp2_abi::engine::generated::{TArrayRaw, UClass, UObject};
use hp2_core::array_storage::{self, Hp2ArraySlots};
use hp2_core::core_access::CoreAccess;

use crate::reflect::{Kind, Prop};

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// FNV-1a over the identity mixed with the seed index.
pub fn case_seed(identity: &str, index: u32) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in identity.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^ u64::from(index).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// Coverage-search seeds: `MUTATION_BASE + base * 100 + k` (`1 <= k <= 99`, `base <= 9`) rebuild
/// base seed `base`'s complete input (style, routes, probe mask, values), then overwrite the
/// receiver fields and arguments feeding the binding's branch conditions from a stream keyed by
/// the whole seed. A plain seed below `MUTATION_BASE` is its own base.
pub const MUTATION_BASE: u32 = 1000;
pub fn is_mutation(seed: u32) -> bool {
    seed >= MUTATION_BASE
}
pub fn base_seed(seed: u32) -> u32 {
    if is_mutation(seed) { (seed - MUTATION_BASE) / 100 } else { seed }
}
pub fn mutation_seed(base: u32, k: u32) -> u32 {
    MUTATION_BASE + base * 100 + k
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    /// Zero/None/empty: the canonical constructed default.
    Zero,
    /// One ordinary in-range value per kind.
    Natural,
    /// Edge and random values from the pools below.
    Random,
}

impl Style {
    pub fn for_seed(index: u32) -> Self {
        match index {
            0 => Style::Zero,
            1 => Style::Natural,
            _ => Style::Random,
        }
    }
}

const INTS: [i32; 14] = [0, 1, -1, 2, 3, 4, 7, 8, 100, 255, 256, -255, i32::MAX, i32::MIN];
// Finite only: compiled bodies carry no runaway-loop guard, and NaN payload
// propagation is not part of any retail value domain here.
const FLOATS: [f32; 14] =
    [0.0, -0.0, 1.0, -1.0, 0.5, 0.75, 3.0, 100.5, -45.5, 65535.0, 0.001, 100000.0, 1.0e-30, -360.0];
const BYTES: [u8; 9] = [0, 1, 2, 3, 7, 127, 128, 254, 255];
const STRINGS: [&str; 10] =
    ["", "a", "Hello", "hello world", "-45.5", "12345", "UPPER lower", "Actor", "x\ty", "\u{3a9}\u{732b}end"];

pub trait ObjectSource {
    /// An instance assignable to `class` (a fixture actor or `None`).
    fn object_for(&mut self, class: *mut UClass, rng: &mut Rng) -> *mut UObject;
    /// A class value assignable to a `class<meta>` property.
    fn class_for(&mut self, meta: *mut UClass, rng: &mut Rng) -> *mut UObject;
}

pub struct Synth<'a> {
    pub access: CoreAccess<'a>,
    pub rng: Rng,
    pub style: Style,
    pub names: Vec<i32>,
    pub objects: &'a mut dyn ObjectSource,
}

fn terminated(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).chain([0]).collect()
}

impl Synth<'_> {
    /// Fills `prop` (all array elements) at `base`. Zero style leaves the
    /// canonical constructed value untouched.
    pub unsafe fn fill(&mut self, base: *mut u8, prop: &Prop) {
        if self.style == Style::Zero {
            return;
        }
        for index in 0..prop.dim {
            unsafe { self.element(base.add(prop.offset + index * prop.size), prop) };
        }
    }

    unsafe fn element(&mut self, address: *mut u8, prop: &Prop) {
        let natural = self.style == Style::Natural;
        match &prop.kind {
            Kind::Byte => unsafe { address.write(if natural { 1 } else { self.rng.pick(&BYTES) }) },
            Kind::Int => unsafe {
                address.cast::<i32>().write_unaligned(if natural { 3 } else { self.rng.pick(&INTS) })
            },
            Kind::Float => unsafe {
                address.cast::<f32>().write_unaligned(if natural { 0.75 } else { self.rng.pick(&FLOATS) })
            },
            Kind::Bool(mask) => {
                let set = natural || self.rng.below(2) == 1;
                let word = unsafe { address.cast::<u32>().read_unaligned() };
                unsafe {
                    address.cast::<u32>().write_unaligned(if set { word | mask } else { word & !mask })
                };
            }
            Kind::Name => {
                let name = if natural { self.names[0] } else { self.rng.pick(&self.names.clone()) };
                unsafe { address.cast::<i32>().write_unaligned(name) };
            }
            Kind::Str => {
                let text = if natural { "\u{3a9}\u{732b}" } else { STRINGS[self.rng.below(STRINGS.len())] };
                unsafe {
                    self.access
                        .assign_fstring(address.cast::<TArrayRaw>(), &terminated(text))
                        .expect("owned FString input")
                };
            }
            Kind::Object => {
                let object = self.objects.object_for(prop.class, &mut self.rng);
                unsafe { address.cast::<*mut UObject>().write_unaligned(object) };
            }
            Kind::Class => {
                let object = self.objects.class_for(prop.class, &mut self.rng);
                unsafe { address.cast::<*mut UObject>().write_unaligned(object) };
            }
            Kind::Struct(members) => {
                for member in members.iter() {
                    unsafe { self.fill(address, member) };
                }
            }
            Kind::Fixed(inner, count) => {
                let stride = inner.size * inner.dim.max(1);
                for i in 0..*count {
                    unsafe { self.element(address.add(i * stride), inner) };
                }
            }
            Kind::Dyn(inner) => unsafe { self.dynamic(address, inner) },
            // Opaque kinds have no typed value domain here: they keep their constructed value and
            // the coverage census names every one (`Opaque:<property class>`).
            Kind::Opaque(_) => {}
        }
    }

    /// Fills a dynamic array with zero..=three (Natural: two) elements of the inner property's
    /// kind in Core-owned (system allocator) storage, as every Rust-owned array is.
    unsafe fn dynamic(&mut self, address: *mut u8, inner: &Prop) {
        let count = if self.style == Style::Natural { 2 } else { self.rng.below(4) };
        if count == 0 {
            return;
        }
        let array = address.cast::<TArrayRaw>();
        let slots = unsafe { slots_of(array) };
        unsafe {
            array_storage::add_zeroed(
                slots,
                count as i32,
                inner.size as i32,
                std::ptr::null(),
                array_storage::system_allocator(),
            )
        }
        .expect("allocate dynamic array input");
        let data = unsafe { slots.data.read_unaligned() }.cast::<u8>();
        for index in 0..count {
            for slot in 0..inner.dim.max(1) {
                unsafe { self.element(data.add((index * inner.dim.max(1) + slot) * inner.size), inner) };
            }
        }
    }
}

unsafe fn slots_of(array: *mut TArrayRaw) -> Hp2ArraySlots {
    unsafe {
        Hp2ArraySlots {
            data: std::ptr::addr_of_mut!((*array).data).cast(),
            num: std::ptr::addr_of_mut!((*array).num),
            max: std::ptr::addr_of_mut!((*array).max),
        }
    }
}

/// Releases every managed value `Synth::fill` or construction may own.
pub unsafe fn destroy(access: CoreAccess<'_>, base: *mut u8, prop: &Prop) {
    for index in 0..prop.dim {
        unsafe { destroy_element(access, base.add(prop.offset + index * prop.size), prop) };
    }
}

unsafe fn destroy_element(access: CoreAccess<'_>, address: *mut u8, prop: &Prop) {
    match &prop.kind {
        Kind::Str => unsafe { access.destroy_owned_fstring(address.cast()).expect("destroy caller FString") },
        Kind::Struct(members) => {
            for member in members.iter() {
                unsafe { destroy(access, address, member) };
            }
        }
        Kind::Fixed(inner, count) => {
            let stride = inner.size * inner.dim.max(1);
            for i in 0..*count {
                unsafe { destroy_element(access, address.add(i * stride), inner) };
            }
        }
        Kind::Dyn(inner) => {
            let array = address.cast::<TArrayRaw>();
            let (data, num) = unsafe { ((*array).data.cast::<u8>(), (*array).num) };
            if num > 0 && !data.is_null() {
                let width = inner.dim.max(1);
                for index in (0..num as usize * width).rev() {
                    unsafe { destroy_element(access, data.add(index * inner.size), inner) };
                }
            }
            unsafe { array_storage::release(slots_of(array), array_storage::system_allocator()) }
                .expect("release dynamic array");
        }
        _ => {}
    }
}

/// Leaf-kind census of one property: struct members and fixed-array elements flatten to their
/// leaves; a dynamic array counts as `Dyn<inner>`; unfilled kinds are `Opaque:<class>`.
pub fn census(prop: &Prop, out: &mut BTreeMap<String, usize>) {
    match &prop.kind {
        Kind::Struct(members) => {
            for member in members.iter() {
                census(member, out);
            }
        }
        Kind::Fixed(inner, _) => census(inner, out),
        other => *out.entry(kind_name(other)).or_default() += 1,
    }
}

fn kind_name(kind: &Kind) -> String {
    match kind {
        Kind::Byte => "Byte".into(),
        Kind::Int => "Int".into(),
        Kind::Float => "Float".into(),
        Kind::Bool(_) => "Bool".into(),
        Kind::Name => "Name".into(),
        Kind::Str => "Str".into(),
        Kind::Object => "Object".into(),
        Kind::Class => "Class".into(),
        Kind::Struct(_) => "Struct".into(),
        Kind::Fixed(inner, _) => format!("Fixed<{}>", kind_name(&inner.kind)),
        Kind::Dyn(inner) => format!("Dyn<{}>", kind_name(&inner.kind)),
        Kind::Opaque(name) => format!("Opaque:{name}"),
    }
}
