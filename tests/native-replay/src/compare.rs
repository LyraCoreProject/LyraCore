use super::*;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::ProductValue;
use spacetimedb_schema::schema::{Schema, TableSchema};

fn difference(def: &ModuleDef, name: &str, left: &[u8], right: &[u8]) -> String {
    let byte = left.iter().zip(right).take_while(|(a, b)| a == b).count();
    if let Some(table) = def.tables().find(|t| &*t.accessor_name == name) {
        let schema = TableSchema::from_module_def(def, table, (), TableId::SENTINEL);
        let decode = |mut row: &[u8]| ProductValue::decode(&schema.row_type, &mut row);
        if let (Ok(a), Ok(b)) = (decode(left), decode(right)) {
            for ((x, y), col) in a.elements.iter().zip(&*b.elements).zip(&schema.columns) {
                let (x, y) = (bsatn::to_vec(x).unwrap(), bsatn::to_vec(y).unwrap());
                if x != y {
                    let i = x.iter().zip(&y).take_while(|(a, b)| a == b).count();
                    let packet = if name == "game_native_packet" {
                        routing::packet(left)
                    } else {
                        String::new()
                    };
                    return format!(
                        "{name}.{}{packet} byte {i}, expected {:?}, observed {:?}",
                        col.col_name,
                        x.get(i),
                        y.get(i)
                    );
                }
            }
        }
    }
    format!(
        "{name} byte {byte}, expected {:?}, observed {:?}",
        left.get(byte),
        right.get(byte)
    )
}

/// Native rules keep the rows of a live table in an order of their own. Events have the order of their writes.
fn any_order(def: &ModuleDef, name: &str) -> bool {
    let table = def.tables().find(|t| &*t.accessor_name == name);
    table.is_some_and(|t| t.name.starts_with("volatile_") && !t.is_event)
}

pub fn tables(def: &ModuleDef, kind: &str, left: &Tables, right: &Tables) -> Result<()> {
    if left == right {
        return Ok(());
    }
    for name in left.keys().chain(right.keys()) {
        let mut sides = [left, right].map(|rows| rows.get(name).cloned().unwrap_or_default());
        if any_order(def, name) {
            sides.iter_mut().for_each(|rows| rows.sort_unstable());
        }
        let [a, b] = &sides;
        if a == b {
            continue;
        }
        ensure!(
            a.len() == b.len(),
            "{kind} {name} expected {} rows, observed {}",
            a.len(),
            b.len()
        );
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            if x != y {
                bail!("{kind} row {i} {}", difference(def, name, x, y));
            }
        }
    }
    Ok(())
}

pub fn results(def: &ModuleDef, left: &Observed, right: &Observed) -> Result<()> {
    ensure!(
        left.error == right.error,
        "error text expected {:?}, observed {:?}",
        left.error,
        right.error
    );
    for (i, (a, b)) in left.effects.iter().zip(&right.effects).enumerate() {
        if a == b {
            continue;
        }
        if a.0 != b.0 || a.1 != b.1 {
            bail!(
                "effect {i} expected {} {}, observed {} {}",
                a.0,
                a.1,
                b.0,
                b.1
            );
        }
        let skip = usize::from(a.0 == "find" && a.2.first() == Some(&0) && b.2.first() == Some(&0));
        bail!(
            "effect {i} {} {}",
            a.0,
            difference(def, &a.1, &a.2[skip..], &b.2[skip..])
        );
    }
    ensure!(
        left.effects.len() == right.effects.len(),
        "effect count expected {}, observed {}",
        left.effects.len(),
        right.effects.len()
    );
    if left.ids != right.ids {
        let i = left
            .ids
            .iter()
            .zip(&right.ids)
            .take_while(|(a, b)| a == b)
            .count();
        bail!(
            "ID {i} expected {:?}, observed {:?}",
            left.ids.get(i),
            right.ids.get(i)
        );
    }
    tables(def, "insert", &left.inserted, &right.inserted)?;
    tables(def, "delete", &left.deleted, &right.deleted)?;
    if left.deliveries != right.deliveries {
        for client in left.deliveries.keys().chain(right.deliveries.keys()) {
            let a = left
                .deliveries
                .get(client)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let b = right
                .deliveries
                .get(client)
                .map(Vec::as_slice)
                .unwrap_or_default();
            if a != b {
                let i = a.iter().zip(b).take_while(|(a, b)| a == b).count();
                bail!(
                    "connection {client} packet {i} expected {:?}, observed {:?}",
                    a.get(i),
                    b.get(i)
                );
            }
        }
    }
    Ok(())
}
