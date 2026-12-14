use crate::support::read_counter;
use std::fmt;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum FindingKind {
    GeneratorBug,
    CompilerIce,
    Crash,
    TimedOut,
    ModeDivergent,
    AllocImbalance,
    NumberStringLeak,
}

impl FindingKind {
    pub fn label(self) -> &'static str {
        match self {
            FindingKind::GeneratorBug => "GENERATOR BUG",
            FindingKind::CompilerIce => "COMPILER ICE",
            FindingKind::Crash => "CRASH",
            FindingKind::TimedOut => "TIMED OUT",
            FindingKind::ModeDivergent => "MODE-DIVERGENT",
            FindingKind::AllocImbalance => "ALLOC != FREE",
            FindingKind::NumberStringLeak => {
                "ALLOC != FREE (string pair only, program calls Number)"
            }
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Finding {
    pub seed: u64,
    pub kind: FindingKind,
    pub report: String,
}

impl Finding {
    pub fn new(seed: u64, kind: FindingKind, report: String) -> Self {
        Finding { seed, kind, report }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} seed {}: {}",
            self.kind.label(),
            self.seed,
            self.report
        )
    }
}

pub struct KnownFindings {
    pub kind: FindingKind,
    pub card: &'static str,
    pub nondeterministic: bool,
    pub seeds: &'static [u64],
}

pub struct StaleEntry {
    pub seed: u64,
    pub group: &'static KnownFindings,
}

pub struct GatedFindings<'findings> {
    pub unknown: Vec<&'findings Finding>,
    pub known: Vec<(&'findings Finding, &'static KnownFindings)>,
    pub stale: Vec<StaleEntry>,
}

