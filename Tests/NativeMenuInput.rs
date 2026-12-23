//! Test-only injected library: post Cocoa events to this process's own window.
//! The parent writes atomic move, button, focus and own-window capture commands.
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};

#[repr(C)]
#[derive(Clone, Copy)]
struct Point { x: f64, y: f64 }
#[repr(C)]
#[derive(Clone, Copy)]
struct Size { width: f64, height: f64 }
#[repr(C)]
#[derive(Clone, Copy)]
struct Rect { origin: Point, size: Size }

type Id = *mut c_void;
type Sel = *const c_void;

#[link(name = "AppKit", kind = "framework")]
extern "C" {}
#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn object_getClassName(object: Id) -> *const c_char;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> Id;
    fn objc_autoreleasePoolPop(pool: Id);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: Id);
    fn CFURLCreateFromFileSystemRepresentation(allocator: Id, bytes: *const u8, length: isize, is_directory: u8) -> Id;
    fn CFStringCreateWithCString(allocator: Id, text: *const c_char, encoding: u32) -> Id;
}
#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    fn CGImageDestinationCreateWithURL(url: Id, image_type: Id, count: usize, options: Id) -> Id;
    fn CGImageDestinationAddImage(destination: Id, image: Id, properties: Id);
    fn CGImageDestinationFinalize(destination: Id) -> u8;
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {}
extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}
extern "C" {
    static _NSConcreteGlobalBlock: u8;
    static _dispatch_main_q: u8;
    fn dispatch_time(when: u64, delta: i64) -> u64;
    fn dispatch_after_f(when: u64, queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

static LAST: AtomicU64 = AtomicU64::new(0);
static MONITOR_WINDOW: AtomicIsize = AtomicIsize::new(0);

// These are the exact Objective-C method signatures used below on arm64 macOS.
macro_rules! send {
    ($object:expr, $name:literal, ($($arg:expr => $ty:ty),*), $ret:ty) => {{
        let selector = sel_registerName(concat!($name, "\0").as_ptr().cast());
        let call: unsafe extern "C" fn(Id, Sel, $($ty),*) -> $ret = std::mem::transmute(objc_msgSend as *const ());
        call($object, selector, $($arg),*)
    }};
}

#[repr(C)]
struct BlockDescriptor { reserved: usize, size: usize }
#[repr(C)]
struct MonitorBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*const MonitorBlock, Id) -> Id,
    descriptor: &'static BlockDescriptor,
}
// SAFETY: the global block and its descriptor are immutable and have no captures.
unsafe impl Sync for MonitorBlock {}
static MONITOR_DESCRIPTOR: BlockDescriptor = BlockDescriptor { reserved: 0, size: std::mem::size_of::<MonitorBlock>() };
static MONITOR: MonitorBlock = MonitorBlock {
    isa: (&raw const _NSConcreteGlobalBlock).cast(),
    flags: 1 << 28,
    reserved: 0,
    invoke: observe_event,
    descriptor: &MONITOR_DESCRIPTOR,
};

unsafe extern "C" fn observe_event(_: *const MonitorBlock, event: Id) -> Id {
    let number: isize = send!(event, "eventNumber", (), isize);
    let kind: usize = send!(event, "type", (), usize);
    let window: isize = send!(event, "windowNumber", (), isize);
    if window == MONITOR_WINDOW.load(Ordering::Relaxed) && (kind != 5 || number as u64 == LAST.load(Ordering::Relaxed)) {
        let point: Point = send!(event, "locationInWindow", (), Point);
        println!("HP2_NATIVE_DEQUEUED id={number} type={kind} window={window} x={} y={}", point.x, point.y);
    }
    event
}

unsafe fn class_name(object: Id) -> String {
    if object.is_null() { return "none".into(); }
    let name = object_getClassName(object);
    if name.is_null() { return "<unknown>".into(); }
    std::ffi::CStr::from_ptr(name).to_string_lossy().into_owned()
}

fn schedule() {
    // SAFETY: dispatch retains the main queue; callback has C ABI and no context.
    unsafe { dispatch_after_f(dispatch_time(0, 50_000_000), (&raw const _dispatch_main_q).cast(), std::ptr::null_mut(), poll); }
}

