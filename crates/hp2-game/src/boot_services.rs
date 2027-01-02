use hp2_abi::engine::generated::UGameEngine;
use hp2_core::core_access::{CoreOptions, CoreProcessMode, RuntimeError, RuntimeResult};
use hp2_engine::EngineOwner;
use hp2_launcher::boot::{
    Hp2LauncherBootLeaf as Leaf, Hp2LauncherBootServices, Hp2LauncherBootValue,
};
use std::{ffi::c_void, fs, io::Write, path::PathBuf, ptr};

#[cfg(test)]
mod unwind_tests;

const SCRIPT_MODE_ENV: &str = "HP2_SCRIPT_MODE";

#[cfg(test)]
pub(crate) fn new_fixture_engine_owner(options: CoreOptions) -> RuntimeResult<EngineOwner> {
    #[cfg(feature = "compiled-scripts")]
    let owner = EngineOwner::new(options);
    #[cfg(all(not(feature = "compiled-scripts"), feature = "script-interpreter"))]
    let owner = EngineOwner::new_retail_bytecode(options);
    owner
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScriptBackend {
    Compiled,
    RetailBytecode,
}

fn select_script_backend(value: Option<&std::ffi::OsStr>) -> RuntimeResult<ScriptBackend> {
    let backend = match value.map(std::ffi::OsStr::to_str) {
        None | Some(Some("production")) if cfg!(feature = "script-interpreter") => {
            ScriptBackend::RetailBytecode
        }
        None | Some(Some("production" | "compiled-rust")) => ScriptBackend::Compiled,
        Some(Some("retail-bytecode")) => ScriptBackend::RetailBytecode,
        _ => return Err(RuntimeError::new(
            "HP2_SCRIPT_MODE must be unset, 'production', 'compiled-rust', or 'retail-bytecode'",
        )),
    };
    match backend {
        ScriptBackend::Compiled if !cfg!(feature = "compiled-scripts") => {
            Err(RuntimeError::new("The 'compiled-rust' mode requires the compiled-scripts feature"))
        }
        ScriptBackend::RetailBytecode if !cfg!(feature = "script-interpreter") => {
            Err(RuntimeError::new("The 'retail-bytecode' mode requires the script-interpreter feature"))
        }
        _ => Ok(backend),
    }
}

fn extract_mod_roots(args: &mut Vec<String>) -> RuntimeResult<Vec<PathBuf>> {
    let mut roots = Vec::new();
    let mut invalid = false;
    let mut index = 0;
    args.retain(|arg| {
        let is_program = index == 0;
        index += 1;
        if is_program {
            return true;
        }
        if arg == "--mod" {
            invalid = true;
            return false;
        }
        if let Some(path) = arg.strip_prefix("--mod=") {
            if path.is_empty() {
                invalid = true;
            } else {
                roots.push(PathBuf::from(path));
            }
            return false;
        }
        true
    });
    if invalid {
        Err(RuntimeError::new("--mod requires a nonempty path: use --mod=PATH"))
    } else {
        Ok(roots)
    }
}

#[cfg(test)]
mod mod_argument_tests {
    use super::extract_mod_roots;
    use std::path::PathBuf;

    #[test]
    fn extracts_repeated_paths_without_changing_other_arguments() {
        let mut args = ["game", "-LOG", "--mod=first path", "Map", "--mod=a=b", "-LAZY"]
            .into_iter()
            .map(String::from)
            .collect();
        let roots = extract_mod_roots(&mut args).expect("valid selections");
        assert_eq!(roots, [PathBuf::from("first path"), PathBuf::from("a=b")]);
        assert_eq!(args, ["game", "-LOG", "Map", "-LAZY"]);
    }

    #[test]
    fn no_selection_preserves_arguments() {
        let mut args = vec!["game".to_owned(), "--model=anything".to_owned()];
        assert!(extract_mod_roots(&mut args).expect("no selections").is_empty());
        assert_eq!(args, ["game", "--model=anything"]);
    }

    #[test]
    fn rejects_bare_and_empty_selection() {
        for invalid in ["--mod", "--mod="] {
            let mut args = vec!["game".to_owned(), invalid.to_owned()];
            let error = extract_mod_roots(&mut args).expect_err("invalid selection");
            assert!(error.to_string().contains("--mod"));
        }
    }
}

static LOG_TO_STDOUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(super) struct BootHost {
    pub(super) args: Vec<String>,
    mod_roots: RuntimeResult<Vec<PathBuf>>,
    verified_retail: Option<hp2_bootstrap_paths::bootstrap_paths::VerifiedRetail>,
    pub(super) data_root: Option<PathBuf>,
    pub(super) user_root: Option<PathBuf>,
    pub(super) system_ini: Option<PathBuf>,
    pub(super) user_ini: Option<PathBuf>,
    pub(super) override_root: Option<String>,
    pub(super) forwarded: String,
    pub(super) engine_command_line: String,
    // Reporters must detach before their owner is dropped during unwinding.
    pub(super) reporters: Option<crate::reporters::RuntimeReporters>,
    pub(super) owner: Option<EngineOwner>,
    pub(super) engine: *mut UGameEngine,
    pub(super) splash: Option<hp2_platform::launcher_splash::SplashHandle>,
    pub(super) is_client: bool,
    pub(super) lazy_load: bool,
    pub(super) is_started: bool,
    pub(super) is_guarded: bool,
    pub(super) exit_requested: bool,
    pub(super) fixed_delta: f32,
    pub(super) test_ticks: i32,
    pub(super) first_error: Option<RuntimeError>,
}

impl BootHost {
    pub fn new(mut args: Vec<String>) -> Self {
        let mod_roots = extract_mod_roots(&mut args);
        Self {
            args,
            mod_roots,
            verified_retail: None,
            data_root: None,
            user_root: None,
            system_ini: None,
            user_ini: None,
            forwarded: String::new(),
            engine_command_line: String::new(),
            override_root: None,
            owner: None,
            engine: ptr::null_mut(),
            reporters: None,
            splash: None,
            is_client: false,
            lazy_load: false,
            is_started: false,
            is_guarded: false,
            exit_requested: false,
            fixed_delta: 0.0,
            test_ticks: 0,
            first_error: None,
        }
    }

    pub fn services(&mut self) -> Hp2LauncherBootServices {
        Hp2LauncherBootServices {
            context: (self as *mut Self).cast(),
            call: Self::invoke,
        }
    }

    unsafe extern "C" fn invoke(
        context: *mut c_void,
        leaf: Leaf,
        arg: i32,
        scalar: f32,
        out: *mut Hp2LauncherBootValue,
    ) -> i32 {
        let host = context.cast::<Self>();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            match leaf {
                Leaf::RunMainLoop => crate::main_loop_services::run(host, arg, scalar),
                Leaf::CreateEngine => {
                    unsafe { Self::create_engine_raw(host)? };
                    unsafe { (*out).integer = i32::from(!(*host).engine.is_null()) };
                    Ok(())
                }
                Leaf::SdlInit => {
                    if let Some(owner) = unsafe { (*host).owner.as_ref() } {
                        hp2_engine::display_options::publish_boot_preferences(owner.access());
                    }
                    unsafe { (*out).integer = if hp2_platform::background_mode() {
                        0
                    } else {
                        hp2_platform::launcher_boot_video::init_video_and_joystick()
                    } };
                    Ok(())
                }
                Leaf::ShowSplashFile => {
                    if !hp2_platform::background_mode() {
                        let path = unsafe { (&*host).splash_path(arg) };
                        if let Ok(bytes) = fs::read(path) {
                            let splash = hp2_platform::launcher_splash::show_splash(&bytes);
                            unsafe { (*host).splash = Some(splash) };
                        }
                    }
                    Ok(())
                }
                Leaf::HideSplashLeaf => {
                    let splash = unsafe { (*host).splash.take() };
                    if let Some(splash) = splash {
                        unsafe { hp2_platform::launcher_splash::hide_splash(splash) };
                    }
                    Ok(())
                }
                Leaf::CleanUpOnExitLeaf => unsafe { Self::clean_engine_raw(host) },
                _ => unsafe { (&mut *host).call(leaf, arg, scalar, &mut *out) },
            }
        }));
        unsafe { Self::leaf_status(host, result) }
    }

    /// The status `invoke` returns for a leaf's caught result. The iOS driver runs
    /// the `RunMainLoop` leaf across several callbacks and maps its result here.
    ///
    /// # Safety
    /// `host` is the live boot host that `services` points at.
    pub(super) unsafe fn leaf_status(host: *mut Self, result: std::thread::Result<RuntimeResult<()>>) -> i32 {
        match result {
            Ok(Ok(())) => hp2_platform::native_window::event_error().unwrap_or(0),
            Ok(Err(error)) => {
                unsafe { (&mut *host).retain(error) };
                1
            }
            Err(_) => {
                unsafe { (&mut *host).retain(RuntimeError::new("panic in Rust game boot service")) };
                1
            }
        }
    }

    pub(super) fn retain(&mut self, error: RuntimeError) {
        if self.first_error.is_none() {
            self.first_error = Some(error);
        }
    }
    pub(super) fn fail_status(&mut self, status: i32) -> i32 {
        let message = match self.first_error.take() {
            Some(error) => error.to_string(),
            None => format!("launcher service failed ({status})"),
        };
        eprintln!("hp2_game: {message}");
        #[cfg(any(unix, windows))]
        let _log = hp2_platform::crash_reporter::report_fatal_error(&message);
        #[cfg(windows)]
        crate::windows_dialogs::fatal_error(&message, _log.as_deref());
        1
    }
    fn call(
        &mut self,
        leaf: Leaf,
        arg: i32,
        _scalar: f32,
        out: &mut Hp2LauncherBootValue,
    ) -> RuntimeResult<()> {
        if let Some(value) = crate::fire_probe::boot_leaf(leaf, arg)? {
            out.integer = value;
            return Ok(());
        }
        if let Some(reporters) = self.reporters.as_mut()
            && let Some(value) = reporters.boot_leaf(leaf, arg)? {
                out.integer = value;
                return Ok(());
            }
        match leaf {
            Leaf::SetIsStarted1 => self.is_started = true,
            Leaf::ArgCount => out.integer = self.args.len() as i32,
            Leaf::BootstrapPaths => self.bootstrap_paths(out)?,
            Leaf::InstallCrashReporter => self.install_crash_reporter(),
            Leaf::DataDirectoryArgument => {
                if let Some(value) = self.args.get(arg as usize).and_then(|s| {
                    hp2_bootstrap_paths::bootstrap_paths::argument(s.as_bytes())
                        .map(|offset| &s[offset..])
                }) {
                    self.override_root = Some(value.to_owned());
                    out.integer = 1;
                }
            }
            Leaf::ForwardCommandLine => self.forward_command_line()?,
            Leaf::PlatformStaticInit => {
                unsafe {
                    hp2_core::unix_signal::initialize(i32::MAX as u32);
                }
                self.install_crash_reporter();
            }
            Leaf::SetIsGuarded1 => self.is_guarded = true,
            // EngineOwner construction installs the canonical native catalog and
            // class registry during appInit; these source callbacks verify that
            // those owner operations completed before their later use.
            Leaf::InstallNativeLookups => {
                if !self.is_started {
                    return Err(RuntimeError::new(
                        "Native lookups installed before platform startup",
                    ));
                }
            }
            Leaf::RegisterClasses => {
                if self.owner.is_none() {
                    return Err(RuntimeError::new(
                        "Core owner must be initialized before class registration",
                    ));
                }
            }
            Leaf::AppInit => {
                if !self.is_started || !self.is_guarded {
                    return Err(RuntimeError::new(
                        "appInit called outside the guarded boot phase",
                    ));
                }
                self.app_init()?;
            }
            Leaf::CreateEngine => unreachable!("engine creation uses invocation-local pointers"),
            Leaf::ErrorEngineInitFailed => {
                return Err(RuntimeError::new("Could not initialize the game engine"));
            }
            // Winit chooses the native backend when its event loop is initialized.
            Leaf::SetVideoHint => {}
            Leaf::SdlInit => unreachable!("video initialization uses invocation-local pointers"),
            Leaf::LogSdlInitFailure => self.log_sdl_failure()?,
            Leaf::QueryNoFrontendParam => out.integer = i32::from(self.has_param("NOFRONTEND")),
            Leaf::SplashCandidateExists => out.integer = i32::from(self.splash_path(arg).is_file()),
            Leaf::ShowSplashFile | Leaf::HideSplashLeaf => unreachable!("splash uses invocation-local pointers"),
            Leaf::QueryLogParam => out.integer = i32::from(self.has_param("LOG")),
            Leaf::SetLogHookStdout => {
                LOG_TO_STDOUT.store(true, std::sync::atomic::Ordering::Relaxed)
            }
            Leaf::QueryServerParam => out.integer = i32::from(self.has_param("SERVER")),
            Leaf::QueryLazyParam => out.integer = i32::from(self.has_param("LAZY")),
            Leaf::SetContextFlags => {
                self.is_client = arg & 1 != 0;
                self.lazy_load = arg & 2 != 0;
                let owner = self.owner.as_ref().ok_or_else(|| {
                    RuntimeError::new("EngineOwner is unavailable while setting process flags")
                })?;
                owner.access().set_process_mode(CoreProcessMode {
                    is_client: self.is_client,
                    is_server: true,
                    is_editor: false,
                    is_scriptable: true,
                    lazy_load: self.lazy_load,
                });
            }
            Leaf::LifecycleEnabled
            | Leaf::CreateLifecycle
            | Leaf::WorldCollisionFullEnabled
            | Leaf::WorldCollisionTouchEnabled
            | Leaf::WorldCollisionBumpEnabled
            | Leaf::ErrorWorldCollisionConflict
            | Leaf::CreateWorldCollision
            | Leaf::StaticBspEnabled
            | Leaf::CreateStaticBsp => {
                return Err(RuntimeError::new(
                    "RuntimeReporters did not handle a reporter-owned boot operation",
                ));
            }
            Leaf::ResolveFireTextureTarget
            | Leaf::ErrorFireTextureLoadFailed
            | Leaf::CheckFireTextureProvenance
            | Leaf::ErrorFireTextureProvenance
            | Leaf::SetFireTextureTarget
            | Leaf::RunFireTextureProbe => {
                return Err(RuntimeError::new(
                    "FireProbe did not handle a fire reporter boot operation",
                ));
            }
            Leaf::LogEnteringMainLoop => {
                hp2_platform::input_pump::gameplay_gate::set_active();
                self.log_message("Entering main loop.")?;
            }
            Leaf::ParseTestTicks => {
                self.test_ticks = self.parse_integer_param("TESTTICKS=").unwrap_or(0);
                out.integer = self.test_ticks;
            }
            Leaf::ParseFixedDeltaSeconds => {
                self.fixed_delta = self.parse_float_param("fixed-dt=").unwrap_or(0.0);
                out.scalar = self.fixed_delta;
            }
            Leaf::ErrorFixedDtNegative => {
                return Err(RuntimeError::new("fixed-dt must be positive"));
            }
            Leaf::IsRequestingExit => {
                out.integer =
                    i32::from(self.exit_requested || hp2_core::unix_signal::exit_requested())
            }
            Leaf::RunMainLoop => unreachable!("main loop is entered without borrowing the boot host"),
            Leaf::CleanUpOnExitLeaf => unreachable!("engine cleanup uses invocation-local pointers"),
        }
        Ok(())
    }

    fn bootstrap_paths(&mut self, out: &mut Hp2LauncherBootValue) -> RuntimeResult<()> {
        self.mod_roots
            .as_ref()
            .map_err(|error| RuntimeError::new(&error.to_string()))?;
        let args = self.args.iter().map(|s| s.as_bytes()).collect::<Vec<_>>();
        let attempt = |args: &[&[u8]]| {
            let mut installed = None;
            let mut failure = None;
            let outcome = hp2_bootstrap_paths::bootstrap_paths::run(0, b"", b"", args, |system, user| {
                match bootstrap_root_paths(system, user) {
                    Ok(paths) => { installed = Some(paths); 1 }
                    Err(error) => { failure = Some(error); -1 }
                }
            });
            (outcome, installed, failure)
        };
        let (mut outcome, mut installed, mut failure) = attempt(&args);
        // First run (macOS app, Windows installation): welcome the player and import their
        // game, then try again.
        let data_ready = outcome.success && outcome.verified_retail.is_some();
        let imported = if failure.is_none() && crate::first_run::wanted(data_ready, &args) {
            crate::first_run::run()
        } else {
            None
        };
        if imported == Some(true) {
            (outcome, installed, failure) = attempt(&args);
        }
        if let Some(error) = failure { return Err(error); }
        // Startup is about to exit with only a stderr diagnostic, which a Windows player never
        // sees; say it in a dialog unless they just chose Quit in the first-run welcome.
        #[cfg(windows)]
        if !outcome.success && imported.is_none() {
            crate::windows_dialogs::missing_data(&args);
        }
        out.integer = i32::from(outcome.success);
        if outcome.success {
            let (data, user) = installed.ok_or_else(|| RuntimeError::new("bootstrap path installer did not publish roots"))?;
            self.data_root = Some(data);
            self.user_root = Some(user);
            self.verified_retail = outcome.verified_retail.take();
        }
        Ok(())
    }

    fn install_crash_reporter(&mut self) {
        #[cfg(any(unix, windows))]
        {
            static PROCESS: &[u8] = b"hp2_game\0";
            static LOG: &[u8] = b"HarryPotter2.log\0";
            let config = hp2_platform::crash_reporter::Hp2CrashReporterConfig {
                process_name: PROCESS.as_ptr().cast(),
                log_file_base: LOG.as_ptr().cast(),
                watchdog_seconds: 0.0,
            };
            unsafe {
                hp2_platform::crash_reporter::install(&config);
            }
        }
    }

    fn app_init(&mut self) -> RuntimeResult<()> {
        let root = self
            .data_root
            .clone()
            .ok_or_else(|| RuntimeError::new("Game data root was not installed"))?;
        let paths = hp2_bootstrap_paths::bootstrap_paths::runtime_configuration_paths(
            &root,
            self.forwarded.as_bytes(),
        )
        .map_err(|e| RuntimeError::new(&e))?;
        self.system_ini = Some(paths.system_ini.clone());
        self.user_ini = Some(paths.user_ini.clone());
        let verified_retail = self.verified_retail.take().ok_or_else(|| {
            RuntimeError::new("Game data is not a verified retail-only installation; import retail data with hp2_import")
        })?;
        let content = hp2_engine::content_profile::LoadedContent::load(
            verified_retail,
            self.mod_roots.as_ref().map_err(|error| RuntimeError::new(&error.to_string()))?,
            &paths.user_root,
        )?;
        let profile = content.profile();
        eprintln!("<HP2_CONTENT_PROFILE> fingerprint={} base_identity={}", profile.fingerprint(), profile.base_identity());
        for selected in profile.mods() {
            eprintln!("<HP2_CONTENT_MOD> id={} version={}", selected.id, selected.version);
        }
        self.user_root = Some(paths.user_root);
        let log_path = self
            .user_root
            .as_ref()
            .ok_or_else(|| RuntimeError::new("User root was not initialized"))?
            .join("HarryPotter2.log");
        #[cfg(any(unix, windows))]
        hp2_platform::crash_reporter::set_engine_log(&log_path);
        let mut log = fs::File::create(log_path)
            .map_err(|e| RuntimeError::new(&format!("could not open game log: {e}")))?;
        log.write_all(&[0xff, 0xfe])
            .map_err(|e| RuntimeError::new(&format!("could not initialize game log: {e}")))?;
        let options = CoreOptions {
            data_root: root,
            system_ini: paths.system_ini,
            user_ini: paths.user_ini,
            command_line: self
                .engine_command_line
                .chars()
                .map(u32::from)
                .chain([0])
                .collect(),
            output: core_output,
            log_file: Some(log),
            content_profile: None,
        };
        if hp2_platform::input_pump::deterministic_verification() {
            hp2_core::guid::use_deterministic_sequence();
        }
        let owner = match select_script_backend(std::env::var_os(SCRIPT_MODE_ENV).as_deref())? {
            #[cfg(feature = "compiled-scripts")]
            ScriptBackend::Compiled => {
                eprintln!("<HP2_SCRIPT_MODE> mode=production");
                let owner = EngineOwner::new_with_content(
                    options, content, Some(crate::reporters::fire_observer),
                )?;
                eprintln!("<HP2_SCRIPT_BACKEND> compiled-rust");
                owner
            }
            #[cfg(feature = "script-interpreter")]
            ScriptBackend::RetailBytecode => {
                eprintln!("<HP2_SCRIPT_MODE> mode=retail-bytecode");
                let owner = EngineOwner::new_retail_bytecode_with_content(
                    options, content, Some(crate::reporters::fire_observer),
                )?;
                eprintln!("<HP2_SCRIPT_BACKEND> retail-bytecode");
                owner
            }
            #[cfg(not(all(feature = "compiled-scripts", feature = "script-interpreter")))]
            _ => return Err(RuntimeError::new("Selected script backend is unavailable in this build")),
        };
        owner.access().initialize_application_system()?;
        self.owner = Some(owner);
        apply_portable_config(
            self.owner
                .as_ref()
                .ok_or_else(|| RuntimeError::new("EngineOwner creation failed"))?,
        )?;
        self.reporters = Some(unsafe {
            crate::reporters::RuntimeReporters::new(
                self.owner.as_ref().unwrap() as *const EngineOwner
            )?
        });
        Ok(())
    }

    unsafe fn create_engine_raw(host: *mut Self) -> RuntimeResult<()> {
        let owner = unsafe { (*host).owner.as_ref() }
            .ok_or_else(|| RuntimeError::new("Engine owner is not initialized"))?;
        let access = owner.access();
        // Apply [Engine.Engine] Language before any package load. Retail data
        // ships localized archives (e.g. Sounds/AllDialog.USA_uax) that only
        // resolve when the active language matches the retail Default.ini's
        // Language=usa; without this the engine keeps the default "int" and
        // every localized voice archive is skipped (no character voices).
        {
            let section: Vec<u32> = "Engine.Engine".chars().map(u32::from).collect();
            let key: Vec<u32> = "Language".chars().map(u32::from).collect();
            if let Some(language) = access.config_get_units(&section, &key)? {
                access.set_language(&language)?;
            }
        }
        let name = "ini:Engine.Engine.GameEngine"
            .chars()
            .map(u32::from)
            .chain([0])
            .collect::<Vec<_>>();
        let class = unsafe {
            access.static_load_class(
                access.native_class("Engine.Engine")?,
                ptr::null_mut(),
                &name,
                1,
            )?
        };
        let engine = unsafe {
            access.construct_object(class, access.transient_package(), 0, 0, ptr::null_mut())?
        }.cast();
        unsafe { (*host).engine = engine };
        unsafe {
            hp2_engine::game_engine_owner::init(access, engine)?;
        }
        unsafe { (*host).reporters.as_mut() }
            .ok_or_else(|| {
                RuntimeError::new("RuntimeReporters is unavailable after Engine construction")
            })?
            .bind_engine(engine.cast());
        Ok(())
    }

    fn forward_command_line(&mut self) -> RuntimeResult<()> {
        self.forwarded.clear();
        let services = hp2_launcher::command_policy::Hp2LauncherCommandServices {
            context: (self as *mut Self).cast(),
            invoke: Some(command_callback),
        };
        unsafe { hp2_launcher::command_policy::forward(&services, self.args.len() as i32) }
            .map_err(|_| RuntimeError::new("Could not forward game command-line arguments"))?;
        self.engine_command_line.clone_from(&self.forwarded);
        Ok(())
    }
    fn has_param(&self, parameter: &str) -> bool {
        let stream = self
            .engine_command_line
            .chars()
            .map(u32::from)
            .chain([0])
            .collect::<Vec<_>>();
        let param = parameter
            .chars()
            .map(u32::from)
            .chain([0])
            .collect::<Vec<_>>();
        unsafe { hp2_core::search::parse_param(stream.as_ptr().cast(), param.as_ptr().cast()) }
    }
    fn parse_integer_param(&self, parameter: &str) -> Option<i32> {
        self.parameter_value(parameter)?.parse().ok()
    }
    fn parse_float_param(&self, parameter: &str) -> Option<f32> {
        self.parameter_value(parameter)?.parse().ok()
    }
    fn parameter_value(&self, parameter: &str) -> Option<&str> {
        self.args.iter().skip(1).find_map(|argument| {
            let argument =
                argument.trim_start_matches(['-', '/']);
            let (key, value) = argument.split_at_checked(parameter.len())?;
            key.eq_ignore_ascii_case(parameter).then_some(value)
        })
    }
    fn splash_path(&self, candidate: i32) -> PathBuf {
        let root = self
            .data_root
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new("."));
        root.join("..").join("Help").join(if candidate == 0 {
            "Splash.bmp"
        } else {
            "Logo.bmp"
        })
    }
    fn hide_splash(&mut self) {
        if let Some(handle) = self.splash.take() {
            unsafe {
                hp2_platform::launcher_splash::hide_splash(handle);
            }
        }
    }
    unsafe fn clean_engine_raw(host: *mut Self) -> RuntimeResult<()> {
        let owner = unsafe { (*host).owner.as_ref() }
            .ok_or_else(|| RuntimeError::new("EngineOwner unavailable during shutdown"))?;
        owner.access().set_running(false);
        unsafe {
            hp2_engine::game_engine_owner::exit(owner.access(), (*host).engine)?;
        }
        owner.pre_exit()
    }
    pub fn end_loop_scope(&mut self) {
        if let Some(reporters) = self.reporters.as_mut() {
            reporters.end_loop_scope();
        }
    }
    fn log_message(&self, text: &str) -> RuntimeResult<()> {
        self.log_message_category("Log", text)
    }
    fn log_sdl_failure(&self) -> RuntimeResult<()> {
        let error = hp2_platform::launcher_boot_video::last_error();
        self.log_message_category("Warning", &format!("native window initialization failed: {error}"))
    }
    fn log_message_category(&self, category_name: &str, text: &str) -> RuntimeResult<()> {
        let owner = self
            .owner
            .as_ref()
            .ok_or_else(|| RuntimeError::new("EngineOwner unavailable while logging"))?;
        let access = owner.access();
        let category = access.intern_str(category_name, hp2_core::name_owner::FindName::Add)?;
        let text = text.chars().map(u32::from).collect::<Vec<_>>();
        access.emit_log(category, &text)
    }
    pub fn finish(&mut self) -> bool {
        self.hide_splash();
        if let Some(reporters) = self.reporters.as_mut()
            && let Err(error) = reporters.detach() {
                self.retain(error);
            }
        self.reporters.take();
        let result = self.owner.take().map_or(Ok(()), EngineOwner::shutdown);
        if let Err(error) = result {
            self.retain(error);
        }
        hp2_platform::launcher_boot_video::quit();
        self.first_error.is_some()
    }
}

