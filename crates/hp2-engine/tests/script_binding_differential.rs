//! Generic bulk per-binding differential (verification ladder V3).
//!
//! Every enabled `ScriptBindingDescriptor` is run on the same staged frozen retail
//! System twice: once under the pure-VM Reference owner and once under the
//! Production owner (compiled bodies). For each (binding, seed) the full
//! observable outcome is compared: error, return/params/out storage, ordered call
//! events, log text, lifecycle/spawn/iteration events, process RNG state, and a
//! complete reflected digest of the receiver, every level actor and every object
//! created by the call. The first differing field, the binding and the seed are
//! named. No field is masked; object pointers are rendered as canonical paths.
//!
//! Environment:
//! * `HP2_CORE_DATA_ROOT`   frozen retail root (required)
//! * `HP2_ARTIFACT_DIR`     private output directory (required)
//! * `HP2_DIFF_SEEDS`       seeds per binding (default 6)
//! * `HP2_DIFF_FILTER`      comma-separated identity prefixes
//! * `HP2_DIFF_LIST`        file of exact identities, one per line
//! * `HP2_DIFF_SHARD`       `i/n`: run chunk numbers congruent to i (mod n)
//! * `HP2_DIFF_CHUNK`       bindings sharing one world per mode (default 24)
//! * `HP2_DIFF_ISOLATE=1`   one fresh world pair per binding (triage)
#![allow(clippy::missing_safety_doc)]

#[path = "script_binding_differential/case.rs"]
mod case;
#[path = "script_binding_differential/coverage.rs"]
mod coverage;
#[path = "support/fixture_assets.rs"]
mod fixture_assets;
#[path = "script_binding_differential/reflect.rs"]
mod reflect;
#[path = "script_binding_differential/synth.rs"]
mod synth;
#[path = "script_binding_differential/world.rs"]
mod world;

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use hp2_core::script_binding::ScriptBindingDescriptor;

use case::CaseOutcome;
use world::{Mode, World};

#[derive(Clone, Copy)]
struct Unit {
    binding: &'static ScriptBindingDescriptor,
    catalog: &'static str,
}

/// Exactly the complete catalog installed by `EngineOwner::new`; provenance is
/// reported separately without enumerating Core's replaced bodies a second time.
fn universe() -> Vec<Unit> {
    let aot = hp2_script_aot::SCRIPT_BINDINGS;
    let core = hp2_core::compiled_script::generated_registry::SCRIPT_BINDINGS;
    let mut units: Vec<Unit> = hp2_engine::production_script_bindings()
        .iter()
        .map(|binding| Unit {
            binding,
            catalog: if aot.iter().any(|g| g.identity.eq_ignore_ascii_case(binding.identity)) {
                "AOT"
            } else if core.iter().any(|g| g.identity.eq_ignore_ascii_case(binding.identity)) {
                "Core"
            } else {
                "Handwritten"
            },
        })
        .collect();
    units.sort_by_key(|unit| unit.binding.identity);
    units
}

/// `(core, merged production catalog length, aot, handwritten kept, universe)`.
fn catalog_counts() -> (usize, usize, usize, usize, usize) {
    let units = universe();
    let count = |name| units.iter().filter(|u| u.catalog == name).count();
    (
        count("Core"),
        hp2_engine::production_script_bindings().len(),
        count("AOT"),
        count("Handwritten"),
        units.len(),
    )
}

/// The handwritten 600 (Core + Engine static catalogs) installed on the pure-VM owner: the
/// pre-translator production set, selectable with `HP2_DIFF_PRODUCTION=handwritten` so the
/// handwritten bindings can be qualified independently of any generated catalog the Production
/// owner has since merged over them.
fn handwritten_catalog() -> &'static [ScriptBindingDescriptor] {
    static CATALOG: std::sync::OnceLock<Vec<ScriptBindingDescriptor>> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        hp2_core::compiled_script::generated_registry::SCRIPT_BINDINGS
            .iter()
            .chain(hp2_engine::compiled_script::generated_registry::SCRIPT_BINDINGS.iter())
            .copied()
            .collect()
    })
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .map_or(default, |v| v.parse().unwrap_or_else(|_| panic!("{name} must be an integer")))
}

fn select(units: Vec<Unit>) -> Vec<Unit> {
    let mut units = units;
    if let Ok(filter) = std::env::var("HP2_DIFF_FILTER") {
        let prefixes: Vec<&str> = filter.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
        units.retain(|unit| prefixes.iter().any(|p| unit.binding.identity.starts_with(p)));
    }
    if let Ok(list) = std::env::var("HP2_DIFF_LIST") {
        let list = fs::read_to_string(&list).unwrap_or_else(|e| panic!("HP2_DIFF_LIST {list}: {e}"));
        let wanted: std::collections::HashSet<&str> =
            list.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        units.retain(|unit| wanted.contains(unit.binding.identity));
    }
    units
}

fn chunks(units: &[Unit]) -> Vec<Vec<Unit>> {
    let limit = if std::env::var("HP2_DIFF_ISOLATE").is_ok_and(|v| v == "1") {
        1
    } else {
        env_usize("HP2_DIFF_CHUNK", 40)
    };
    // Consecutive bindings (sorted by identity) share one staged world until it holds `limit`
    // of them: a world costs ~2 s of owner startup, so chunk count, not binding count, dominates.
    let mut out: Vec<Vec<Unit>> = Vec::new();
    for unit in units {
        if out.last().is_none_or(|chunk| chunk.len() >= limit) {
            out.push(Vec::new());
        }
        out.last_mut().expect("chunk").push(*unit);
    }
    if let Ok(shard) = std::env::var("HP2_DIFF_SHARD") {
        let (index, count) = shard.split_once('/').expect("HP2_DIFF_SHARD=i/n");
        let (index, count): (usize, usize) =
            (index.parse().expect("shard index"), count.parse().expect("shard count"));
        out =
            out.into_iter().enumerate().filter(|(i, _)| i % count == index).map(|(_, chunk)| chunk).collect();
    }
    out
}

