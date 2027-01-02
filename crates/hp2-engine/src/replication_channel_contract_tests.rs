//! Byte-level replication differential through real actor channels on genuine frozen actors.
//!
//! One sender and one receiver `Engine.PlayerPawn` are attached to real `UActorChannel`s of
//! two real `DemoRecConnection`s sharing one canonical `DemoRecDriver`, with genuine package
//! maps and class net caches. The send side runs the production
//! `actor_channel_owner::replicate_actor` (property conditions, `net_chan.rs` send loop) and
//! `send_remote_function`; the emitted packet bytes are fed to the receiving connection through
//! the production `received_raw_packet` → bunch → `actor_channel_owner::received_bunch` route
//! (property and RPC conditions evaluated under the swapped-role receive policy). Everything
//! observable is recorded as raw bytes and compared between the retained bytecode reference owner
//! and the production catalog owner.
use std::{fmt::Write as _, path::Path, ptr};

use hp2_abi::engine::generated::{
    AActor, ALevelInfo, APlayerPawn, FFieldNetCache, TArrayRaw, UActorChannel, UChannel, UClass, UField,
    UFunction, ULevel, UNetConnection, UNetDriver, UObject, UPackageMap, UProperty, UStruct, UStructProperty,
};
use hp2_core::{
    array_storage::{self, Hp2ArraySlots},
    core_access::CoreAccess,
};

use crate::compiled_script::engine::replication_catalog::REPLICATION_BINDINGS;
use crate::replication_contract_tests::{LOGS, State, apply, hex, load, states, text};

const FUNC_NET: u32 = 0x40;
/// Concrete frozen classes with script-declared replicated variables. Probed: Mover, PlayerReplicationInfo,
/// GameReplicationInfo, ZoneInfo, LevelInfo and PlayerPawn have no script `rep_properties` (native replication).
const SCRIPT_REPLICATED: [&str; 1] = ["Engine.Teleporter"];

#[derive(Clone, Copy)]
struct Side {
    connection: *mut UNetConnection,
    channel: *mut UActorChannel,
    actor: *mut AActor,
    /// The PlayerPawn whose `Player` connection makes the actor's top owner network-owned.
    pawn: *mut AActor,
}

struct NetProp {
    offset: usize,
    size: usize,
    plain: bool,
    /// Floating point storage: perturbed in the low mantissa bit so it stays finite.
    float_like: bool,
}

struct Rig {
    info: *mut ALevelInfo,
    level: *mut ULevel,
    marker: *mut UObject,
    class: *mut UClass,
    is_pawn: bool,
    sender: Side,
    receiver: Side,
    props: Vec<NetProp>,
    functions: Vec<(String, *mut UFunction)>,
}

/// One scenario's recorded observation plus the coverage facts the contract asserts on.
pub(crate) struct Row {
    pub(crate) line: String,
    pub(crate) sent: bool,
    pub(crate) delivered: bool,
    pub(crate) accepted: bool,
    pub(crate) owned: bool,
    pub(crate) rpc: bool,
}