unsafe extern "C" fn command_callback(
    raw: *mut c_void,
    leaf: hp2_launcher::command_policy::Hp2LauncherCommandLeaf,
    index: i32,
    out: *mut i32,
) -> i32 {
    let host = unsafe { &mut *raw.cast::<BootHost>() };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        use hp2_launcher::command_policy::Hp2LauncherCommandLeaf as L;
        let value = match leaf {
            L::IsDataDirectory => i32::from(host.args.get(index as usize).is_some_and(|arg| {
                hp2_bootstrap_paths::bootstrap_paths::argument(arg.as_bytes()).is_some()
            })),
            L::ConvertArgument => i32::from(host.args.get(index as usize).is_some()),
            L::ReportInvalid => {
                host.retain(RuntimeError::new(
                    "Could not convert a command-line argument to TCHAR",
                ));
                0
            }
            L::CommandLineLength => host.forwarded.chars().count() as i32,
            L::AppendSeparator => {
                host.forwarded.push(' ');
                0
            }
            L::AppendArgument => {
                if let Some(argument) = host.args.get(index as usize) {
                    host.forwarded.push_str(argument);
                }
                0
            }
            L::ConvertStatus => 0,
        };
        unsafe {
            out.write(value);
        }
    }));
    match result {
        Ok(()) => 0,
        Err(_) => {
            host.retain(RuntimeError::new(
                "panic in command-line forwarding callback",
            ));
            1
        }
    }
}

