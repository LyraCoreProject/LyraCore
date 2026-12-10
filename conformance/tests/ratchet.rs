#[path = "../support/ratchet.rs"]
mod ratchet;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use lyracore_conformance::FeatureLedger;

// A listed scenario without a tier 1 test is unmeasured and has no baseline entry. `tests/ledger.rs`
// checks that each listed scenario is in the catalogue and names the Behavior that lists it; the
// catalogue may hold scenarios no Behavior lists yet.
#[test]
fn every_tier1_test_has_one_baseline() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ledger = FeatureLedger::load(&root.join("features"))?;
    let baseline = ratchet::Baseline::read(&root.join("tier1-baseline.json"))?;
    let listed: BTreeMap<_, _> = ledger
        .behaviors()
        .iter()
        .flat_map(|behavior| {
            behavior
                .scenarios
                .iter()
                .map(|id| (id.as_str(), behavior.id.as_str()))
        })
        .collect();
    let measured: BTreeMap<_, _> = baseline
        .scenarios
        .iter()
        .map(|entry| (entry.scenario.as_str(), entry.behavior.as_str()))
        .collect();
    assert_eq!(
        measured.len(),
        baseline.scenarios.len(),
        "duplicate baseline entry"
    );
    let tested = lyracore_conformance::tier1_scenarios(root.parent().context("core root")?)?;
    assert_eq!(
        measured.keys().copied().collect::<BTreeSet<_>>(),
        tested.iter().map(String::as_str).collect::<BTreeSet<_>>(),
        "a baseline entry exists exactly for each scenario with a tier 1 test"
    );
    for (scenario, behavior) in measured {
        assert_eq!(
            listed.get(scenario),
            Some(&behavior),
            "{scenario}: the baseline names another Behavior than the ledger"
        );
    }
    Ok(())
}
