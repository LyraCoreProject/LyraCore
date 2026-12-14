//! DBCStores.cpp reads both name lists in ID order. The Module translates
//! DBC boundaries and validates every expression before installing the lists.
use crate::{
    dbc::{open_chain, read_table},
    dump::parse_table,
    shard::Shard,
    world_source::WorldSource,
};
use anyhow::Result;
use serde_json::json;
use std::path::Path;
use wow_dbc::vanilla_tables::{names_profanity::NamesProfanity, names_reserved::NamesReserved};

fn patterns(rows: impl Iterator<Item = (u32, String)>) -> Vec<String> {
    rows.collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect()
}

pub(crate) fn run(dbc: &str, dump: &str, apply: bool, shard: &Shard) -> Result<()> {
    let mut chain = open_chain(Path::new(dbc))?;
    let profanity: NamesProfanity = read_table(&mut chain)?;
    let reserved: NamesReserved = read_table(&mut chain)?;
    let profane = patterns(profanity.rows.into_iter().map(|r| (r.id.id, r.name)));
    let reserved = patterns(reserved.rows.into_iter().map(|r| (r.id.id, r.name)));
    // Dry runs must catch the same unsupported patterns as the Module.
    regex::RegexSetBuilder::new(
        profane
            .iter()
            .chain(&reserved)
            .map(|pattern| pattern.replacen(r"\<", "^", 1).replacen(r"\>", "$", 1)),
    )
    .case_insensitive(true)
    .build()?;
    let source = WorldSource::open(Path::new(dump))?;
    let names = parse_table(&source, "reserved_name")?;
    let exact = names
        .iter()
        .map(|r| r.text("name"))
        .collect::<Result<Vec<_>>>()?;
    eprintln!(
        "{} profanity patterns, {} reserved patterns, {} exact names",
        profane.len(),
        reserved.len(),
        exact.len()
    );
    if apply {
        shard.call_reducer_args(
            "native_import_name_policy",
            &[json!(profane), json!(reserved), json!(exact)],
        )?;
    }
    Ok(())
}

#[test]
fn name_policy_import_preserves_dbc_boundaries_and_id_order() {
    let names = patterns([(12, r"\<Keeper\>".to_owned()), (3, "Éloïse".to_owned())].into_iter());
    assert_eq!(names, ["Éloïse", r"\<Keeper\>"]);
}