fn core_output(
    access: hp2_core::core_access::CoreAccess<'_>,
    category: i32,
    text: &[u32],
) -> RuntimeResult<()> {
    let name = access.name_text(category)?;
    access.write_log_record(&name, text)?;
    if LOG_TO_STDOUT.load(std::sync::atomic::Ordering::Relaxed) {
        let line = text
            .iter()
            .copied()
            .take_while(|&unit| unit != 0)
            .map(|unit| char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>();
        println!("{line}");
    }
    Ok(())
}
struct ConfigContext<'a> {
    access: hp2_core::core_access::CoreAccess<'a>,
    failure: Option<RuntimeError>,
}

fn config_key(key: hp2_launcher::boot_config::Hp2LauncherConfigKey) -> &'static str {
    use hp2_launcher::boot_config::Hp2LauncherConfigKey::*;
    match key {
        ViewportManager => "ViewportManager",
        GameRenderDevice => "GameRenderDevice",
        WindowedRenderDevice => "WindowedRenderDevice",
        AudioDevice => "AudioDevice",
    }
}

unsafe extern "C" fn config_get(
    raw: *mut c_void,
    key: hp2_launcher::boot_config::Hp2LauncherConfigKey,
    buffer: *mut u8,
    capacity: usize,
    length: *mut i32,
) -> i32 {
    let context = unsafe { &mut *raw.cast::<ConfigContext<'_>>() };
    let section = "Engine.Engine".chars().map(u32::from).collect::<Vec<_>>();
    let name = config_key(key).chars().map(u32::from).collect::<Vec<_>>();
    match context.access.config_get_units(&section, &name) {
        Ok(Some(value)) => {
            let value = String::from_iter(
                value
                    .into_iter()
                    .take_while(|&unit| unit != 0)
                    .map(|unit| char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER)),
            )
            .into_bytes();
            if value.len() > capacity {
                return 1;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(value.as_ptr(), buffer, value.len());
                length.write(value.len() as i32);
            }
            0
        }
        Ok(None) => {
            unsafe {
                length.write(-1);
            }
            0
        }
        Err(error) => {
            context.failure = Some(error);
            1
        }
    }
}