extern "C" fn poll(_: *mut c_void) {
    // SAFETY: callbacks execute serially on the AppKit main queue, with a pool
    // covering all temporary Cocoa objects. Each selector's ABI matches its call.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        if let Err(error) = process_command() {
            eprintln!("HP2_NATIVE_INPUT_ERROR {error}");
        }
        objc_autoreleasePoolPop(pool);
    }
    schedule();
}

unsafe fn process_command() -> Result<(), String> {
    let Some(path) = std::env::var_os("HP2_NATIVE_INPUT_COMMAND") else { return Ok(()) };
    let command = match std::fs::read_to_string(path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let mut fields = command.trim_end().splitn(3, ' ');
    let sequence: u64 = fields.next().ok_or("missing sequence")?.parse().map_err(|_| "invalid sequence")?;
    let kind = fields.next().ok_or("missing command")?;
    let argument = fields.next().ok_or("missing argument")?;
    if sequence <= LAST.load(Ordering::Relaxed) { return Ok(()); }
    let app_class = objc_getClass(c"NSApplication".as_ptr());
    let event_class = objc_getClass(c"NSEvent".as_ptr());
    if app_class.is_null() || event_class.is_null() { return Ok(()); }
    let app: Id = send!(app_class, "sharedApplication", (), Id);
    let windows: Id = send!(app, "windows", (), Id);
    let count: usize = send!(windows, "count", (), usize);
    let mut target = None;
    for index in 0..count {
        let window: Id = send!(windows, "objectAtIndex:", (index => usize), Id);
        let visible: i8 = send!(window, "isVisible", (), i8);
        let view: Id = send!(window, "contentView", (), Id);
        if visible == 0 || view.is_null() { continue; }
        let bounds: Rect = send!(view, "bounds", (), Rect);
        if bounds.size.width < 320.0 || bounds.size.height < 240.0 { continue; }
        if target.is_some() { return Err("multiple eligible child windows".into()); }
        target = Some((window, view, bounds));
    }
    let Some((window, view, bounds)) = target else { return Ok(()) };
    let number: isize = send!(window, "windowNumber", (), isize);
    let backing: f64 = send!(window, "backingScaleFactor", (), f64);
    if kind == "visible" || kind == "capture" {
        let active: i8 = send!(app, "isActive", (), i8);
        let key: i8 = send!(window, "isKeyWindow", (), i8);
        let occlusion: usize = send!(window, "occlusionState", (), usize);
        let miniaturized: i8 = send!(window, "isMiniaturized", (), i8);
        let active_space: i8 = send!(window, "isOnActiveSpace", (), i8);
        if active == 0 || key == 0 || occlusion & 2 == 0 || miniaturized != 0 || active_space == 0 {
            return Err(format!("desktop window unavailable: active={active} key={key} occlusion={occlusion} miniaturized={miniaturized} active_space={active_space}"));
        }
        if kind == "visible" {
            LAST.store(sequence, Ordering::Relaxed);
            println!("HP2_NATIVE_VISIBLE id={sequence} window={number} occlusion={occlusion}");
            return Ok(());
        }
    }
    if kind == "focus" {
        MONITOR_WINDOW.store(number, Ordering::Relaxed);
        let monitor: Id = send!(event_class, "addLocalMonitorForEventsMatchingMask:handler:",
            ((1usize << 1) | (1usize << 2) | (1usize << 5) => usize,
             (&raw const MONITOR).cast::<c_void>() => *const c_void), Id);
        if monitor.is_null() { return Err("Cocoa local event monitor unavailable".into()); }
        let _: () = send!(app, "activateIgnoringOtherApps:", (1i8 => i8), ());
        let _: () = send!(window, "makeKeyAndOrderFront:", (std::ptr::null_mut() => Id), ());
        LAST.store(sequence, Ordering::Relaxed);
        println!("HP2_NATIVE_FOCUS id={sequence} window={number}");
        return Ok(());
    }
    if kind == "capture" {
        let active: i8 = send!(app, "isActive", (), i8);
        let key: i8 = send!(window, "isKeyWindow", (), i8);
        let occlusion: usize = send!(window, "occlusionState", (), usize);
        let main: i8 = send!(window, "isMainWindow", (), i8);
        let miniaturized: i8 = send!(window, "isMiniaturized", (), i8);
        let active_space: i8 = send!(window, "isOnActiveSpace", (), i8);
        let window_frame: Rect = send!(window, "frame", (), Rect);
        let screen: Id = send!(window, "screen", (), Id);
        let screen_frame = if screen.is_null() {
            "none".to_string()
        } else {
            let rect: Rect = send!(screen, "frame", (), Rect);
            format!("({},{},{},{})", rect.origin.x, rect.origin.y, rect.size.width, rect.size.height)
        };
        println!("HP2_NATIVE_WINDOW_STATE active={active} key={key} main={main} miniaturized={miniaturized} active_space={active_space} occlusion={occlusion} window_frame=({},{},{},{}) screen_frame={screen_frame}", window_frame.origin.x, window_frame.origin.y, window_frame.size.width, window_frame.size.height);
        let frame: Rect = send!(view, "frame", (), Rect);
        let layer: Id = send!(view, "layer", (), Id);
        if layer.is_null() {
            println!("HP2_NATIVE_WINDOW active={active} key={key} occlusion={occlusion} view_frame=({},{},{},{}) view_bounds=({},{},{},{}) layer=none", frame.origin.x, frame.origin.y, frame.size.width, frame.size.height, bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height);
        } else {
            let name_ptr = object_getClassName(layer);
            let name = if name_ptr.is_null() { "<unknown>".into() } else { std::ffi::CStr::from_ptr(name_ptr).to_string_lossy() };
            let layer_frame: Rect = send!(layer, "frame", (), Rect);
            let layer_bounds: Rect = send!(layer, "bounds", (), Rect);
            let contents_scale: f64 = send!(layer, "contentsScale", (), f64);
            let metal_class = objc_getClass(c"CAMetalLayer".as_ptr());
            let metal: i8 = if metal_class.is_null() { 0 } else { send!(layer, "isKindOfClass:", (metal_class => Id), i8) };
            let drawable = if metal != 0 { Some(send!(layer, "drawableSize", (), Size)) } else { None };
            let drawable = drawable.map(|size| format!("{}x{}", size.width, size.height)).unwrap_or_else(|| "n/a".into());
            println!("HP2_NATIVE_WINDOW active={active} key={key} occlusion={occlusion} view_frame=({},{},{},{}) view_bounds=({},{},{},{}) layer={name} layer_frame=({},{},{},{}) layer_bounds=({},{},{},{}) contents_scale={contents_scale} drawable={drawable}", frame.origin.x, frame.origin.y, frame.size.width, frame.size.height, bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height, layer_frame.origin.x, layer_frame.origin.y, layer_frame.size.width, layer_frame.size.height, layer_bounds.origin.x, layer_bounds.origin.y, layer_bounds.size.width, layer_bounds.size.height);
        }
        capture(number, argument)?;
        LAST.store(sequence, Ordering::Relaxed);
        println!("HP2_NATIVE_CAPTURE id={sequence} window={number} width={} height={} backing_scale={backing}", bounds.size.width, bounds.size.height);
        return Ok(());
    }
    let event_type = match kind {
        "move" => 5usize,
        "down" => 1usize,
        "up" => 2usize,
        _ => return Err("unknown command".into()),
    };
    let mut coordinates = argument.split_whitespace();
    let x: f64 = coordinates.next().ok_or("missing x")?.parse().map_err(|_| "invalid x")?;
    let y: f64 = coordinates.next().ok_or("missing y")?.parse().map_err(|_| "invalid y")?;
    if coordinates.next().is_some() || !(0.0..640.0).contains(&x) || !(0.0..480.0).contains(&y) {
        return Err("invalid command coordinates".into());
    }
    let scale = (bounds.size.width / 640.0).min(bounds.size.height / 480.0);
    let flipped: i8 = send!(view, "isFlipped", (), i8);
    let top_y = (bounds.size.height - 480.0 * scale) / 2.0 + y * scale;
    let local = Point {
        x: bounds.origin.x + (bounds.size.width - 640.0 * scale) / 2.0 + x * scale,
        y: bounds.origin.y + if flipped != 0 { top_y } else { bounds.size.height - top_y },
    };
    let point: Point = send!(view, "convertPoint:toView:", (local => Point, std::ptr::null_mut() => Id), Point);
    let parent: Id = send!(view, "superview", (), Id);
    let parent_point: Point = send!(view, "convertPoint:toView:", (local => Point, parent => Id), Point);
    let hit: Id = send!(view, "hitTest:", (parent_point => Point), Id);
    let responder: Id = send!(window, "firstResponder", (), Id);
    println!("HP2_NATIVE_HIT id={sequence} content={} hit={} first_responder={} hit_is_content={} flipped={flipped} local=({},{}) parent=({},{})",
        class_name(view), class_name(hit), class_name(responder), hit == view,
        local.x, local.y, parent_point.x, parent_point.y);
    let process_info_class = objc_getClass(c"NSProcessInfo".as_ptr());
    let process_info: Id = send!(process_info_class, "processInfo", (), Id);
    let timestamp: f64 = send!(process_info, "systemUptime", (), f64);
    let pressure = if event_type == 1 { 1.0f32 } else { 0.0f32 };
    let clicks = if event_type == 5 { 0isize } else { 1isize };
    let event: Id = send!(event_class, "mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:",
        (event_type => usize, point => Point, 0usize => usize, timestamp => f64, number => isize,
         std::ptr::null_mut() => Id, sequence as isize => isize, clicks => isize, pressure => f32), Id);
    if event.is_null() { return Err("Cocoa could not create mouse event".into()); }
    let _: () = send!(app, "postEvent:atStart:", (event => Id, 0i8 => i8), ());
    LAST.store(sequence, Ordering::Relaxed);
    println!("HP2_NATIVE_INPUT id={sequence} event_source=CocoaNSEvent phase={kind} width={} height={} backing_scale={backing} x={} y={}", bounds.size.width, bounds.size.height, point.x, point.y);
    Ok(())
}

unsafe fn capture(window: isize, path: &str) -> Result<(), String> {
    // The API is absent on some newer systems, so resolve it without a hard
    // link. This captures only the window owned by this test process.
    let symbol = dlsym((-2isize) as Id, c"CGWindowListCreateImage".as_ptr());
    if symbol.is_null() { return Err("own-window capture API unavailable".into()); }
    let create: unsafe extern "C" fn(Rect, u32, u32, u32) -> Id = std::mem::transmute(symbol);
    let null_rect = Rect { origin: Point { x: f64::INFINITY, y: f64::INFINITY }, size: Size { width: 0.0, height: 0.0 } };
    let image = create(null_rect, 1 << 3, window as u32, (1 << 0) | (1 << 3));
    if image.is_null() { return Err("own-window capture returned no image".into()); }
    let bytes = path.as_bytes();
    let url = CFURLCreateFromFileSystemRepresentation(std::ptr::null_mut(), bytes.as_ptr(), bytes.len() as isize, 0);
    let image_type = CFStringCreateWithCString(std::ptr::null_mut(), c"public.png".as_ptr(), 0x0800_0100);
    if url.is_null() || image_type.is_null() {
        if !url.is_null() { CFRelease(url); }
        if !image_type.is_null() { CFRelease(image_type); }
        CFRelease(image);
        return Err("own-window capture URL/type allocation failed".into());
    }
    let destination = CGImageDestinationCreateWithURL(url, image_type, 1, std::ptr::null_mut());
    let ok = if destination.is_null() { false } else {
        CGImageDestinationAddImage(destination, image, std::ptr::null_mut());
        let result = CGImageDestinationFinalize(destination) != 0;
        CFRelease(destination);
        result
    };
    CFRelease(image_type);
    CFRelease(url);
    CFRelease(image);
    if !ok { return Err("own-window PNG capture failed".into()); }
    Ok(())
}

extern "C" fn initialize() { schedule(); }

// The test process opts in with DYLD_INSERT_LIBRARIES; no shipping hook is used.
#[used]
#[link_section = "__DATA,__mod_init_func"]
static INITIALIZE: extern "C" fn() = initialize;
