//! Reflection-driven deep digest of canonical objects and function storage.
//!
//! Every value is rendered by its reflected property kind, never by raw struct
//! bytes, so object pointers (which differ between the two owners) become
//! canonical path labels and managed FStrings become their character content.
use std::{collections::HashMap, rc::Rc};

use hp2_abi::engine::generated::{
    AActor, FStateFrame, TArrayRaw, UArrayProperty, UBoolProperty, UClass, UClassProperty,
    UFixedArrayProperty, UFunction, UObject, UObjectProperty, UProperty, UStruct, UStructProperty,
};
use hp2_core::core_access::CoreAccess;

pub const CPF_PARM: u32 = 0x80;
pub const CPF_OUT_PARM: u32 = 0x100;
pub const CPF_RETURN_PARM: u32 = 0x400;

/// Ordered key/value observations; the key names the field in a mismatch report.
pub type Fields = Vec<(String, String)>;

#[derive(Clone)]
pub enum Kind {
    Byte,
    Int,
    Float,
    Bool(u32),
    Name,
    Str,
    Object,
    Class,
    Struct(Rc<Vec<Prop>>),
    Fixed(Box<Prop>, usize),
    Dyn(Box<Prop>),
    /// Reflected property kinds without a typed renderer; compared as raw bytes.
    Opaque(String),
}

#[derive(Clone)]
pub struct Prop {
    pub name: String,
    pub kind: Kind,
    pub offset: usize,
    pub size: usize,
    pub dim: usize,
    pub flags: u32,
    /// `ObjectProperty.PropertyClass` / `ClassProperty.MetaClass`.
    pub class: *mut UClass,
}

pub fn text(units: &[u32]) -> String {
    units.iter().map(|unit| char::from_u32(*unit).unwrap_or('\u{fffd}')).collect()
}

pub struct FuncLayout {
    pub params: Vec<Prop>,
    pub ret: Option<Prop>,
}

#[derive(Default)]
pub struct Reflect {
    classes: HashMap<usize, Rc<Vec<Prop>>>,
    functions: HashMap<usize, Rc<FuncLayout>>,
    kinds: HashMap<usize, Option<String>>,
    /// Property kinds rendered as raw bytes, with the reason they are opaque.
    pub opaque: std::collections::BTreeSet<String>,
}

impl Reflect {
    pub fn clear(&mut self) {
        self.classes.clear();
        self.functions.clear();
        self.kinds.clear();
    }

    /// Property kind name (e.g. `Core.StrProperty`) of a field record, or `None`
    /// when the record is not a property.
    unsafe fn property_kind(&mut self, access: CoreAccess<'_>, field: *mut UObject) -> Option<String> {
        let class = unsafe { (*field).class };
        if let Some(found) = self.kinds.get(&(class as usize)) {
            return found.clone();
        }
        let property = access.native_class("Core.Property").expect("Core.Property");
        let is_property = unsafe { hp2_core::object_model::is_child_of(class, property.cast()) };
        let result = is_property.then(|| {
            let path = unsafe { access.object_path_text(class.cast()) }.expect("property class path");
            text(&path)
        });
        self.kinds.insert(class as usize, result.clone());
        result
    }