unsafe extern "C" fn config_set(
    raw: *mut c_void,
    key: hp2_launcher::boot_config::Hp2LauncherConfigKey,
    value: *const u8,
    length: usize,
) -> i32 {
    let context = unsafe { &mut *raw.cast::<ConfigContext<'_>>() };
    let bytes = if length == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(value, length) }
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        context.failure = Some(RuntimeError::new(
            "Portable configuration value is not UTF-8",
        ));
        return 1;
    };
    let section = "Engine.Engine".chars().map(u32::from).collect::<Vec<_>>();
    let name = config_key(key).chars().map(u32::from).collect::<Vec<_>>();
    let value = text.chars().map(u32::from).collect::<Vec<_>>();
    match context.access.config_set_units(&section, &name, &value) {
        Ok(()) => 0,
        Err(error) => {
            context.failure = Some(error);
            1
        }
    }
}

unsafe extern "C" fn config_log(raw: *mut c_void, bytes: *const u8, length: usize) -> i32 {
    let context = unsafe { &mut *raw.cast::<ConfigContext<'_>>() };
    let bytes = if length == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(bytes, length) }
    };
    let text = bytes.iter().copied().map(u32::from).collect::<Vec<_>>();
    match context
        .access
        .intern_str("Init", hp2_core::name_owner::FindName::Add)
        .and_then(|category| context.access.emit_log(category, &text))
    {
        Ok(()) => 0,
        Err(error) => {
            context.failure = Some(error);
            1
        }
    }
}

