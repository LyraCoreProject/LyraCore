extern crate lyracore_module as _;

use anyhow::{anyhow, ensure, Context, Result};
use spacetimedb::rt::registry::Registry;
use spacetimedb::spacetimedb_lib::RawModuleDef;
use spacetimedb_sats::serde::SerdeWrapper;
use std::path::PathBuf;

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .context("expected output path ending in .json")?;
    ensure!(
        path.extension().is_some_and(|ext| ext == "json"),
        "expected .json"
    );
    let registry = Registry::load().map_err(|message| anyhow!(message))?;
    let schema = registry.schema();
    let tables = registry.tables().len();
    let reducers = schema.reducers().map_or(0, Vec::len);
    ensure!(
        tables > 0 && reducers > 0,
        "Module is missing from the executable"
    );
    let json = serde_json::to_vec(&SerdeWrapper(RawModuleDef::V10(schema.clone())))?;
    std::fs::write(&path, json)?;
    std::fs::write(path.with_extension("bsatn"), registry.describe())?;
    println!("{tables} tables, {reducers} reducers");
    Ok(())
}
