use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;
use std::path::Path;

use lyracore_conformance::FeatureLedger;
use serde::Serialize;

pub fn is_data_gap(path: &str) -> bool {
    Path::new(path).starts_with("importer")
}

#[derive(Default, Serialize)]
pub struct GapCounts {
    pub behavior: usize,
    pub data_import: usize,
}

#[derive(Default, Serialize)]
pub struct Coverage {
    pub gaps: GapCounts,
    pub systems: BTreeMap<String, SystemCoverage>,
}

#[derive(Default, Serialize)]
pub struct SystemCoverage {
    pub gaps: GapCounts,
    pub by_source: BTreeMap<String, GapCounts>,
}

pub fn coverage(ledger: &FeatureLedger) -> Coverage {
    let mut result = Coverage::default();
    for behavior in ledger.behaviors() {
        let system = result.systems.entry(behavior.system.clone()).or_default();
        for gap in &behavior.known_gaps {
            let data = is_data_gap(&gap.path);
            let counts = system.by_source.entry(gap.path.clone()).or_default();
            if data {
                counts.data_import += 1;
                system.gaps.data_import += 1;
                result.gaps.data_import += 1;
            } else {
                counts.behavior += 1;
                system.gaps.behavior += 1;
                result.gaps.behavior += 1;
            }
        }
    }
    result
}

#[test]
fn coverage_keeps_ledger_gaps_and_source_occurrences_separate() {
    let ledger = super::sample_ledger(true);
    let coverage = coverage(&ledger);
    let gaps: Vec<(&str, &str)> = ledger
        .behaviors()
        .iter()
        .flat_map(|behavior| {
            behavior
                .known_gaps
                .iter()
                .map(|gap| (behavior.system.as_str(), gap.path.as_str()))
        })
        .collect();
    let data = gaps.iter().filter(|(_, path)| is_data_gap(path)).count();
    assert!(
        0 < data && data < gaps.len(),
        "the ledger has both kinds of gap"
    );
    assert_eq!(coverage.gaps.data_import, data);
    assert_eq!(coverage.gaps.behavior, gaps.len() - data);

    let mut sources = BTreeSet::new();
    for (system, covered) in &coverage.systems {
        for (path, counts) in &covered.by_source {
            let source = (system.as_str(), path.as_str());
            let occurrences = gaps.iter().filter(|gap| **gap == source).count();
            let (own, other) = if is_data_gap(path) {
                (counts.data_import, counts.behavior)
            } else {
                (counts.behavior, counts.data_import)
            };
            assert_eq!((own, other), (occurrences, 0), "{system} {path}");
            sources.insert(source);
        }
    }
    assert_eq!(sources, gaps.into_iter().collect::<BTreeSet<_>>());
}

#[test]
fn only_importer_paths_are_data_import_gaps() {
    assert!(is_data_gap("importer/src/world_import_creatures.rs"));
    assert!(!is_data_gap("module/src/spell/cast/resolve.rs"));
}