fn apply_portable_config(owner: &EngineOwner) -> RuntimeResult<()> {
    let access = owner.access();
    let mut context = ConfigContext {
        access,
        failure: None,
    };
    let services = hp2_launcher::boot_config::Hp2LauncherConfigServices {
        context: (&mut context as *mut ConfigContext<'_>).cast(),
        get_string: config_get,
        set_string: config_set,
        log_init: config_log,
    };
    match unsafe { hp2_launcher::boot_config::apply(&services) } {
        Ok(()) => context.failure.map_or(Ok(()), Err),
        Err(_) => Err(context
            .failure
            .unwrap_or_else(|| RuntimeError::new("ApplyPortableConfig failed"))),
    }
}

fn bootstrap_root_paths(system: &[u8], user: &[u8]) -> RuntimeResult<(PathBuf, PathBuf)> {
    // The native installer publishes BaseDir=.../System/, then appUserDir().
    publish_app_paths(system, user)?;
    // Outcome.text[0] is intentionally unused for installation operations.
    let system = bootstrap_os_path(system)?;
    let data = system.parent().ok_or_else(|| RuntimeError::new("bootstrap System directory has no data parent"))?;
    Ok((data.to_path_buf(), bootstrap_os_path(user)?.to_path_buf()))
}

fn bootstrap_os_path(bytes: &[u8]) -> RuntimeResult<&std::path::Path> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::path::Path::new(std::ffi::OsStr::from_bytes(bytes)))
    }
    #[cfg(windows)]
    {
        std::str::from_utf8(bytes).map(std::path::Path::new)
            .map_err(|_| RuntimeError::new("Bootstrap path is not valid Unicode"))
    }
}