    unsafe fn property(&mut self, access: CoreAccess<'_>, field: *mut UObject) -> Option<Prop> {
        let kind_name = unsafe { self.property_kind(access, field)? };
        let raw = field.cast::<UProperty>();
        let name =
            text(&access.name_text(i32::from_ne_bytes(unsafe { (*field).name })).expect("property name"));
        let offset = unsafe { (*raw).offset } as usize;
        let size = unsafe { (*raw).element_size } as usize;
        let dim = unsafe { (*raw).array_dim }.max(1) as usize;
        let flags = unsafe { (*raw).property_flags };
        let mut class = std::ptr::null_mut();
        let kind = match kind_name.as_str() {
            "Core.ByteProperty" => Kind::Byte,
            "Core.IntProperty" => Kind::Int,
            "Core.FloatProperty" => Kind::Float,
            "Core.BoolProperty" => Kind::Bool(unsafe { (*field.cast::<UBoolProperty>()).bit_mask }),
            "Core.NameProperty" => Kind::Name,
            "Core.StrProperty" => Kind::Str,
            "Core.ObjectProperty" => {
                class = unsafe { (*field.cast::<UObjectProperty>()).property_class }.cast();
                Kind::Object
            }
            "Core.ClassProperty" => {
                class = unsafe { (*field.cast::<UClassProperty>()).meta_class }.cast();
                Kind::Class
            }
            "Core.StructProperty" => {
                let record = unsafe { (*field.cast::<UStructProperty>()).r#struct }.cast::<UStruct>();
                Kind::Struct(unsafe { self.struct_props(access, record) })
            }
            "Core.ArrayProperty" => {
                let inner = unsafe { (*field.cast::<UArrayProperty>()).inner }.cast::<UObject>();
                Kind::Dyn(Box::new(unsafe { self.property(access, inner) }.expect("array inner property")))
            }
            "Core.FixedArrayProperty" => {
                let inner = unsafe { (*field.cast::<UFixedArrayProperty>()).inner }.cast::<UObject>();
                let count = unsafe { (*field.cast::<UFixedArrayProperty>()).count } as usize;
                Kind::Fixed(
                    Box::new(unsafe { self.property(access, inner) }.expect("fixed-array inner property")),
                    count,
                )
            }
            other => {
                self.opaque.insert(other.to_owned());
                Kind::Opaque(other.to_owned())
            }
        };
        Some(Prop { name, kind, offset, size, dim, flags, class })
    }

    /// Properties of a struct or class: ancestors first, each declaring record's
    /// children in declaration order.
    pub unsafe fn struct_props(&mut self, access: CoreAccess<'_>, record: *mut UStruct) -> Rc<Vec<Prop>> {
        if let Some(found) = self.classes.get(&(record as usize)) {
            return found.clone();
        }
        let mut chain = Vec::new();
        let mut at = record.cast::<UObject>();
        while !at.is_null() {
            chain.push(at);
            at = unsafe { (*at.cast::<hp2_abi::engine::generated::UField>()).super_field }.cast();
        }
        let mut props = Vec::new();
        for declaring in chain.into_iter().rev() {
            let mut child = unsafe { (*declaring.cast::<UStruct>()).children }.cast::<UObject>();
            while !child.is_null() {
                if let Some(prop) = unsafe { self.property(access, child) } {
                    props.push(prop);
                }
                child = unsafe { (*child.cast::<hp2_abi::engine::generated::UField>()).next }.cast();
            }
        }
        let props = Rc::new(props);
        self.classes.insert(record as usize, props.clone());
        props
    }

    /// Parameters and return property of a function from its own reflected children.
    pub unsafe fn function_layout(
        &mut self,
        access: CoreAccess<'_>,
        function: *mut UFunction,
    ) -> Rc<FuncLayout> {
        if let Some(found) = self.functions.get(&(function as usize)) {
            return found.clone();
        }
        let mut params = Vec::new();
        let mut ret = None;
        let mut child = unsafe { (*function.cast::<UStruct>()).children }.cast::<UObject>();
        while !child.is_null() {
            if let Some(prop) = unsafe { self.property(access, child) } {
                if prop.flags & CPF_RETURN_PARM != 0 {
                    ret = Some(prop);
                } else if prop.flags & CPF_PARM != 0 {
                    params.push(prop);
                }
            }
            child = unsafe { (*child.cast::<hp2_abi::engine::generated::UField>()).next }.cast();
        }
        let layout = Rc::new(FuncLayout { params, ret });
        self.functions.insert(function as usize, layout.clone());
        layout
    }
}

/// Canonical text for object references; pointers never enter a digest.
pub struct Labels<'a> {
    pub access: CoreAccess<'a>,
    cache: HashMap<usize, String>,
}

impl<'a> Labels<'a> {
    pub fn new(access: CoreAccess<'a>) -> Self {
        Self { access, cache: HashMap::new() }
    }

    pub fn label(&mut self, object: *const UObject) -> String {
        if object.is_null() {
            return "None".into();
        }
        if let Some(found) = self.cache.get(&(object as usize)) {
            return found.clone();
        }
        let label = if self.access.contains_object(object) {
            match unsafe { self.access.object_path_text(object.cast_mut()) } {
                Ok(path) => text(&path),
                Err(error) => format!("<path error {error}>"),
            }
        } else {
            "<noncanonical reference>".into()
        };
        self.cache.insert(object as usize, label.clone());
        label
    }
}

pub const UOBJECT_HEADER_SIZE: usize = 72;

