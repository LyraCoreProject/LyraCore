    let check = core_root().join("census-input").join(format!("{}.check", scenario.id));
    let checks: std::collections::BTreeMap<String, (String, Vec<u64>)> =
        serde_json::from_slice(&std::fs::read(check)?)?;
    let mut counts = Vec::new();
    for (table, (column, expected)) in checks {
        let rows = shard.query_rows(&format!("SELECT {column} FROM game_{table}"));
        let have = rows.iter().map(|row| row[&column].parse::<u64>())
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        for id in &expected {
            ensure!(have.contains(id), "missing seeded game_{table}.{column}={id}");
        }
        counts.push((table,expected.len()));
    }
    let capture = PathBuf::from(std::env::var("CENSUS_CAPTURE")?);
    std::fs::write(capture.join(format!("{}.readback",scenario.id)),serde_json::to_vec(&counts)?)?;