fn publish_app_paths(system: &[u8], user: &[u8]) -> RuntimeResult<()> {
    let services = hp2_core::unix_text::Hp2UnixTextServices {
        opaque: ptr::null_mut(),
        allocate: bootstrap_unix_allocate,
        fatal: bootstrap_unix_fatal,
    };
    let system_text = unsafe { hp2_core::unix_text::from_utf8(&services, system.as_ptr()) }
        .map_err(|_| RuntimeError::new("appSetBaseDir path conversion failed"))?;
    let user_text = match unsafe { hp2_core::unix_text::from_utf8(&services, user.as_ptr()) } {
        Ok(text) => text,
        Err(_) => {
            unsafe { libc::free(system_text.cast()) };
            return Err(RuntimeError::new("appSetUserDir path conversion failed"));
        }
    };
    let base_result = unsafe { hp2_core::unix_identity::set_base_dir(&services, system_text) };
    unsafe { libc::free(system_text.cast()) };
    if base_result.is_err() {
        unsafe { libc::free(user_text.cast()) };
        return Err(RuntimeError::new("appSetBaseDir failed"));
    }
    let user_result = unsafe { hp2_core::unix_identity::set_user_dir(&services, user_text) };
    unsafe { libc::free(user_text.cast()) };
    user_result.map_err(|_| RuntimeError::new("appSetUserDir failed"))
}

