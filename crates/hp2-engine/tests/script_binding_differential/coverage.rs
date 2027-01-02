//! V5 path coverage of the differential: which root statements and branch arms of each binding's
//! original bytecode the reference (pure VM) run executed, scored against the translator's
//! basic-block keys (`Tests/ScriptCoverageMap.py`, offsets of `source-operand-audit.json`).
//!
//! Arms: a `JumpIfNot` is two (`fall`: next == end, `jump`: next == target; degenerate when both
//! coincide, then one), every `Case` is one (`match`: next == end; its default is covered when
//! the statement is reached). A statement/arm with no static incoming path is `dead` and
//! reported apart from the reachable denominator.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    sync::LazyLock,
};

use crate::world::Coverage;

const DEFAULT_TARGET: u32 = 65535;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ArmKind {
    JumpIfNot,
    Case,
    Iterator,
}

pub struct Arm {
    pub offset: u32,
    pub end: u32,
    pub target: u32,
    pub kind: ArmKind,
    /// `f:<field>` / `l:<local or parameter>` names feeding the condition.
    pub focus: Vec<String>,
}

pub struct UnitMap {
    pub wave: String,
    pub statements: BTreeSet<u32>,
    pub dead: BTreeSet<u32>,
    /// Non-root offsets the VM reports as statements (the iterator expression a loop runs in).
    pub aliases: BTreeSet<u32>,
    pub arms: Vec<Arm>,
}

pub struct Map {
    pub audit_sha256: String,
    pub units: HashMap<String, UnitMap>,
}

fn offsets(text: &str) -> BTreeSet<u32> {
    text.split(',').filter(|t| !t.is_empty()).map(|t| t.parse().expect("offset")).collect()
}

fn parse(text: &str) -> Map {
    let mut map = Map { audit_sha256: String::new(), units: HashMap::new() };
    let mut current: Option<(String, UnitMap)> = None;
    for line in text.lines() {
        let mut parts = line.split('\t');
        match parts.next() {
            Some("#audit_sha256") => map.audit_sha256 = parts.next().unwrap_or("").to_owned(),
            Some(tag) if tag.starts_with('#') => {}
            Some("U") => {
                if let Some((identity, unit)) = current.take() {
                    map.units.insert(identity, unit);
                }
                let identity = parts.next().expect("identity").to_owned();
                let wave = parts.next().expect("wave").to_owned();
                current = Some((
                    identity,
                    UnitMap {
                        wave,
                        statements: BTreeSet::new(),
                        dead: BTreeSet::new(),
                        aliases: BTreeSet::new(),
                        arms: Vec::new(),
                    },
                ));
            }
            Some("S") => current.as_mut().expect("unit").1.statements = offsets(parts.next().unwrap_or("")),
            Some("D") => current.as_mut().expect("unit").1.dead = offsets(parts.next().unwrap_or("")),
            Some("A") => current.as_mut().expect("unit").1.aliases = offsets(parts.next().unwrap_or("")),
            Some(letter @ ("J" | "C" | "I")) => {
                let mut number = || parts.next().expect("arm field").parse::<u32>().expect("arm number");
                let (offset, end, target) = (number(), number(), number());
                let focus = parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .collect();
                current.as_mut().expect("unit").1.arms.push(Arm {
                    offset,
                    end,
                    target,
                    kind: match letter {
                        "J" => ArmKind::JumpIfNot,
                        "C" => ArmKind::Case,
                        _ => ArmKind::Iterator,
                    },
                    focus,
                });
            }
            other => panic!("malformed coverage map line {other:?}"),
        }
    }
    if let Some((identity, unit)) = current.take() {
        map.units.insert(identity, unit);
    }
    map
}

static MAP: LazyLock<Option<Map>> = LazyLock::new(|| {
    let path = std::env::var_os("HP2_COVERAGE_MAP")?;
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("HP2_COVERAGE_MAP {}: {e}", path.to_string_lossy()));
    Some(parse(&text))
});

/// The coverage map named by `HP2_COVERAGE_MAP`, if set (absent: coverage is not measured).
pub fn map() -> Option<&'static Map> {
    MAP.as_ref()
}