struct UnitResult {
    identity: &'static str,
    /// `Err(reason)`: no case could run for this binding.
    availability: Result<Vec<String>, String>,
    cases: Vec<CaseOutcome>,
}

fn run_chunk(
    mode: Mode,
    tag: &str,
    chunk: &[Unit],
    seeds: u32,
    hashes: &BTreeMap<String, [u8; 32]>,
) -> (Vec<UnitResult>, u128) {
    let started = Instant::now();
    let world = World::new(tag, mode);
    let startup = started.elapsed().as_millis();
    let mut results = Vec::new();
    for unit in chunk {
        let binding = unit.binding;
        let package = binding.identity.split('.').next().unwrap_or("");
        let profile_ok = hashes.get(package).is_some_and(|hash| *hash == binding.package_sha256);
        if !profile_ok {
            results.push(UnitResult {
                identity: binding.identity,
                availability: Err(format!(
                    "staged package {package} does not match the descriptor's accepted profile"
                )),
                cases: Vec::new(),
            });
            continue;
        }
        // SAFETY: single-threaded access to the owner created for this world.
        match unsafe { case::prepare(&world, binding) } {
            Err(reason) => results.push(UnitResult {
                identity: binding.identity,
                availability: Err(reason),
                cases: Vec::new(),
            }),
            Ok(prepared) => {
                let cases = coverage::seed_list(binding.identity, seeds)
                    .into_iter()
                    .map(|seed| unsafe { case::run_case(&world, &prepared, seed) })
                    .collect();
                results.push(UnitResult {
                    identity: binding.identity,
                    availability: Ok(prepared.notes.clone()),
                    cases,
                });
            }
        }
    }
    world.shutdown();
    (results, startup)
}

struct Mismatch {
    identity: &'static str,
    seed: Option<u32>,
    kind: &'static str,
    first: String,
    more: Vec<String>,
}

fn compare(
    reference: &UnitResult,
    production: &UnitResult,
    compiled_expected: bool,
    mismatches: &mut Vec<Mismatch>,
) {
    let identity = reference.identity;
    match (&reference.availability, &production.availability) {
        (Err(r), Err(p)) if r == p => return,
        (Err(r), Err(p)) => {
            mismatches.push(Mismatch {
                identity,
                seed: None,
                kind: "availability",
                first: format!("unavailable for different reasons: reference `{r}` / production `{p}`"),
                more: Vec::new(),
            });
            return;
        }
        (Ok(_), Err(p)) => {
            mismatches.push(Mismatch {
                identity,
                seed: None,
                kind: "availability",
                first: format!("production only unavailable: {p}"),
                more: Vec::new(),
            });
            return;
        }
        (Err(r), Ok(_)) => {
            mismatches.push(Mismatch {
                identity,
                seed: None,
                kind: "availability",
                first: format!("reference only unavailable: {r}"),
                more: Vec::new(),
            });
            return;
        }
        (Ok(_), Ok(_)) => {}
    }
    assert_eq!(
        reference.cases.len(),
        production.cases.len(),
        "{identity}: both modes run the same seed list"
    );
    for (r, p) in reference.cases.iter().zip(&production.cases) {
        assert_eq!(r.seed, p.seed, "{identity}: both modes run the same seed list");
        let seed = r.seed;
        let diffs = reflect::diff(&r.fields, &p.fields, 6);
        if let Some((first, more)) = diffs.split_first() {
            mismatches.push(Mismatch {
                identity,
                seed: Some(seed),
                kind: "observable",
                first: first.clone(),
                more: more.to_vec(),
            });
        }
        // Dispatch assertion, separate from the observable comparison: an entered
        // body must have run on the backend the mode selects, never the other one.
        if r.entered != p.entered {
            mismatches.push(Mismatch {
                identity,
                seed: Some(seed),
                kind: "entered",
                first: format!(
                    "reference entered={} {:?}, production entered={} {:?}",
                    r.entered, r.backend, p.entered, p.backend
                ),
                more: Vec::new(),
            });
        } else if r.entered
            && (r.backend != Mode::Reference.expected_backend()
                || (compiled_expected && p.backend != Mode::Production.expected_backend()))
        {
            mismatches.push(Mismatch { identity, seed: Some(seed), kind: "dispatch", first: format!("backends [vm,compiled]: reference {:?} (expected [1, 0]), production {:?} (expected [0, 1])", r.backend, p.backend), more: Vec::new() });
        }
    }
}

fn json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---- two-process transport -----------------------------------------------------------------
//
// Process-global engine state (e.g. the actor collision-hash `CollisionTag` counter and its
// randomised bucket tables, the process RNG) would leak from one owner into the next if both
// modes ran in one process. Each mode therefore runs the identical chunk sequence in its own
// process; any divergence is then the compiled/VM behaviour itself, never leaked state.