unsafe fn connect(
    access: CoreAccess<'_>,
    driver: *mut UNetDriver,
    url: *const hp2_abi::engine::generated::FURL,
    class: *mut UClass,
) -> (*mut UNetConnection, *mut hp2_abi::engine::generated::FClassNetCache) {
    // SAFETY: every record below is a canonical Core allocation kept alive by the owner.
    unsafe {
        let connection = access
            .construct_object_with_constructor(
                access.native_class("Engine.DemoRecConnection").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
                |access, object| {
                    crate::connection_owner::construct_parameterized(access, object.cast(), driver, url)?;
                    (*object.cast::<UNetConnection>()).max_packet = 512;
                    (*object.cast::<UNetConnection>()).state = crate::net_demo::USOCK_OPEN;
                    Ok(())
                },
            )
            .expect("construct canonical connection and package map")
            .cast::<UNetConnection>();
        let clients = ptr::addr_of_mut!((*driver).client_connections);
        let index = array_storage::add(
            Hp2ArraySlots {
                data: &raw mut (*clients).data,
                num: &raw mut (*clients).num,
                max: &raw mut (*clients).max,
            },
            1,
            size_of::<*mut UNetConnection>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .expect("register canonical client connection");
        (*clients).data.cast::<*mut UNetConnection>().add(index as usize).write_unaligned(connection);
        crate::connection_owner::init_out(access, connection).expect("initialize packet writer");
        let map = (*connection).package_map.cast::<UPackageMap>();
        access
            .package_map_add_linker(map, (*class.cast::<UObject>())._linker.cast())
            .expect("add frozen Engine linker");
        access.package_map_compute(map).expect("compute genuine package map");
        let cache = access.package_map_get_class_net_cache(map, class).expect("class net cache");
        assert!(!cache.is_null(), "PlayerPawn is mapped");
        (connection, cache)
    }
}

unsafe fn build(access: CoreAccess<'_>, root: &Path, serial: usize, actor_class: &str) -> Rig {
    // SAFETY: every record is a canonical allocation retained by the owner until shutdown.
    unsafe {
        let pawn_class = load(access, "Engine.PlayerPawn");
        let class = load(access, actor_class);
        let is_pawn = actor_class == "Engine.PlayerPawn";
        let level = access
            .construct_object(
                access.native_class("Engine.Level").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("construct level")
            .cast::<ULevel>();
        let info = access
            .construct_object(
                access.native_class("Engine.LevelInfo").unwrap(),
                level.cast(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("construct LevelInfo")
            .cast::<ALevelInfo>();
        let make_actor = |of: *mut UClass| {
            access
                .construct_object(of, level.cast(), 0, 0, ptr::null_mut())
                .expect("construct retail actor")
                .cast::<AActor>()
        };
        let (sender_pawn, receiver_pawn) = (make_actor(pawn_class), make_actor(pawn_class));
        let (sender_actor, receiver_actor) = if is_pawn {
            (sender_pawn, receiver_pawn)
        } else {
            let pair = (make_actor(class), make_actor(class));
            (*pair.0).owner = sender_pawn.cast();
            (*pair.1).owner = receiver_pawn.cast();
            pair
        };
        let mut actors = vec![info.cast::<AActor>(), sender_pawn, receiver_pawn];
        if !is_pawn {
            actors.extend([sender_actor, receiver_actor]);
        }
        let array = ptr::addr_of_mut!((*level).base.actors).cast::<TArrayRaw>();
        array_storage::set(
            Hp2ArraySlots {
                data: &raw mut (*array).data,
                num: &raw mut (*array).num,
                max: &raw mut (*array).max,
            },
            actors.len() as i32,
            size_of::<*mut AActor>() as i32,
            ptr::null(),
            array_storage::system_allocator(),
        )
        .expect("publish level actors");
        ptr::copy_nonoverlapping(actors.as_ptr(), (*array).data.cast(), actors.len());
        for member in actors {
            (*member).x_level = level.cast();
            (*member).level = info.cast();
            (*member).region.zone = info.cast();
        }
        let driver = access
            .construct_object(
                access.native_class("Engine.DemoRecDriver").unwrap(),
                access.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .expect("construct canonical demo driver")
            .cast::<UNetDriver>();
        super::open_archive(driver.cast(), &root.join(format!("channel-differential-{serial}.dem")), true)
            .expect("open real private demo archive for transport");
        (*driver).notify = level.cast::<u8>().add(size_of::<UObject>()).cast();
        let url = ptr::addr_of!((*level).base.url);
        let (sender_connection, cache) = connect(access, driver, url, class);
        let (receiver_connection, _) = connect(access, driver, url, class);

        let property_class = access.native_class("Core.Property").unwrap();
        let function_class = access.native_class("Core.Function").unwrap();
        let mut props = Vec::new();
        let entries = (*cache).rep_properties;
        for index in 0..entries.num {
            let entry = entries.data.cast::<*mut FFieldNetCache>().add(index as usize).read_unaligned();
            let field = (*entry).field;
            if !hp2_core::object_model::is_a(field.cast(), property_class.cast()) {
                continue;
            }
            let property = field.cast::<UProperty>();
            let kind = text(access.object_path_text((*property.cast::<UObject>()).class.cast()).unwrap());
            let (plain, float_like) = match kind.as_str() {
                "Core.ByteProperty" | "Core.IntProperty" | "Core.BoolProperty" => (true, false),
                "Core.FloatProperty" => (true, true),
                "Core.StructProperty" => {
                    let structure = (*property.cast::<UStructProperty>()).r#struct.cast::<UObject>();
                    match text(access.object_path_text(structure).unwrap()).as_str() {
                        "Core.Vector" => (true, true),
                        "Core.Rotator" => (true, false),
                        _ => (false, false),
                    }
                }
                _ => (false, false),
            };
            props.push(NetProp {
                offset: (*property).offset as usize,
                size: ((*property).element_size * (*property).array_dim) as usize,
                plain,
                float_like,
            });
        }
        let mut functions = Vec::new();
        let mut current = cache;
        while !current.is_null() {
            let fields = (*current).fields;
            for index in 0..fields.num {
                let entry = fields.data.cast::<FFieldNetCache>().add(index as usize);
                let field = (*entry).field;
                if hp2_core::object_model::is_a(field.cast(), function_class.cast())
                    && (*field.cast::<UFunction>()).function_flags & FUNC_NET != 0
                {
                    let name = text(access.object_path_text(field.cast()).unwrap());
                    functions.push((name, field.cast::<UFunction>()));
                }
            }
            current = (*current).super_.cast();
        }

        let make =
            |connection: *mut UNetConnection, opened_locally: i32, actor: *mut AActor, pawn: *mut AActor| {
                let channel = crate::connection_owner::create_channel(
                    access,
                    connection,
                    crate::level_net::CHTYPE_ACTOR,
                    opened_locally,
                    1,
                )
                .expect("create published actor channel")
                .cast::<UActorChannel>();
                assert!(!channel.is_null());
                crate::actor_channel_owner::set_actor(access, channel, actor).expect("attach real actor");
                (*channel.cast::<UChannel>()).open_packet_id = 0;
                Side { connection, channel, actor, pawn }
            };
        let sender = make(sender_connection, 1, sender_actor, sender_pawn);
        let receiver = make(receiver_connection, 0, receiver_actor, receiver_pawn);
        Rig { info, level, marker: level.cast(), class, is_pawn, sender, receiver, props, functions }
    }
}

unsafe fn reset_recent(channel: *mut UActorChannel, class: *mut UClass) {
    // SAFETY: the channel owns `recent`; the class owns its defaults image.
    unsafe {
        let recent = (*channel).recent;
        let defaults = (*class).defaults;
        let count = recent.num.min(defaults.num) as usize;
        ptr::copy_nonoverlapping(defaults.data.cast::<u8>(), recent.data.cast::<u8>(), count);
    }
}

unsafe fn roles(actor: *mut AActor) -> String {
    // SAFETY: live actor.
    unsafe { format!("{}/{}", (*actor).role, (*actor).remote_role) }
}

unsafe fn flags(actor: *mut AActor) -> String {
    // SAFETY: live actor.
    unsafe {
        format!(
            "{}/{} o{} i{}",
            (*actor).role,
            (*actor).remote_role,
            u8::from((*actor).b_net_owner()),
            u8::from((*actor).b_net_initial())
        )
    }
}

unsafe fn dump(props: &[NetProp], base: *const u8) -> String {
    let mut out = String::new();
    // SAFETY: each offset/size lies inside the actor or the equally sized Recent image.
    unsafe {
        for property in props {
            if property.plain {
                out.push_str(&hex(std::slice::from_raw_parts(base.add(property.offset), property.size)));
            } else {
                out.push('-');
            }
            out.push('.');
        }
    }
    out
}

unsafe fn bytes_of(array: &TArrayRaw) -> String {
    if array.num <= 0 {
        return String::new();
    }
    // SAFETY: the array owns `num` bytes.
    unsafe { hex(std::slice::from_raw_parts(array.data.cast::<u8>(), array.num as usize)) }
}

/// The packet exactly as `FlushNet` would finalize it: end bit, then zero padding.
unsafe fn datagram(connection: *mut UNetConnection) -> Option<Vec<u8>> {
    // SAFETY: Out is the connection's live packet writer.
    unsafe {
        let bits = (*connection).out.num;
        if bits <= 0 {
            return None;
        }
        let bytes = ((bits + 7) / 8) as usize;
        let mut packet =
            std::slice::from_raw_parts((*connection).out.buffer.data.cast::<u8>(), bytes).to_vec();
        let tail = (bits % 8) as u32;
        if tail == 0 {
            packet.push(1);
        } else {
            let last = packet.last_mut().unwrap();
            *last &= (1u8 << tail) - 1;
            *last |= 1 << tail;
        }
        Some(packet)
    }
}

fn logs() -> String {
    LOGS.with(|logs| {
        logs.borrow_mut()
            .drain(..)
            .map(|(category, message)| format!("{category}:{message}"))
            .collect::<Vec<_>>()
            .join(";")
    })
}

fn outcome<T>(result: &Result<T, hp2_core::core_access::RuntimeError>) -> String {
    match result {
        Ok(_) => "ok".to_owned(),
        Err(error) => format!("err:{error}"),
    }
}

/// Parameter storage handed to `send_remote_function`; `perturb` writes a nonzero byte at that offset.
#[derive(Clone, Copy)]
pub(crate) enum Params {
    /// Exactly `parms_size` zeroed bytes followed by non-zero 0xA5 sentinel bytes (no zero padding).
    Tight { perturb: Option<usize> },
    /// Zeroed storage of twice the size (the layout that hid the double-offset read).
    Padded { perturb: Option<usize> },
}

impl Params {
    const TIGHT: Self = Self::Tight { perturb: None };

    fn storage(self, parms_size: usize) -> Vec<u64> {
        let (mut storage, perturb) = match self {
            Self::Tight { perturb } => {
                (vec![0xA5A5_A5A5_A5A5_A5A5_u64; (parms_size + 64).div_ceil(8)], perturb)
            }
            Self::Padded { perturb } => (vec![0u64; parms_size / 4 + 16], perturb),
        };
        let bytes = storage.as_mut_ptr().cast::<u8>();
        // SAFETY: the allocation is at least `parms_size + 64` bytes.
        unsafe {
            if matches!(self, Self::Tight { .. }) {
                ptr::write_bytes(bytes, 0, parms_size);
            }
            if let Some(offset) = perturb {
                *bytes.add(offset) = 1;
            }
        }
        storage
    }
}

/// Sends one scenario from the sender side, returning the datagram when bytes were queued.
unsafe fn send(
    access: CoreAccess<'_>,
    rig: &Rig,
    index: usize,
    state: State,
    rpc: Option<*mut UFunction>,
    params: Params,
    line: &mut String,
) -> (Option<Vec<u8>>, bool, String) {
    let sender = rig.sender;
    // SAFETY: rig records are live canonical allocations.
    unsafe {
        let initial = state.bits & 2 != 0 && rpc.is_none();
        apply(state, sender.actor, rig.info, rig.is_pawn, rig.marker);
        (*sender.pawn.cast::<APlayerPawn>()).player =
            if state.bits & 1 != 0 { sender.connection.cast() } else { ptr::null_mut() };
        reset_recent(sender.channel, rig.class);
        (*sender.channel.cast::<UChannel>()).open_packet_id =
            if initial { crate::prim::INDEX_NONE } else { 0 };
        (*sender.connection).out_packet_id = index as i32 + 1;
        crate::connection_owner::init_out(access, sender.connection).expect("reset sender packet writer");
        if rpc.is_none() {
            // Script-declared replicated variables differ from Recent only if the scenario perturbs
            // them: flip stored bits of the plain net properties selected by the state and index.
            // Bool properties share one storage word, so each distinct storage is perturbed at most once.
            let mut perturbed = Vec::new();
            for (position, property) in rig.props.iter().enumerate() {
                if property.plain
                    && ((state.bits >> (position % 16)) ^ (index as u32 >> position)) & 1 == 1
                    && !perturbed.contains(&property.offset)
                {
                    perturbed.push(property.offset);
                    let first = sender.actor.cast::<u8>().add(property.offset);
                    if property.float_like {
                        *first ^= 1;
                    } else {
                        for byte in 0..property.size.min(4) {
                            *first.add(byte) ^= 0xff;
                        }
                    }
                }
            }
        }
        let differing = rig
            .props
            .iter()
            .filter(|property| {
                std::slice::from_raw_parts(sender.actor.cast::<u8>().add(property.offset), property.size)
                    != std::slice::from_raw_parts(
                        (*sender.channel).recent.data.cast::<u8>().add(property.offset),
                        property.size,
                    )
            })
            .count();
        let _ = write!(
            line,
            "|D {differing}/{} pre={} pre-recent={} rnum={}",
            rig.props.len(),
            dump(&rig.props, sender.actor.cast()),
            dump(&rig.props, (*sender.channel).recent.data.cast()),
            (*sender.channel).recent.num,
        );
        logs();
        let result = match rpc {
            None => crate::actor_channel_owner::replicate_actor(access, sender.channel),
            Some(function) => {
                let mut parameters = params.storage((*function).parms_size as usize);
                crate::actor_channel_owner::send_remote_function(
                    access,
                    sender.actor,
                    sender.connection,
                    function,
                    parameters.as_mut_ptr().cast(),
                    true,
                )
            }
        };
        let packet = datagram(sender.connection);
        let _ = write!(
            line,
            "|S {} bits={} pkt={} eval={} reps={}/{} dirty={} flags={} props={} recent={} log={}",
            if result.is_ok() { "ok" } else { "err" },
            (*sender.connection).out.num,
            packet.as_deref().map(hex).unwrap_or_default(),
            bytes_of(&(*sender.channel).rep_eval),
            (*sender.channel).num_reps,
            (*rig.level).num_reps,
            bytes_of(&(*sender.channel).dirty),
            flags(sender.actor),
            dump(&rig.props, sender.actor.cast()),
            dump(&rig.props, (*sender.channel).recent.data.cast()),
            logs()
        );
        (packet, initial, outcome(&result))
    }
}

unsafe fn receive(
    access: CoreAccess<'_>,
    rig: &Rig,
    state: State,
    packet: &[u8],
    line: &mut String,
) -> (bool, bool, String) {
    let receiver = rig.receiver;
    // SAFETY: rig records are live canonical allocations.
    unsafe {
        apply(state, receiver.actor, rig.info, rig.is_pawn, rig.marker);
        let owned = state.bits & (1 << 12) != 0;
        (*receiver.pawn.cast::<APlayerPawn>()).player =
            if owned { receiver.connection.cast() } else { ptr::null_mut() };
        reset_recent(receiver.channel, rig.class);
        (*receiver.channel.cast::<UChannel>()).open_packet_id = 0;
        crate::connection_owner::init_out(access, receiver.connection).expect("reset receiver packet writer");
        logs();
        let result = crate::connection_owner::received_raw_packet(
            access,
            receiver.connection,
            packet.as_ptr(),
            packet.len() as i32,
        );
        let _ = write!(
            line,
            "|R {} flags={} props={} recent={} ackbits={} log={}",
            if result.is_ok() { "ok" } else { "err" },
            flags(receiver.actor),
            dump(&rig.props, receiver.actor.cast()),
            dump(&rig.props, (*receiver.channel).recent.data.cast()),
            (*receiver.connection).out.num,
            logs()
        );
        (owned, result.is_ok(), outcome(&result))
    }
}

fn describe(state: State) -> String {
    format!(
        "{}/{}/{}/{}/{}/{}/{:x}/{}",
        state.role,
        state.remote,
        state.draw,
        state.physics,
        state.light,
        u8::from(state.ambient),
        state.bits,
        state.level
    )
}

/// Every property and RPC scenario through real channels on the given owner.
pub(crate) fn differential(access: CoreAccess<'_>, root: &Path) -> Vec<Row> {
    let chosen: Vec<State> = states().into_iter().filter(|state| state.level != 0).collect();
    let mut rows = Vec::new();
    let mut serial = 0;
    // SAFETY: objects are canonical and live until owner shutdown.
    unsafe {
        // Script-replicated actor classes (PlayerPawn is native-replicated: its properties use
        // the native list, while its RPC conditions are exercised below).
        let properties: Vec<usize> = (0..chosen.len()).step_by(4).collect();
        let chunks: Vec<(&str, &[usize])> = SCRIPT_REPLICATED
            .iter()
            .flat_map(|class| properties.chunks(40).map(move |chunk| (*class, chunk)))
            .collect();
        for (class_name, chunk) in chunks {
            serial += 1;
            let rig = build(access, root, serial, class_name);
            for &index in chunk {
                let sender = chosen[index];
                let receiver = chosen[(index * 7 + 3) % chosen.len()];
                let mut line =
                    format!("prop|{class_name}|{index}|s={}|r={}", describe(sender), describe(receiver));
                let (packet, initial, status) =
                    send(access, &rig, index, sender, None, Params::TIGHT, &mut line);
                let _ = write!(line, "|SE {status}");
                let (mut delivered, mut accepted, mut owned) = (false, false, false);
                match (&packet, initial) {
                    (Some(packet), false) => {
                        let (own, ok, status) = receive(access, &rig, receiver, packet, &mut line);
                        let _ = write!(line, "|RE {status}");
                        (delivered, accepted, owned) = (true, ok, own);
                    }
                    (None, _) => line.push_str("|R skipped(empty)"),
                    (Some(_), true) => line.push_str("|R skipped(initial open bunch needs actor spawn)"),
                }
                rows.push(Row { line, sent: packet.is_some(), delivered, accepted, owned, rpc: false });
            }
        }
        let stride = (chosen.len() / 24).max(1);
        let scenarios: Vec<usize> = (0..chosen.len()).step_by(stride).take(24).collect();
        serial += 1;
        let probe = build(access, root, serial, "Engine.PlayerPawn");
        let functions = probe.functions.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
        for (function_index, name) in functions.iter().enumerate() {
            serial += 1;
            let rig = build(access, root, serial, "Engine.PlayerPawn");
            let function = rig.functions[function_index].1;
            assert_eq!(&rig.functions[function_index].0, name, "deterministic function order");
            for &index in &scenarios {
                let sender = chosen[index];
                let receiver = chosen[(index * 5 + 11) % chosen.len()];
                let mut line = format!("rpc|{name}|{index}|s={}|r={}", describe(sender), describe(receiver));
                let (packet, _, status) =
                    send(access, &rig, index, sender, Some(function), Params::TIGHT, &mut line);
                let _ = write!(line, "|SE {status}");
                let (mut delivered, mut accepted, mut owned) = (false, false, false);
                match &packet {
                    Some(packet) => {
                        let (own, ok, status) = receive(access, &rig, receiver, packet, &mut line);
                        let _ = write!(line, "|RE {status}");
                        (delivered, accepted, owned) = (true, ok, own);
                    }
                    None => line.push_str("|R skipped(empty)"),
                }
                rows.push(Row { line, sent: packet.is_some(), delivered, accepted, owned, rpc: true });
            }
        }
    }
    rows
}

/// How the condition owner is made to fail.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tamper {
    /// Corrupt the frozen export identity of the declaring classes (fails in either owner).
    LinkerRow,
    /// Alter one expression byte in every audited PlayerPawn-reachable region (production only).
    Expression,
}

pub(crate) struct ErrorRun {
    pub(crate) rows: Vec<String>,
    pub(crate) errors: [String; 2],
    pub(crate) packet: Vec<u8>,
}

struct Restore(Vec<(*mut u8, u8)>);
impl Drop for Restore {
    fn drop(&mut self) {
        // SAFETY: each pointer addresses live frozen script or export-row storage of a loaded class.
        for (location, value) in self.0.drain(..) {
            unsafe {
                *location = value;
            }
        }
    }
}

struct RowRestore(Vec<(*mut UObject, i32)>);
impl Drop for RowRestore {
    fn drop(&mut self) {
        // SAFETY: the classes remain live until shutdown.
        for (object, row) in self.0.drain(..) {
            unsafe {
                (*object)._linker_index = row;
            }
        }
    }
}

/// Returns the restoring guard; dropping it undoes the alteration.
unsafe fn tamper(access: CoreAccess<'_>, mode: Tamper) -> Box<dyn std::any::Any> {
    const DECLARING: [&str; 4] = ["Engine.Actor", "Engine.Pawn", "Engine.PlayerPawn", "Engine.Teleporter"];
    // SAFETY: loaded canonical classes own the mutated rows and script bytes.
    unsafe {
        match mode {
            Tamper::LinkerRow => {
                let mut saved = Vec::new();
                for name in DECLARING {
                    let object = load(access, name).cast::<UObject>();
                    saved.push((object, (*object)._linker_index));
                }
                for (object, row) in &saved {
                    (**object)._linker_index = row.checked_add(1).expect("export row fits");
                }
                Box::new(RowRestore(saved))
            }
            Tamper::Expression => {
                let mut saved = Vec::new();
                for descriptor in REPLICATION_BINDINGS.iter().filter(|d| DECLARING.contains(&d.identity)) {
                    let class = load(access, descriptor.identity);
                    let original = hp2_core::replication_binding::condition_fingerprint(
                        access,
                        class,
                        descriptor.rep_offset,
                    )
                    .expect("untampered audited region");
                    let script = ptr::addr_of!((*class.cast::<UStruct>()).script).read_unaligned();
                    let bytes = script.data.cast::<u8>().add(descriptor.rep_offset as usize);
                    let mut altered = false;
                    for position in 0..original.expression_len as usize {
                        let value = *bytes.add(position);
                        *bytes.add(position) = value ^ 1;
                        match hp2_core::replication_binding::condition_fingerprint(
                            access,
                            class,
                            descriptor.rep_offset,
                        ) {
                            Ok(now) if now.expression_sha256 != original.expression_sha256 => {
                                saved.push((bytes.add(position), value));
                                altered = true;
                                break;
                            }
                            _ => *bytes.add(position) = value,
                        }
                    }
                    assert!(
                        altered,
                        "{}@{} has an alterable in-bounds byte",
                        descriptor.identity, descriptor.rep_offset
                    );
                }
                Box::new(Restore(saved))
            }
        }
    }
}

/// Which real channel path the forced failure exercises.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leg {
    /// Script-replicated Teleporter properties: the send loop and the receive loop both evaluate conditions.
    Property,
    /// `PlayerPawn.Suicide` RPC: the sender evaluates nothing; the receiver evaluates the function's condition.
    Rpc,
}

/// Forced condition failure on a real channel path, then the same wire after restoration.
///
/// Order: tamper → sender step (fails for properties, unaffected for RPC) → receiver rejects the
/// wire → restore → sender emits the genuine wire → receiver accepts it. `packet` is the genuine
/// untampered wire; when absent a prelude rig on this same owner produces it.
pub(crate) fn error_run(
    access: CoreAccess<'_>,
    root: &Path,
    mode: Tamper,
    leg: Leg,
    packet: Option<Vec<u8>>,
) -> ErrorRun {
    let sender_state = State {
        role: 4,
        remote: 3,
        draw: 3,
        physics: 2,
        light: 2,
        ambient: true,
        bits: 0xffff & !0b110,
        level: 2,
    };
    let receiver_state =
        State { role: 3, remote: 4, draw: 2, physics: 5, light: 1, ambient: false, bits: 1 << 12, level: 2 };
    let (class, name) = match leg {
        Leg::Property => ("Engine.Teleporter", None),
        Leg::Rpc => ("Engine.PlayerPawn", Some("Engine.PlayerPawn.Suicide")),
    };
    let function_of = |rig: &Rig| {
        name.map(|name| {
            rig.functions.iter().find(|(candidate, _)| candidate == name).expect("net function in cache").1
        })
    };
    // SAFETY: objects are canonical and live until owner shutdown.
    unsafe {
        let packet = match packet {
            Some(packet) => packet,
            None => {
                let prelude = build(access, root, 900, class);
                let mut scratch = String::new();
                send(access, &prelude, 0, sender_state, function_of(&prelude), Params::TIGHT, &mut scratch)
                    .0
                    .expect("untampered prelude emits bytes")
            }
        };
        let rig = build(access, root, 901, class);
        let function = function_of(&rig);
        let mut rows = Vec::new();
        let guard = tamper(access, mode);

        // `replicate_actor` advances the channel's replication counter before it evaluates conditions, so a
        // failed send leaves it incremented; the counter is part of the wire, so reset it to compare equal bytes.
        let reps_before = (*rig.sender.channel).num_reps;
        let mut line = String::new();
        let (during, _, sender_status) =
            send(access, &rig, 0, sender_state, function, Params::TIGHT, &mut line);
        match leg {
            Leg::Property => {
                assert!(
                    sender_status.starts_with("err:"),
                    "tampered sender condition must fail: {sender_status}: {line}"
                );
                // The sender's demo-recording RemoteRole substitution is undone before the error propagates.
                assert_eq!(
                    roles(rig.sender.actor),
                    format!("{}/{}", sender_state.role, sender_state.remote),
                    "sender Role/RemoteRole restored after the predicate error"
                );
            }
            Leg::Rpc => {
                assert_eq!(sender_status, "ok", "RPC send evaluates no condition");
                assert_eq!(
                    during.as_deref(),
                    Some(packet.as_slice()),
                    "RPC wire is independent of condition failure"
                );
            }
        }
        rows.push(strip_logs(&line));

        let mut line = String::new();
        let receiver_error = receive(access, &rig, receiver_state, &packet, &mut line).2;
        assert!(
            receiver_error.starts_with("err:"),
            "tampered receiver condition must fail: {receiver_error}"
        );
        // The receive path swaps Role/RemoteRole around the predicate; both are restored before the error propagates.
        assert_eq!(
            roles(rig.receiver.actor),
            format!("{}/{}", receiver_state.role, receiver_state.remote),
            "receiver Role/RemoteRole restored after the predicate error"
        );
        rows.push(strip_logs(&line));
        drop(guard);

        let mut line = String::new();
        let reps_after_failure = (*rig.sender.channel).num_reps;
        (*rig.sender.channel).num_reps = reps_before;
        let (emitted, _, status) = send(access, &rig, 0, sender_state, function, Params::TIGHT, &mut line);
        let _ = write!(line, "|num_reps before={reps_before} after-failure={reps_after_failure}");
        assert_eq!(status, "ok", "restored sender succeeds");
        let emitted = emitted.expect("restored sender emits bytes");
        match leg {
            Leg::Property => {
                assert_eq!(emitted, packet, "restored sender wire equals the genuine untampered wire")
            }
            // The tampered RPC send already succeeded and consumed the channel's reliable sequence, so this
            // second bunch legitimately differs from `packet`; the sender-side equality is the `during` check above.
            Leg::Rpc => assert!(!emitted.is_empty(), "restored RPC sender emits a bunch"),
        }
        rows.push(strip_logs(&line));

        let mut line = String::new();
        let (_, accepted, _) = receive(access, &rig, receiver_state, &packet, &mut line);
        assert!(accepted, "restored receiver accepts the genuine wire: {line}");
        rows.push(strip_logs(&line));
        ErrorRun { rows, errors: [sender_status, receiver_error], packet }
    }
}

/// Logs name per-object text; the error text itself is compared separately.
fn strip_logs(line: &str) -> String {
    line.split('|')
        .filter(|part| !part.is_empty())
        .map(|part| part.split(" log=").next().unwrap_or(part))
        .collect::<Vec<_>>()
        .join("|")
}

/// Offset of the function's last parameter when it is a scalar (byte/int/float) stored in the upper half of
/// the parameter block, i.e. where a doubled property offset leaves a tight buffer.
unsafe fn tail_scalar_parameter(access: CoreAccess<'_>, function: *mut UFunction) -> Option<usize> {
    // SAFETY: `function` is a loaded canonical function; children are canonical fields.
    unsafe {
        let property_class = access.native_class("Core.Property").unwrap();
        let mut last = None;
        let mut field = (*function.cast::<UStruct>()).children.cast::<UField>();
        while !field.is_null() {
            if hp2_core::object_model::is_a(field.cast(), property_class.cast()) {
                let property = field.cast::<UProperty>();
                let flags = (*property).property_flags;
                if flags
                    & (hp2_core::class_metadata::METADATA_CPF_PARM
                        | hp2_core::class_metadata::METADATA_CPF_RETURN)
                    == hp2_core::class_metadata::METADATA_CPF_PARM
                {
                    last = Some(property);
                }
            }
            field = (*field).next.cast();
        }
        let property = last?;
        let kind = text(access.object_path_text((*property.cast::<UObject>()).class.cast()).unwrap());
        let scalar = matches!(kind.as_str(), "Core.ByteProperty" | "Core.IntProperty" | "Core.FloatProperty");
        let offset = (*property).offset as usize;
        (scalar && (*property).array_dim == 1 && offset * 2 >= (*function).parms_size as usize)
            .then_some(offset)
    }
}

/// Regression for `send_remote_function`'s identical-to-default test: it must read the base parameter block
/// (`Matches(Parms, NULL, 0)`), never `Parms + Offset`. The parameter block is exactly `parms_size` bytes,
/// followed by non-zero sentinel bytes: a read at twice the offset sees the sentinel and would send the
/// default parameter. For each qualifying RPC the tight-buffer wire must equal the zero-padded wire, a
/// default last parameter sends bit 0 and a non-default one sends bit 1 plus its serialized value.
pub(crate) fn tight_parameter_regression(access: CoreAccess<'_>, root: &Path) -> String {
    let sender_state = State {
        role: 4,
        remote: 3,
        draw: 3,
        physics: 2,
        light: 2,
        ambient: true,
        bits: 0xffff & !0b110,
        level: 2,
    };
    // SAFETY: rigs and functions are canonical objects retained until owner shutdown.
    unsafe {
        let probe = build(access, root, 3000, "Engine.PlayerPawn");
        let mut qualifying: Vec<(String, usize)> = probe
            .functions
            .iter()
            .filter_map(|(name, function)| {
                tail_scalar_parameter(access, *function).map(|offset| (name.clone(), offset))
            })
            .collect();
        qualifying.sort();
        qualifying.dedup();
        assert!(
            qualifying.len() >= 3,
            "frozen PlayerPawn net functions with a tail scalar parameter: {qualifying:?}"
        );
        let mut report = String::new();
        for (serial, (name, offset)) in qualifying.iter().enumerate() {
            let run = |params: Params, slot: usize| {
                let rig = build(access, root, 3001 + serial * 4 + slot, "Engine.PlayerPawn");
                let function = rig
                    .functions
                    .iter()
                    .find(|(candidate, _)| candidate == name)
                    .expect("net function in cache")
                    .1;
                let mut line = String::new();
                let (packet, _, status) =
                    send(access, &rig, 0, sender_state, Some(function), params, &mut line);
                assert_eq!(status, "ok", "{name}: {line}");
                (packet.expect("RPC emitted bytes"), (*rig.sender.connection).out.num)
            };
            let (tight_default, tight_default_bits) = run(Params::Tight { perturb: None }, 0);
            let (padded_default, padded_default_bits) = run(Params::Padded { perturb: None }, 1);
            let (tight_set, tight_set_bits) = run(Params::Tight { perturb: Some(*offset) }, 2);
            let (padded_set, padded_set_bits) = run(Params::Padded { perturb: Some(*offset) }, 3);
            assert_eq!(
                (&tight_default, tight_default_bits),
                (&padded_default, padded_default_bits),
                "{name}: default tail parameter depends on bytes beyond the parameter block"
            );
            assert_eq!(
                (&tight_set, tight_set_bits),
                (&padded_set, padded_set_bits),
                "{name}: non-default tail parameter depends on bytes beyond the parameter block"
            );
            assert!(
                tight_set_bits >= tight_default_bits + 2,
                "{name}: non-default tail parameter sends bit 1 and its value ({tight_default_bits} -> {tight_set_bits})"
            );
            assert_ne!(tight_default, tight_set, "{name}: wire reflects the parameter value");
            let _ = writeln!(
                report,
                "{name} tail@{offset} default bits={tight_default_bits} pkt={} nondefault bits={tight_set_bits} pkt={}",
                hex(&tight_default),
                hex(&tight_set)
            );
        }
        report
    }
}