pub struct Uncovered {
    pub offset: u32,
    pub arm: &'static str,
    pub dead: bool,
    pub focus: Vec<String>,
}

#[derive(Default)]
pub struct Score {
    pub statements_total: usize,
    pub statements_dead: usize,
    pub statements_covered: usize,
    pub arms_total: usize,
    pub arms_dead: usize,
    pub arms_covered: usize,
    /// Executed offsets that are not root statements of the map: positions the VM landed on inside
    /// a statement, e.g. the byte after a skipped `None` iterator context (reported, never scored).
    pub landings: usize,
    pub uncovered: Vec<Uncovered>,
}

impl Score {
    pub fn full(&self) -> bool {
        self.statements_covered + self.statements_dead >= self.statements_total
            && self.arms_covered + self.arms_dead >= self.arms_total
    }
    pub fn json(&self) -> String {
        let uncovered: Vec<String> = self
            .uncovered
            .iter()
            .map(|u| {
                format!(
                    "{{\"offset\":{},\"arm\":\"{}\",\"statically_unreachable\":{},\"feeding\":[{}]}}",
                    u.offset,
                    u.arm,
                    u.dead,
                    u.focus.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(",")
                )
            })
            .collect();
        format!(
            "{{\"statements_covered\":{},\"statements_total\":{},\"statements_unreachable\":{},\"arms_covered\":{},\"arms_total\":{},\"arms_unreachable\":{},\"landings\":{},\"uncovered_arms\":[{}]}}",
            self.statements_covered,
            self.statements_total,
            self.statements_dead,
            self.arms_covered,
            self.arms_total,
            self.arms_dead,
            self.landings,
            uncovered.join(",")
        )
    }
}

pub fn score(unit: &UnitMap, coverage: &Coverage) -> Score {
    let mut score = Score {
        statements_total: unit.statements.len(),
        statements_dead: unit.dead.len(),
        ..Score::default()
    };
    score.statements_covered = coverage.statements.iter().filter(|o| unit.statements.contains(o)).count();
    score.landings = coverage
        .statements
        .iter()
        .filter(|o| !unit.statements.contains(o) && !unit.aliases.contains(o))
        .count();
    let judge = |score: &mut Score, arm: &Arm, label: &'static str, covered: bool| {
        let dead = unit.dead.contains(&arm.offset);
        score.arms_total += 1;
        if dead {
            score.arms_dead += 1;
        }
        if covered {
            score.arms_covered += 1;
        } else {
            score.uncovered.push(Uncovered {
                offset: arm.offset,
                arm: label,
                dead,
                focus: arm.focus.clone(),
            });
        }
    };
    for arm in &unit.arms {
        let reached = coverage.statements.contains(&arm.offset);
        let took = |next: u32| coverage.edges.contains(&(arm.offset, next));
        if arm.kind == ArmKind::Iterator {
            // The body ran when its first statement did; zero iterations is the direct pop
            // (`IteratorPop` reported with its successor only on first-poll exhaustion).
            judge(&mut score, arm, "body", coverage.statements.contains(&arm.end));
            let pop = coverage.edges.iter().any(|&(from, _)| from == arm.target);
            judge(&mut score, arm, "skip", pop);
        } else if arm.kind == ArmKind::Case {
            if arm.target == DEFAULT_TARGET {
                judge(&mut score, arm, "default", reached);
            } else {
                judge(&mut score, arm, "match", took(arm.end));
            }
        } else if arm.end == arm.target {
            judge(&mut score, arm, "degenerate", reached);
        } else {
            judge(&mut score, arm, "fall", took(arm.end));
            judge(&mut score, arm, "jump", took(arm.target));
        }
    }
    score
}

static SEEDS: LazyLock<Option<BTreeMap<String, Vec<u32>>>> = LazyLock::new(|| {
    let path = std::env::var_os("HP2_COVERAGE_SEEDS")?;
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("HP2_COVERAGE_SEEDS {}: {e}", path.to_string_lossy()));
    Some(
        text.lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|line| {
                let (identity, seeds) = line.split_once('\t').expect("seed line is `identity<TAB>seeds`");
                (
                    identity.to_owned(),
                    seeds.split(' ').filter(|s| !s.is_empty()).map(|s| s.parse().expect("seed")).collect(),
                )
            })
            .collect(),
    )
});