unsafe extern "C" fn bootstrap_unix_allocate(
    _opaque: *mut c_void,
    size: usize,
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() { return 1; }
    let allocation = unsafe { libc::malloc(size.max(1)) };
    if allocation.is_null() {
        1
    } else {
        unsafe { out.write(allocation) };
        0
    }
}

unsafe extern "C" fn bootstrap_unix_fatal(
    _opaque: *mut c_void,
    _failure: hp2_core::unix_text::Hp2UnixTextFailure,
) -> i32 {
    1
}

#[cfg(test)]
mod script_mode_tests {
    use super::{ScriptBackend, select_script_backend};
    use std::ffi::OsStr;

    #[test]
    fn script_mode_selection_is_explicit() {
        let default = if cfg!(feature = "script-interpreter") {
            ScriptBackend::RetailBytecode
        } else {
            ScriptBackend::Compiled
        };
        assert_eq!(select_script_backend(None).unwrap(), default);
        assert_eq!(select_script_backend(Some(OsStr::new("production"))).unwrap(), default);
        for (mode, enabled, backend) in [
            ("compiled-rust", cfg!(feature = "compiled-scripts"), ScriptBackend::Compiled),
            ("retail-bytecode", cfg!(feature = "script-interpreter"), ScriptBackend::RetailBytecode),
        ] {
            let result = select_script_backend(Some(OsStr::new(mode)));
            assert_eq!(result.ok(), enabled.then_some(backend), "{mode}");
        }
        for rejected in ["reference", "", "Reference", "vm", "1"] {
            assert!(
                select_script_backend(Some(OsStr::new(rejected))).is_err(),
                "{rejected}",
            );
        }
    }
}