pub fn gate_known_findings<'findings>(
    findings: &'findings [Finding],
    seeds: Range<u64>,
    known_findings: &'static [KnownFindings],
) -> GatedFindings<'findings> {
    let mut unknown = Vec::new();
    let mut known = Vec::new();
    for finding in findings {
        match known_findings
            .iter()
            .find(|group| group.kind == finding.kind && group.seeds.contains(&finding.seed))
        {
            Some(group) => known.push((finding, group)),
            None => unknown.push(finding),
        }
    }
    let stale = known_findings
        .iter()
        .filter(|group| !group.nondeterministic)
        .flat_map(|group| group.seeds.iter().map(move |seed| StaleEntry { seed: *seed, group }))
        .filter(|entry| seeds.contains(&entry.seed))
        .filter(|entry| {
            !findings
                .iter()
                .any(|finding| finding.seed == entry.seed && finding.kind == entry.group.kind)
        })
        .collect();
    GatedFindings {
        unknown,
        known,
        stale,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct AllocCounters {
    pub alloc: u64,
    pub free: u64,
    pub handle_alloc: u64,
    pub handle_free: u64,
    pub string_alloc: u64,
    pub string_free: u64,
}

impl AllocCounters {
    pub fn parse(counter_file_text: &str) -> Result<Self, String> {
        let value = |key: &str| read_counter(counter_file_text, key);
        Ok(AllocCounters {
            alloc: value("alloc")?,
            free: value("free")?,
            handle_alloc: value("handle_alloc")?,
            handle_free: value("handle_free")?,
            string_alloc: value("string_alloc")?,
            string_free: value("string_free")?,
        })
    }

    pub fn only_string_pair_unbalanced(&self) -> bool {
        self.string_alloc != self.string_free
            && self.alloc == self.free
            && self.handle_alloc == self.handle_free
    }

    pub fn imbalances(&self) -> Vec<String> {
        [
            ("heap alloc/free", self.alloc, self.free),
            (
                "CPU join handle alloc/free",
                self.handle_alloc,
                self.handle_free,
            ),
            ("string alloc/free", self.string_alloc, self.string_free),
        ]
        .into_iter()
        .filter(|(_, allocated, freed)| allocated != freed)
        .map(|(label, allocated, freed)| format!("{label}: {allocated} != {freed}"))
        .collect()
    }
}

#[cfg(test)]
mod contract {
    use super::*;

    const BALANCED: &str = "alloc=9\nfree=9\nhandle_alloc=4\nhandle_free=4\nstring_alloc=13\nstring_free=13\nstring_alloc_bytes=53\nstring_free_bytes=53\n";

    // bug: a leaking generated program reports as balanced because the counter parse drops a pair, so the alloc-counter mode passes vacuously | tier: High
    #[test]
    fn each_counter_pair_is_reported_when_it_differs() {
        let leaking = BALANCED
            .replace("free=9", "free=8")
            .replace("handle_free=4", "handle_free=3")
            .replace("string_free=13", "string_free=12");
        let counters = AllocCounters::parse(&leaking).expect("parse");
        assert_eq!(counters.imbalances().len(), 3);
        let balanced = AllocCounters::parse(BALANCED).expect("parse");
        assert!(balanced.imbalances().is_empty());
    }

    // bug: a heap or join-handle leak is classed with the known string-only leak and so reported under the wrong card | tier: High
    #[test]
    fn only_the_string_pair_counts_as_string_only() {
        let string_only =
            AllocCounters::parse(&BALANCED.replace("string_free=13", "string_free=12"))
                .expect("parse");
        assert!(string_only.only_string_pair_unbalanced());
        let with_heap = AllocCounters::parse(
            &BALANCED
                .replace("string_free=13", "string_free=12")
                .replace("free=9", "free=8"),
        )
        .expect("parse");
        assert!(!with_heap.only_string_pair_unbalanced());
        let balanced = AllocCounters::parse(BALANCED).expect("parse");
        assert!(!balanced.only_string_pair_unbalanced());
    }

    const LEAKY: KnownFindings = KnownFindings {
        kind: FindingKind::NumberStringLeak,
        card: "#702",
        nondeterministic: false,
        seeds: &[3, 4],
    };
    const FLAKY: KnownFindings = KnownFindings {
        kind: FindingKind::ModeDivergent,
        card: "#628",
        nondeterministic: true,
        seeds: &[5],
    };
    static GROUPS: [KnownFindings; 2] = [LEAKY, FLAKY];

    fn finding(seed: u64, kind: FindingKind) -> Finding {
        Finding::new(seed, kind, String::new())
    }

    // bug: a new finding, or a listed finding that stopped reproducing, passes the gate, so the known list grows silently or never shrinks | tier: High
    #[test]
    fn the_gate_fails_a_new_finding_and_a_listed_finding_that_stopped_reproducing() {
        let findings = [
            finding(3, FindingKind::NumberStringLeak),
            finding(9, FindingKind::NumberStringLeak),
            finding(3, FindingKind::Crash),
        ];
        let gated = gate_known_findings(&findings, 0..24, &GROUPS);
        assert_eq!(gated.known.len(), 1);
        let unknown: Vec<(u64, FindingKind)> = gated
            .unknown
            .iter()
            .map(|finding| (finding.seed, finding.kind))
            .collect();
        assert_eq!(
            unknown,
            [(9, FindingKind::NumberStringLeak), (3, FindingKind::Crash)]
        );
        let stale: Vec<u64> = gated.stale.iter().map(|entry| entry.seed).collect();
        assert_eq!(stale, [4]);
    }

    // bug: a nondeterministic listed finding that happens not to appear in one run fails the gate, or a listed entry outside the run's seed range is called stale | tier: High
    #[test]
    fn a_nondeterministic_entry_may_be_absent_and_entries_outside_the_range_are_not_stale() {
        let findings = [finding(3, FindingKind::NumberStringLeak)];
        let gated = gate_known_findings(&findings, 0..4, &GROUPS);
        assert!(gated.stale.is_empty());
        assert!(gated.unknown.is_empty());
    }

    // bug: a program that wrote no counters is read as balanced, so a crash before exit hides a leak | tier: High
    #[test]
    fn a_missing_counter_key_is_an_error_not_zero() {
        let error = AllocCounters::parse("alloc=1\nfree=1\n").expect_err("missing keys");
        assert!(error.contains("handle_alloc"), "{error}");
    }
}
