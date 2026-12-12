//! The committed breadth summary `conformance/breadth.py` writes (README "Breadth").

use anyhow::Result;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Breadth {
    pub threshold_percent: usize,
    pub harness_revision: String,
    pub dimensions: Vec<Dimension>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dimension {
    pub name: String,
    pub kinds: usize,
    pub covered: usize,
    pub weight: usize,
    pub covered_weight: usize,
    pub unhandled: usize,
    pub blocked: usize,
}

pub fn committed() -> Result<Breadth> {
    Ok(serde_json::from_str(include_str!(
        "../../breadth/summary.json"
    ))?)
}

/// Tenths of a percent rounded down, as `breadth.py` prints them.
fn percent(part: usize, whole: usize) -> String {
    if whole == 0 {
        return "n/a".into();
    }
    let tenths = part * 1000 / whole;
    format!("{}.{}%", tenths / 10, tenths % 10)
}

pub fn print(breadth: &Breadth, revision: &str) {
    let stale = if breadth.harness_revision == revision {
        ""
    } else {
        " (stale: measured at another harness revision; rerun conformance/breadth.py)"
    };
    println!(
        "\nBreadth (conformance/breadth.md){stale}; parity needs {}% weighted in every dimension:\n",
        breadth.threshold_percent
    );
    println!("| Dimension | Kinds covered | Weighted covered | Unhandled kinds | Blocked kinds |\n| --- | ---: | ---: | ---: | ---: |");
    for dimension in &breadth.dimensions {
        println!(
            "| {} | {} / {} | {} | {} | {} |",
            dimension.name,
            dimension.covered,
            dimension.kinds,
            percent(dimension.covered_weight, dimension.weight),
            dimension.unhandled,
            dimension.blocked
        );
    }
}

#[test]
fn the_committed_breadth_summary_reads_and_prints_like_breadth_py() {
    let breadth = committed().unwrap();
    assert!(!breadth.dimensions.is_empty());
    assert!(breadth
        .dimensions
        .iter()
        .all(|dimension| dimension.covered <= dimension.kinds
            && dimension.covered_weight <= dimension.weight));
    assert_eq!(percent(839, 1590), "52.7%");
    assert_eq!(percent(1, 1), "100.0%");
    assert_eq!(percent(0, 0), "n/a");
}