pub struct Digest<'r, 'l, 'a> {
    pub reflect: &'r mut Reflect,
    pub labels: &'l mut Labels<'a>,
    /// Function parameters/returns compare the whole bool word; object fields only
    /// the reflected mask bit (the remaining bits are other reflected properties).
    pub whole_bool_word: bool,
}

impl Digest<'_, '_, '_> {
    pub fn name(&self, index: i32) -> String {
        match self.labels.access.name_text(index) {
            Ok(units) => text(&units),
            Err(_) => format!("<unresolved name {index}>"),
        }
    }

    /// Renders one property element or array into `out` under `prefix`.
    pub unsafe fn property(&mut self, out: &mut Fields, prefix: &str, base: *const u8, prop: &Prop) {
        for index in 0..prop.dim {
            let address = unsafe { base.add(prop.offset + index * prop.size) };
            let key = if prop.dim > 1 {
                format!("{prefix}{}[{index}]", prop.name)
            } else {
                format!("{prefix}{}", prop.name)
            };
            unsafe { self.element(out, &key, address, prop) };
        }
    }

    unsafe fn element(&mut self, out: &mut Fields, key: &str, address: *const u8, prop: &Prop) {
        let value = match &prop.kind {
            Kind::Byte => unsafe { address.read_unaligned() }.to_string(),
            Kind::Int => unsafe { address.cast::<i32>().read_unaligned() }.to_string(),
            Kind::Float => format!("{:08x}", unsafe { address.cast::<u32>().read_unaligned() }),
            Kind::Bool(mask) => {
                let word = unsafe { address.cast::<u32>().read_unaligned() };
                if self.whole_bool_word { format!("{word:08x}") } else { (word & mask != 0).to_string() }
            }
            Kind::Name => self.name(unsafe { address.cast::<i32>().read_unaligned() }),
            Kind::Str => {
                let value = unsafe { address.cast::<TArrayRaw>().read_unaligned() };
                if value.num < 0 || value.max < value.num || (value.num > 0 && value.data.is_null()) {
                    format!("<corrupt FString num={} max={}>", value.num, value.max)
                } else {
                    let units: Vec<u32> = (0..value.num as usize)
                        .map(|i| unsafe { value.data.cast::<u32>().add(i).read_unaligned() })
                        .collect();
                    let rendered = format!("{:?}", text(&units));
                    if units.iter().any(|unit| char::from_u32(*unit).is_none() || *unit > 0x7e) {
                        format!("{rendered} {:x?}", units)
                    } else {
                        rendered
                    }
                }
            }
            Kind::Object | Kind::Class => {
                let object = unsafe { address.cast::<*const UObject>().read_unaligned() };
                self.labels.label(object)
            }
            Kind::Struct(members) => {
                let members = members.clone();
                let nested = format!("{key}.");
                for member in members.iter() {
                    unsafe { self.property(out, &nested, address, member) };
                }
                return;
            }
            Kind::Fixed(inner, count) => {
                let stride = inner.size * inner.dim.max(1);
                for i in 0..*count {
                    unsafe { self.element(out, &format!("{key}[{i}]"), address.add(i * stride), inner) };
                }
                return;
            }
            Kind::Dyn(inner) => {
                let array = unsafe { address.cast::<TArrayRaw>().read_unaligned() };
                if array.num < 0 || array.max < array.num || (array.num > 0 && array.data.is_null()) {
                    out.push((
                        key.to_owned(),
                        format!("<corrupt array num={} max={}>", array.num, array.max),
                    ));
                    return;
                }
                out.push((format!("{key}.Num"), array.num.to_string()));
                for i in 0..array.num as usize {
                    let element = unsafe { array.data.cast::<u8>().add(i * inner.size) };
                    unsafe { self.element(out, &format!("{key}[{i}]"), element, inner) };
                }
                return;
            }
            Kind::Opaque(kind) => {
                let bytes: Vec<String> =
                    (0..prop.size).map(|i| format!("{:02x}", unsafe { address.add(i).read() })).collect();
                format!("{kind}:{}", bytes.join(""))
            }
        };
        out.push((key.to_owned(), value));
    }

    /// Header, state frame and every reflected property of one canonical object.
    pub unsafe fn object(&mut self, out: &mut Fields, prefix: &str, object: *mut UObject) {
        let access = self.labels.access;
        if !access.contains_object(object) {
            out.push((prefix.to_string(), "<noncanonical>".into()));
            return;
        }
        let class = unsafe { (*object).class }.cast::<UClass>();
        out.push((format!("{prefix}.class"), self.labels.label(class.cast())));
        out.push((format!("{prefix}.outer"), self.labels.label(unsafe { (*object).outer }.cast())));
        out.push((format!("{prefix}.flags"), format!("{:08x}", unsafe { (*object).object_flags })));
        let frame = unsafe { (*object).state_frame }.cast::<FStateFrame>();
        if frame.is_null() {
            out.push((format!("{prefix}.state"), "no frame".into()));
        } else {
            let node = self.labels.label(unsafe { (*frame).node }.cast());
            let state = self.labels.label(unsafe { (*frame).state_node }.cast());
            out.push((
                format!("{prefix}.state"),
                format!(
                    "node={node} state={state} probe={:016x} latent={}",
                    unsafe { (*frame).probe_mask },
                    unsafe { (*frame).latent_action }
                ),
            ));
        }
        let props = unsafe { self.reflect.struct_props(access, class.cast()) };
        let nested = format!("{prefix}.");
        // Offsets below the UObject header size (`Core.Object.ObjectInternal`, `Class`)
        // hold process-internal pointers and indices (hash link, state frame, linker).
        // Their observable content (class, outer, flags, state frame, name) is
        // rendered explicitly above; the raw words differ between owners by construction.
        for prop in props.iter().filter(|prop| prop.offset >= UOBJECT_HEADER_SIZE) {
            unsafe { self.property(out, &nested, object.cast::<u8>(), prop) };
        }
    }

    /// Parameter and return storage of a call, by the function's reflected layout.
    pub unsafe fn call_storage(
        &mut self,
        out: &mut Fields,
        prefix: &str,
        function: *mut UFunction,
        params: *const u8,
        result: *const u8,
    ) {
        let access = self.labels.access;
        let layout = unsafe { self.reflect.function_layout(access, function) };
        for prop in &layout.params {
            unsafe { self.property(out, &format!("{prefix}."), params, prop) };
        }
        if let Some(ret) = &layout.ret {
            if !result.is_null() {
                let mut at_zero = ret.clone();
                at_zero.offset = 0;
                unsafe { self.property(out, &format!("{prefix}.return(separate)."), result, &at_zero) };
            } else if !params.is_null() {
                unsafe { self.property(out, &format!("{prefix}.return(inline)."), params, ret) };
            }
        }
    }
}