/// Every candidate the coverage search tries beyond the base seeds: plain seeds, then mutation
/// seeds over each base seed.
pub fn candidates(base: u32) -> Vec<u32> {
    let plain_end = base + crate::env_usize("HP2_SEARCH_PLAIN", 24) as u32;
    let mutations = crate::env_usize("HP2_SEARCH_MUTATIONS", 8) as u32;
    let mut out: Vec<u32> = (base..plain_end).collect();
    for from in 0..10 {
        for k in 1..=mutations {
            out.push(crate::synth::mutation_seed(from, k));
        }
    }
    out
}

/// The seeds one binding runs: the base range, then (search) every candidate or (normal) the
/// committed extras from `HP2_COVERAGE_SEEDS` (`identity<TAB>seed seed ...`). Identical in both
/// workers by construction.
pub fn seed_list(identity: &str, base: u32) -> Vec<u32> {
    let mut seeds: Vec<u32> = (0..base).collect();
    if std::env::var_os("HP2_DIFF_CANDIDATES").is_some() {
        seeds.extend(candidates(base));
    } else if let Some(extra) = SEEDS
        .as_ref()
        .filter(|_| std::env::var_os("HP2_DIFF_CONTROL").is_none())
        .and_then(|table| table.get(identity))
    {
        seeds.extend(extra);
    }
    seeds
}

/// Per-binding regression floors (`HP2_COVERAGE_FLOORS`: `identity<TAB>statements<TAB>arms`, a
/// `#audit_sha256` header naming the map they were recorded against).
pub fn read_floors(path: &std::path::Path) -> (String, BTreeMap<String, (usize, usize)>) {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("coverage floors {}: {e}", path.display()));
    let (mut sha, mut floors) = (String::new(), BTreeMap::new());
    for line in text.lines().filter(|l| !l.is_empty()) {
        let mut parts = line.split('\t');
        match parts.next() {
            Some("#audit_sha256") => sha = parts.next().unwrap_or("").to_owned(),
            Some(identity) if !identity.starts_with('#') => {
                let statements = parts.next().expect("statements floor").parse().expect("statements floor");
                let arms = parts.next().expect("arms floor").parse().expect("arms floor");
                floors.insert(identity.to_owned(), (statements, arms));
            }
            _ => {}
        }
    }
    (sha, floors)
}

pub fn write_floors(path: &std::path::Path, scores: &[(&'static str, Score)]) {
    let map = map().expect("floors are recorded against a coverage map");
    let mut sorted: Vec<&(&str, Score)> = scores.iter().collect();
    sorted.sort_by_key(|(identity, _)| *identity);
    let mut out = format!("#audit_sha256\t{}\n", map.audit_sha256);
    for (identity, score) in sorted {
        out.push_str(&format!("{identity}\t{}\t{}\n", score.statements_covered, score.arms_covered));
    }
    fs::write(path, out).unwrap_or_else(|e| panic!("write floors {}: {e}", path.display()));
}

/// Bindings whose measured coverage fell below their recorded floor, as text; also the number of
/// measured bindings that have no recorded floor.
pub fn regressions(
    floors: &BTreeMap<String, (usize, usize)>,
    scores: &[(&'static str, Score)],
) -> (Vec<String>, usize) {
    let mut failures = Vec::new();
    let mut unrecorded = 0;
    for (identity, score) in scores {
        match floors.get(*identity) {
            None => unrecorded += 1,
            Some(&(statements, arms)) => {
                if score.statements_covered < statements || score.arms_covered < arms {
                    failures.push(format!(
                        "{identity}: statements {}/{statements} arms {}/{arms} (measured/floor)",
                        score.statements_covered, score.arms_covered
                    ));
                }
            }
        }
    }
    (failures, unrecorded)
}