fn esc(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}
fn unesc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn dump(path: &Path, startup_ms: u128, results: &[UnitResult]) {
    let mut out = format!("S\t{startup_ms}\n");
    for unit in results {
        match &unit.availability {
            Ok(notes) => {
                let _ = writeln!(out, "U\t{}\tok\t{}", esc(unit.identity), esc(&notes.join("\u{1}")));
            }
            Err(reason) => {
                let _ = writeln!(out, "U\t{}\terr\t{}", esc(unit.identity), esc(reason));
            }
        }
        for case in &unit.cases {
            let _ = writeln!(
                out,
                "C\t{}\t{}\t{}\t{}\t{}",
                u8::from(case.entered),
                case.backend[0],
                case.backend[1],
                case.micros,
                case.seed
            );
            let join = |items: Vec<String>| items.join(",");
            let _ =
                writeln!(out, "V\t{}", join(case.coverage.statements.iter().map(u32::to_string).collect()));
            let _ = writeln!(
                out,
                "E\t{}",
                join(case.coverage.edges.iter().map(|(from, to)| format!("{from}:{to}")).collect())
            );
            for (key, value) in &case.fields {
                let _ = writeln!(out, "F\t{}\t{}", esc(key), esc(value));
            }
        }
    }
    fs::write(path, out).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn load(path: &Path, identities: &[&'static str]) -> (u128, Vec<UnitResult>) {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("worker output {}: {e}", path.display()));
    let mut startup = 0;
    let mut results: Vec<UnitResult> = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(4, '\t');
        match parts.next() {
            Some("S") => startup = parts.next().expect("startup").parse().expect("startup ms"),
            Some("U") => {
                let identity = unesc(parts.next().expect("identity"));
                let identity = *identities
                    .iter()
                    .find(|i| **i == identity)
                    .unwrap_or_else(|| panic!("unknown identity {identity}"));
                let ok = parts.next() == Some("ok");
                let rest = unesc(parts.next().unwrap_or(""));
                let availability = if ok {
                    Ok(if rest.is_empty() {
                        Vec::new()
                    } else {
                        rest.split('\u{1}').map(str::to_owned).collect()
                    })
                } else {
                    Err(rest)
                };
                results.push(UnitResult { identity, availability, cases: Vec::new() });
            }
            Some("C") => {
                let mut p = line.split('\t').skip(1);
                let entered = p.next() == Some("1");
                let backend = [
                    p.next().expect("vm").parse().expect("vm"),
                    p.next().expect("compiled").parse().expect("compiled"),
                ];
                let micros = p.next().expect("micros").parse().expect("micros");
                let seed = p.next().expect("seed").parse().expect("seed");
                results.last_mut().expect("unit").cases.push(CaseOutcome {
                    entered,
                    backend,
                    fields: Vec::new(),
                    micros,
                    seed,
                    coverage: world::Coverage::default(),
                });
            }
            Some("V") => {
                let coverage =
                    &mut results.last_mut().expect("unit").cases.last_mut().expect("case").coverage;
                coverage.statements = parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter(|t| !t.is_empty())
                    .map(|t| t.parse().expect("offset"))
                    .collect();
            }
            Some("E") => {
                let coverage =
                    &mut results.last_mut().expect("unit").cases.last_mut().expect("case").coverage;
                coverage.edges = parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter(|t| !t.is_empty())
                    .map(|t| {
                        let (a, b) = t.split_once(':').expect("edge");
                        (a.parse().expect("from"), b.parse().expect("to"))
                    })
                    .collect();
            }
            Some("F") => {
                let key = unesc(parts.next().expect("key"));
                let value = unesc(line.splitn(3, '\t').nth(2).expect("value"));
                results.last_mut().expect("unit").cases.last_mut().expect("case").fields.push((key, value));
            }
            other => panic!("malformed worker output line {other:?}"),
        }
    }
    (startup, results)
}

/// The fixed negative-control selection: three mutated parameterless Engine.Actor bindings
/// plus one unmutated control.
struct Control {
    originals: [Unit; 3],
    control: Unit,
    catalog: &'static [ScriptBindingDescriptor],
}

fn control() -> Control {
    static CATALOG: std::sync::OnceLock<[ScriptBindingDescriptor; 3]> = std::sync::OnceLock::new();
    let candidates: Vec<Unit> = universe()
        .into_iter()
        .filter(|unit| {
            let id = unit.binding.identity;
            id.starts_with("Engine.Actor.")
                && id.matches('.').count() == 2
                && unit.binding.signature.parms_size == 0
        })
        .collect();
    assert!(
        candidates.len() >= 4,
        "need three mutation targets and one control among parameterless Engine.Actor bindings"
    );
    let originals = [candidates[0], candidates[1], candidates[2]];
    let bodies: [hp2_core::script_binding::CompiledBody; 3] =
        [mutants::write_tag, mutants::draw_rng, mutants::fail];
    let catalog = CATALOG.get_or_init(|| {
        let mutated: Vec<ScriptBindingDescriptor> = originals
            .iter()
            .zip(bodies)
            .map(|(unit, body)| ScriptBindingDescriptor { body, ..*unit.binding })
            .collect();
        mutated.try_into().expect("three mutants")
    });
    Control { originals, control: candidates[3], catalog }
}

fn worker_units() -> Vec<Vec<Unit>> {
    if std::env::var("HP2_DIFF_CONTROL").is_ok() {
        let control = control();
        vec![vec![control.originals[0], control.originals[1], control.originals[2], control.control]]
    } else {
        chunks(&select(universe()))
    }
}

/// Child entry point: runs every chunk in one mode and dumps each chunk's outcomes.
#[test]
#[ignore = "worker process of the bulk differential; launched by the driver tests"]
fn bulk_worker() {
    let hashes = world::package_hashes(&world::data_root());
    let seeds = env_usize("HP2_DIFF_SEEDS", 6) as u32;
    let role = std::env::var("HP2_DIFF_ROLE").expect("HP2_DIFF_ROLE");
    let mode = match role.as_str() {
        "reference" => Mode::Reference,
        "production" => Mode::Production,
        "mutant" => Mode::Mutant(control().catalog),
        "handwritten" => Mode::Mutant(handwritten_catalog()),
        other => panic!("unknown role {other}"),
    };
    let dir = PathBuf::from(std::env::var_os("HP2_DIFF_CHUNK_DIR").expect("HP2_DIFF_CHUNK_DIR"));
    for (number, chunk) in worker_units().iter().enumerate() {
        let (results, startup) = run_chunk(mode, &format!("{role}-{number}"), chunk, seeds, &hashes);
        dump(&dir.join(format!("{role}-{number}.tsv")), startup, &results);
    }
}

fn launch(role: &str, dir: &Path, control: bool, seeds: u32, candidates: bool) -> std::process::Child {
    let log = fs::File::create(dir.join(format!("worker-{role}.log"))).expect("worker log");
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--ignored", "--exact", "bulk_worker", "--nocapture", "--test-threads=1"])
        .env("HP2_DIFF_ROLE", role)
        .env("HP2_DIFF_CHUNK_DIR", dir)
        .env("HP2_DIFF_SEEDS", seeds.to_string())
        .stdout(log.try_clone().expect("log"))
        .stderr(log);
    if control {
        command.env("HP2_DIFF_CONTROL", "1");
    }
    if candidates {
        command.env("HP2_DIFF_CANDIDATES", "1");
    }
    command.spawn().unwrap_or_else(|e| panic!("launch {role} worker: {e}"))
}

struct Run {
    selected: usize,
    covered: usize,
    unavailable: usize,
    cases: usize,
    entered_cases: usize,
    never_entered: Vec<&'static str>,
    mismatches: Vec<Mismatch>,
    wall_ms: u128,
    startup_ms: u128,
    chunks: usize,
    report: String,
    results: Vec<(UnitResult, UnitResult)>,
    /// Reference-run coverage of every covered binding (empty when no coverage map is configured).
    scores: Vec<(&'static str, coverage::Score)>,
    /// Covered bindings absent from the coverage map.
    unmapped: Vec<&'static str>,
}

/// The union of every case's reference coverage.
fn union_coverage(result: &UnitResult) -> world::Coverage {
    let mut union = world::Coverage::default();
    for case in &result.cases {
        union.statements.extend(&case.coverage.statements);
        union.edges.extend(&case.coverage.edges);
    }
    union
}

/// Runs both modes in separate processes over `chunk_units` and compares chunk by chunk.
fn drive(
    label: &str,
    chunk_units: &[Vec<Unit>],
    production_role: &str,
    seeds: u32,
    control_run: bool,
    compiled_expected: &dyn Fn(&str) -> bool,
    keep_results: bool,
) -> Run {
    let wall = Instant::now();
    let dir = world::artifact_root().join("script-binding-differential").join(format!("chunks-{label}"));
    fs::create_dir_all(&dir).expect("chunk directory");
    let mut reference = launch("reference", &dir, control_run, seeds, false);
    let mut production = launch(production_role, &dir, control_run, seeds, false);
    let (r_status, p_status) = (
        reference.wait().expect("wait reference worker"),
        production.wait().expect("wait production worker"),
    );
    assert!(
        r_status.success() && p_status.success(),
        "worker failed: reference {r_status}, {production_role} {p_status}; see {}/worker-*.log",
        dir.display()
    );
    let mut mismatches = Vec::new();
    let mut entries = String::new();
    let (mut selected, mut covered, mut unavailable, mut cases, mut entered_cases, mut startup) =
        (0, 0, 0, 0, 0, 0u128);
    let mut never_entered = Vec::new();
    let mut kept = Vec::new();
    let mut scores = Vec::new();
    let mut unmapped = Vec::new();
    for (number, chunk) in chunk_units.iter().enumerate() {
        let identities: Vec<&'static str> = chunk.iter().map(|u| u.binding.identity).collect();
        let (r_start, ref_results) = load(&dir.join(format!("reference-{number}.tsv")), &identities);
        let (p_start, prod_results) = load(&dir.join(format!("{production_role}-{number}.tsv")), &identities);
        assert_eq!(
            ref_results.len(),
            identities.len(),
            "reference worker covered every binding of chunk {number}"
        );
        assert_eq!(
            prod_results.len(),
            identities.len(),
            "production worker covered every binding of chunk {number}"
        );
        startup += r_start + p_start;
        let chunk_start = mismatches.len();
        for (r, p) in ref_results.iter().zip(&prod_results) {
            selected += 1;
            let before = mismatches.len();
            compare(r, p, compiled_expected(r.identity), &mut mismatches);
            for m in &mismatches[before..] {
                eprintln!(
                    "MISMATCH binding={} seed={} kind={} first={}",
                    m.identity,
                    m.seed.map_or("-".into(), |s| s.to_string()),
                    m.kind,
                    m.first
                );
                for more in &m.more {
                    eprintln!("    then: {more}");
                }
            }
            let unit = chunk.iter().find(|u| u.binding.identity == r.identity).expect("unit");
            let _ = write!(
                entries,
                "{}{{\"binding\":{},\"catalog\":{},\"chunk\":{number},",
                if entries.is_empty() { "" } else { ",\n" },
                json(r.identity),
                json(unit.catalog)
            );
            match (&r.availability, &p.availability) {
                (Ok(notes), Ok(_)) => {
                    covered += 1;
                    let entered: Vec<bool> = p.cases.iter().map(|c| c.entered).collect();
                    let n_entered = entered.iter().filter(|e| **e).count();
                    cases += p.cases.len();
                    entered_cases += n_entered;
                    if n_entered == 0 {
                        never_entered.push(r.identity);
                    }
                    let errors = p
                        .cases
                        .iter()
                        .filter(|c| c.fields.iter().any(|(k, v)| k == "call.error" && v != "Ok"))
                        .count();
                    let ref_us: u128 = r.cases.iter().map(|c| c.micros).sum();
                    let prod_us: u128 = p.cases.iter().map(|c| c.micros).sum();
                    let notes: Vec<String> = notes.iter().map(|n| json(n)).collect();
                    let fields: usize = p.cases.iter().map(|c| c.fields.len()).sum();
                    let mut harness: Vec<String> = p
                        .cases
                        .iter()
                        .flat_map(|c| c.fields.iter().filter(|(k, _)| k == "harness").map(|(_, v)| json(v)))
                        .collect();
                    harness.sort();
                    harness.dedup();
                    let coverage_json = match coverage::map() {
                        Some(map) => match map.units.get(r.identity) {
                            Some(unit) => {
                                let score = coverage::score(unit, &union_coverage(r));
                                let text = format!(
                                    "\"wave\":{},\"coverage\":{},\"seeds\":{:?},",
                                    json(&unit.wave),
                                    score.json(),
                                    r.cases.iter().map(|c| c.seed).collect::<Vec<_>>()
                                );
                                scores.push((r.identity, score));
                                text
                            }
                            None => {
                                unmapped.push(r.identity);
                                String::new()
                            }
                        },
                        None => String::new(),
                    };
                    let _ = write!(
                        entries,
                        "{coverage_json}\"harness_failures\":[{}],\"status\":\"covered\",\"inputs_run\":{},\"entered\":{n_entered},\"entered_by_seed\":{:?},\"error_returns\":{errors},\"fields_compared\":{fields},\"reference_us\":{ref_us},\"production_us\":{prod_us},\"notes\":[{}]}}",
                        harness.join(","),
                        p.cases.len(),
                        entered,
                        notes.join(",")
                    );
                }
                (Err(reason), _) | (_, Err(reason)) => {
                    unavailable += 1;
                    let _ = write!(entries, "\"status\":\"unavailable\",\"reason\":{}}}", json(reason));
                }
            }
        }
        if keep_results {
            kept.extend(ref_results.into_iter().zip(prod_results));
        }
        if mismatches.len() == chunk_start && !keep_results && std::env::var_os("HP2_DIFF_KEEP").is_none() {
            let _ = fs::remove_file(dir.join(format!("reference-{number}.tsv")));
            let _ = fs::remove_file(dir.join(format!("{production_role}-{number}.tsv")));
        }
    }
    let wall_ms = wall.elapsed().as_millis();
    let mut report = String::new();
    let (core_n, merged_n, aot_n, hand_n, universe_n) = catalog_counts();
    let _ = write!(
        report,
        "{{\n\"label\":{},\"platform\":\"macOS arm64 macos-arm64-retail retail data\",\n\"shard\":{},\"catalog\":{{\"core\":{core_n},\"production_merged\":{merged_n},\"aot\":{aot_n},\"handwritten\":{hand_n},\"universe\":{universe_n}}},\n\"bindings_selected\":{selected},\"seeds\":{seeds},\"covered_bindings\":{covered},\"unavailable_bindings\":{unavailable},\"cases_run\":{cases},\"cases_entering_target\":{entered_cases},\n",
        json(label),
        json(&std::env::var("HP2_DIFF_SHARD").unwrap_or_else(|_| "0/1".into()))
    );
    if let Some(map) = coverage::map() {
        let _ = writeln!(report, "\"coverage_map_audit_sha256\":{},", json(&map.audit_sha256));
    }
    let _ = writeln!(
        report,
        "\"bindings_never_entered\":[{}],",
        never_entered.iter().map(|b| json(b)).collect::<Vec<_>>().join(",")
    );
    let _ = writeln!(
        report,
        "\"wall_ms\":{wall_ms},\"owner_startup_ms_total_both_modes\":{startup},\"chunks\":{},",
        chunk_units.len()
    );
    let _ = writeln!(
        report,
        "\"mismatches\":[{}],",
        mismatches
            .iter()
            .map(|m| format!(
                "{{\"binding\":{},\"seed\":{},\"kind\":{},\"first_differing_field\":{},\"more\":[{}]}}",
                json(m.identity),
                m.seed.map_or("null".into(), |s| s.to_string()),
                json(m.kind),
                json(&m.first),
                m.more.iter().map(|d| json(d)).collect::<Vec<_>>().join(",")
            ))
            .collect::<Vec<_>>()
            .join(",\n")
    );
    let _ = write!(report, "\"bindings\":[\n{entries}\n]}}\n");
    Run {
        selected,
        covered,
        unavailable,
        cases,
        entered_cases,
        never_entered,
        mismatches,
        wall_ms,
        startup_ms: startup,
        chunks: chunk_units.len(),
        report,
        results: kept,
        scores,
        unmapped,
    }
}

fn write_report(name: &str, report: &str) -> PathBuf {
    let dir = world::artifact_root().join("script-binding-differential");
    fs::create_dir_all(&dir).expect("report directory");
    let path = dir.join(name);
    fs::write(&path, report).expect("write report");
    path
}

#[test]
fn retail_bulk_vm_and_production_bindings_match() {
    world::package_hashes(&world::data_root());
    let seeds = env_usize("HP2_DIFF_SEEDS", 6) as u32;
    let per_chunk = worker_units();
    assert!(!per_chunk.is_empty() && per_chunk.iter().all(|c| !c.is_empty()), "no bindings selected");
    let production_role = match std::env::var("HP2_DIFF_PRODUCTION").as_deref() {
        Ok("handwritten") => "handwritten",
        Ok("production") | Err(_) => "production",
        Ok(other) => panic!("HP2_DIFF_PRODUCTION must be `production` or `handwritten`, got {other}"),
    };
    let (core_n, merged_n, aot_n, hand_n, universe_n) = catalog_counts();
    eprintln!(
        "catalog universe: {universe_n} (core {core_n}, aot {aot_n}, handwritten {hand_n}); complete production_script_bindings() {merged_n}; selected {}",
        per_chunk.iter().map(Vec::len).sum::<usize>()
    );
    let unfiltered =
        ["HP2_DIFF_FILTER", "HP2_DIFF_LIST", "HP2_DIFF_SHARD"].iter().all(|k| std::env::var_os(k).is_none());
    if unfiltered {
        assert_eq!(
            per_chunk.iter().map(Vec::len).sum::<usize>(),
            universe_n,
            "an unfiltered run must select every merged-catalog binding"
        );
    }
    let run = drive(
        if production_role == "production" { "bulk" } else { "bulk-handwritten" },
        &per_chunk,
        production_role,
        seeds,
        false,
        &|_| true,
        false,
    );
    let path = write_report("report.json", &run.report);
    // Wall time includes both workers running concurrently; per-binding cost excludes owner startup.
    let per_binding = run.wall_ms.saturating_sub(run.startup_ms / 2) as f64 / run.covered.max(1) as f64;
    eprintln!(
        "bulk differential: {} selected, {} covered, {} unavailable, {} cases ({} entering the target), {} never entered, {} mismatches, {} chunks, wall {} ms, startup(both modes) {} ms, ~{per_binding:.1} ms/binding; report {}",
        run.selected,
        run.covered,
        run.unavailable,
        run.cases,
        run.entered_cases,
        run.never_entered.len(),
        run.mismatches.len(),
        run.chunks,
        run.wall_ms,
        run.startup_ms,
        path.display()
    );
    let _ = run.results.len();
    if let Some(map) = coverage::map() {
        let total =
            |f: &dyn Fn(&coverage::Score) -> usize| run.scores.iter().map(|(_, s)| f(s)).sum::<usize>();
        eprintln!(
            "coverage (map {}): {} bindings scored; statements {}/{} ({} unreachable); arms {}/{} ({} unreachable); {} mid-statement landings; {} bindings below full; {} covered bindings absent from the map",
            &map.audit_sha256[..12],
            run.scores.len(),
            total(&|s| s.statements_covered),
            total(&|s| s.statements_total),
            total(&|s| s.statements_dead),
            total(&|s| s.arms_covered),
            total(&|s| s.arms_total),
            total(&|s| s.arms_dead),
            total(&|s| s.landings),
            run.scores.iter().filter(|(_, s)| !s.full()).count(),
            run.unmapped.len()
        );
        assert!(
            run.unmapped.is_empty(),
            "covered bindings missing from the coverage map: {:?}",
            run.unmapped
        );
        if let Some(path) = std::env::var_os("HP2_DIFF_RECORD_FLOORS") {
            coverage::write_floors(Path::new(&path), &run.scores);
            eprintln!("recorded coverage floors {}", Path::new(&path).display());
        }
        if let Some(path) = std::env::var_os("HP2_COVERAGE_FLOORS") {
            let (sha, floors) = coverage::read_floors(Path::new(&path));
            assert_eq!(
                sha, map.audit_sha256,
                "coverage floors were recorded against a different statement map"
            );
            let (failures, unrecorded) = coverage::regressions(&floors, &run.scores);
            let selected: std::collections::HashSet<&str> =
                per_chunk.iter().flatten().map(|unit| unit.binding.identity).collect();
            let measured: std::collections::HashSet<&str> =
                run.scores.iter().map(|(identity, _)| *identity).collect();
            let missing: Vec<&str> = floors
                .keys()
                .map(String::as_str)
                .filter(|identity| selected.contains(identity) && !measured.contains(identity))
                .collect();
            assert!(
                missing.is_empty(),
                "bindings with recorded coverage became unavailable or unscored: {missing:?}"
            );
            let catalog: std::collections::HashSet<&str> =
                universe().iter().map(|unit| unit.binding.identity).collect();
            let removed: Vec<&str> =
                floors.keys().map(String::as_str).filter(|identity| !catalog.contains(identity)).collect();
            assert!(
                removed.is_empty(),
                "bindings with recorded coverage disappeared from the catalog: {removed:?}"
            );
            eprintln!(
                "coverage floors: {} recorded, {unrecorded} measured bindings without a floor, {} below floor",
                floors.len(),
                failures.len()
            );
            assert!(
                failures.is_empty(),
                "coverage regressed below the recorded floor:\n{}",
                failures.join("\n")
            );
        }
    }
    assert!(
        run.mismatches.is_empty(),
        "{} mismatches; first: binding {} seed {:?} {}",
        run.mismatches.len(),
        run.mismatches[0].identity,
        run.mismatches[0].seed,
        run.mismatches[0].first
    );
    assert!(
        run.never_entered.is_empty(),
        "bindings whose target was never entered under any seed: {:?} (see harness_failures in the report)",
        run.never_entered
    );
}

/// Input synthesis qualification: every property of every universe receiver class that holds a
/// dynamic array is filled (non-empty under Natural), digested and released on its retail
/// layout. Opaque kinds are enumerated, never faked. Writes `input-synthesis.txt`.
#[test]
fn input_synthesis_fills_and_releases_every_dynamic_array_layout() {
    world::package_hashes(&world::data_root());
    let mut classes: Vec<String> =
        universe().iter().map(|unit| case::declaring_class(unit.binding.identity)).collect();
    classes.sort();
    classes.dedup();
    let world = World::new("input-synthesis", Mode::Reference);
    // SAFETY: single-threaded access to the owner created for this world.
    let outcome = unsafe { case::synthesis_self_test(&world, &classes) };
    world.shutdown();
    match outcome {
        Ok(text) => {
            let path = write_report("input-synthesis.txt", &text);
            eprintln!("input synthesis: {}; {}", text.lines().next().unwrap_or(""), path.display());
        }
        Err(failures) => panic!("input synthesis failures:\n{failures}"),
    }
}

// ---- negative control -----------------------------------------------------------------------
//
// A test-only mutant catalog (copies of real production descriptors with a deliberately
// different body) is installed on the pure-VM owner as the "production" side. No production
// code is touched; the harness must detect and name each divergence.

mod mutants {
    use hp2_abi::engine::generated::{AActor, UFunction, UObject};
    use hp2_core::{
        core_access::{CoreAccess, RuntimeError, RuntimeResult},
        script_call::NativeCall,
    };

    pub unsafe fn write_tag(
        access: CoreAccess<'_>,
        receiver: *mut UObject,
        _: *mut UFunction,
        _: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        let name = access.intern_str("NegativeControlTag", hp2_core::name_owner::FindName::Add)?;
        unsafe { (*receiver.cast::<AActor>()).tag = name.to_ne_bytes() };
        Ok(())
    }
    pub unsafe fn draw_rng(
        _: CoreAccess<'_>,
        _: *mut UObject,
        _: *mut UFunction,
        _: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        let _ = hp2_core::rng_private::rand();
        Ok(())
    }
    pub unsafe fn fail(
        _: CoreAccess<'_>,
        _: *mut UObject,
        _: *mut UFunction,
        _: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        Err(RuntimeError::new("negative control injected failure"))
    }
}

#[test]
fn negative_control_detects_and_names_injected_divergences() {
    world::package_hashes(&world::data_root());
    let control = control();
    let seeds = 3;
    let mutated: Vec<&str> = control.originals.iter().map(|u| u.binding.identity).collect();
    let run = drive(
        "negative-control",
        &worker_units_control(),
        "mutant",
        seeds,
        true,
        &|id| mutated.contains(&id),
        true,
    );
    let mut report = String::new();
    for m in &run.mismatches {
        let _ =
            writeln!(report, "binding={} seed={:?} kind={} first={}", m.identity, m.seed, m.kind, m.first);
    }
    let path = write_report("negative-control.txt", &report);
    eprintln!("negative control report {}:\n{report}", path.display());
    let expected_field = ["post.actor", "rng.next3", "call.error"];
    for (index, (original, expected)) in control.originals.iter().zip(expected_field).enumerate() {
        let (reference, _) = &run.results[index];
        let entered: Vec<u32> =
            reference.cases.iter().enumerate().filter(|(_, c)| c.entered).map(|(s, _)| s as u32).collect();
        assert!(
            !entered.is_empty(),
            "{}: no seed entered the target, so nothing could be detected",
            original.binding.identity
        );
        let named: Vec<&Mismatch> = run
            .mismatches
            .iter()
            .filter(|m| m.identity == original.binding.identity && m.kind == "observable")
            .collect();
        let named_seeds: Vec<u32> = named.iter().filter_map(|m| m.seed).collect();
        assert_eq!(
            named_seeds, entered,
            "{}: every seed that enters the target must report the injected divergence",
            original.binding.identity
        );
        for m in &named {
            assert!(
                m.first.contains(expected),
                "{} seed {:?}: first differing field must be `{expected}`: {}",
                m.identity,
                m.seed,
                m.first
            );
        }
    }
    assert!(
        run.mismatches.iter().all(|m| m.identity != control.control.binding.identity),
        "the unmutated control binding must not mismatch"
    );
    // The compiled route was genuinely taken by every mutated body.
    for (index, _) in control.originals.iter().enumerate() {
        let (_, mutant) = &run.results[index];
        assert!(
            mutant.cases.iter().any(|c| c.backend == [0, 1]),
            "{} mutant body never entered",
            mutant.identity
        );
    }
}

fn worker_units_control() -> Vec<Vec<Unit>> {
    let control = control();
    vec![vec![control.originals[0], control.originals[1], control.originals[2], control.control]]
}

// ---- coverage-guided input search ------------------------------------------------------------
//
// Reference-only: runs the base seeds plus every candidate seed (plain seeds and mutation seeds
// that redraw the fields/arguments feeding each branch condition) for every selected binding in
// one pure-VM worker, then greedily accepts, in candidate order, each seed that raises the
// binding's statement-plus-arm coverage. Accepted seeds go to `coverage-seeds.tsv` (the committed
// `HP2_COVERAGE_SEEDS` input of the differential, where both modes re-run them); the before/after
// numbers and the per-binding uncovered-arm backlog go to `coverage-search.json`.
#[test]
#[ignore = "coverage-guided seed search; run explicitly with HP2_COVERAGE_MAP"]
fn coverage_guided_seed_search() {
    world::package_hashes(&world::data_root());
    let map = coverage::map().expect("HP2_COVERAGE_MAP is required");
    let seeds = env_usize("HP2_DIFF_SEEDS", 6) as u32;
    let per_chunk = worker_units();
    assert!(!per_chunk.is_empty() && per_chunk.iter().all(|c| !c.is_empty()), "no bindings selected");
    let started = Instant::now();
    let dir = world::artifact_root().join("script-binding-differential").join("chunks-search");
    fs::create_dir_all(&dir).expect("chunk directory");
    let mut reference = launch("reference", &dir, false, seeds, true);
    let status = reference.wait().expect("wait search worker");
    assert!(status.success(), "search worker failed: {status}; see {}/worker-reference.log", dir.display());
    let (mut bindings, mut accepted_seeds) = (String::new(), String::new());
    let (mut before_total, mut after_total) = ([0usize; 4], [0usize; 4]);
    let (mut full_before, mut full_after, mut improved, mut scored) = (0, 0, 0, 0);
    for (number, chunk) in per_chunk.iter().enumerate() {
        let identities: Vec<&'static str> = chunk.iter().map(|u| u.binding.identity).collect();
        let (_, results) = load(&dir.join(format!("reference-{number}.tsv")), &identities);
        for result in results {
            let Ok(_) = &result.availability else { continue };
            let Some(unit) = map.units.get(result.identity) else { continue };
            let mut union = world::Coverage::default();
            let absorb = |union: &mut world::Coverage, case: &CaseOutcome| {
                union.statements.extend(&case.coverage.statements);
                union.edges.extend(&case.coverage.edges);
            };
            let (base, candidates): (Vec<&CaseOutcome>, Vec<&CaseOutcome>) =
                result.cases.iter().partition(|c| c.seed < seeds);
            for case in &base {
                absorb(&mut union, case);
            }
            let before = coverage::score(unit, &union);
            let mut current = coverage::score(unit, &union);
            let mut accepted: Vec<u32> = Vec::new();
            for case in candidates {
                if current.full() {
                    break;
                }
                let mut trial = union.clone();
                absorb(&mut trial, case);
                let next = coverage::score(unit, &trial);
                if next.statements_covered + next.arms_covered
                    > current.statements_covered + current.arms_covered
                {
                    union = trial;
                    current = next;
                    accepted.push(case.seed);
                }
            }
            scored += 1;
            for (total, score) in [(&mut before_total, &before), (&mut after_total, &current)] {
                total[0] += score.statements_covered;
                total[1] += score.statements_total;
                total[2] += score.arms_covered;
                total[3] += score.arms_total;
            }
            full_before += usize::from(before.full());
            full_after += usize::from(current.full());
            improved += usize::from(!accepted.is_empty());
            if !accepted.is_empty() {
                let _ = writeln!(
                    accepted_seeds,
                    "{}\t{}",
                    result.identity,
                    accepted.iter().map(u32::to_string).collect::<Vec<_>>().join(" ")
                );
            }
            let _ = write!(
                bindings,
                "{}{{\"binding\":{},\"wave\":{},\"before\":{},\"after\":{},\"accepted_seeds\":{:?}}}",
                if bindings.is_empty() { "" } else { ",\n" },
                json(result.identity),
                json(&unit.wave),
                before.json(),
                current.json(),
                accepted
            );
        }
    }
    let report = format!(
        "{{\n\"coverage_map_audit_sha256\":{},\"base_seeds\":{seeds},\"plain_candidates\":{},\"mutation_candidates_per_base\":{},\"wall_ms\":{},\n\"bindings_scored\":{scored},\"bindings_full_before\":{full_before},\"bindings_full_after\":{full_after},\"bindings_improved\":{improved},\n\"before\":{{\"statements_covered\":{},\"statements_total\":{},\"arms_covered\":{},\"arms_total\":{}}},\n\"after\":{{\"statements_covered\":{},\"statements_total\":{},\"arms_covered\":{},\"arms_total\":{}}},\n\"bindings\":[\n{bindings}\n]}}\n",
        json(&map.audit_sha256),
        env_usize("HP2_SEARCH_PLAIN", 24),
        env_usize("HP2_SEARCH_MUTATIONS", 8),
        started.elapsed().as_millis(),
        before_total[0],
        before_total[1],
        before_total[2],
        before_total[3],
        after_total[0],
        after_total[1],
        after_total[2],
        after_total[3]
    );
    let report_path = write_report("coverage-search.json", &report);
    let seeds_path = write_report("coverage-seeds.tsv", &accepted_seeds);
    eprintln!(
        "coverage search: {scored} bindings; statements {}/{} -> {}/{}; arms {}/{} -> {}/{}; fully covered {full_before} -> {full_after}; {improved} improved; {} / {}",
        before_total[0],
        before_total[1],
        after_total[0],
        after_total[1],
        before_total[2],
        before_total[3],
        after_total[2],
        after_total[3],
        report_path.display(),
        seeds_path.display()
    );
}