pub fn actor_deleted(actor: *mut UObject) -> bool {
    unsafe { (*actor.cast::<AActor>()).b_delete_me() }
}

/// Compares two ordered observations. The first entry names the first differing field in
/// observation order; further entries are key-aligned (so one inserted event does not make
/// every later field look different).
pub fn diff(reference: &Fields, production: &Fields, limit: usize) -> Vec<String> {
    let mut diffs = Vec::new();
    let length = reference.len().max(production.len());
    let Some(first) = (0..length).find(|&i| reference.get(i) != production.get(i)) else { return diffs };
    diffs.push(match (reference.get(first), production.get(first)) {
        (Some((rk, rv)), Some((pk, pv))) if rk == pk => {
            format!("field `{rk}`: reference={rv} production={pv}")
        }
        (Some((rk, rv)), Some((pk, pv))) => {
            format!("sequence diverges at entry {first}: reference `{rk}`={rv} / production `{pk}`={pv}")
        }
        (Some((rk, rv)), None) => format!("field `{rk}`={rv} present only in reference"),
        (None, Some((pk, pv))) => format!("field `{pk}`={pv} present only in production"),
        (None, None) => unreachable!(),
    });
    let production_by_key: HashMap<&str, &str> =
        production.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let reference_by_key: HashMap<&str, &str> =
        reference.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    for (key, value) in reference.iter().skip(first) {
        if diffs.len() >= limit {
            break;
        }
        match production_by_key.get(key.as_str()) {
            Some(other) if other == value => {}
            Some(other) => diffs.push(format!("field `{key}`: reference={value} production={other}")),
            None => diffs.push(format!("field `{key}`={value} present only in reference")),
        }
    }
    for (key, value) in production.iter().skip(first) {
        if diffs.len() >= limit {
            break;
        }
        if !reference_by_key.contains_key(key.as_str()) {
            diffs.push(format!("field `{key}`={value} present only in production"));
        }
    }
    diffs
}
