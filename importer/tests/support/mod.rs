use std::path::Path;
use std::process::Output;

use rusqlite::Connection;
use serde_json::Value;

/// An empty World Source with every table and column the pinned vmangos profile reads.
pub fn world_source(path: &Path) -> Connection {
    let profile: Value =
        serde_json::from_str(include_str!("../../manifests/vmangos-4641790.json")).unwrap();
    let db = Connection::open(path).unwrap();
    for (table, contract) in profile["tables"].as_object().unwrap() {
        let mut columns = Vec::new();
        for (kind, names) in contract["columns"].as_object().unwrap() {
            for name in names.as_array().unwrap() {
                let default = if kind == "text" { "''" } else { "0" };
                columns.push(format!(
                    "\"{}\" {kind} DEFAULT {default}",
                    name.as_str().unwrap()
                ));
            }
        }
        let key = match table.as_str() {
            "item_template" | "creature_template" => Some("entry,patch"),
            "spell_template" => Some("entry,build"),
            "npc_vendor" | "npc_vendor_template" => Some("entry,item"),
            "creature_loot_template" | "reference_loot_template" => {
                Some("entry,item,groupid,patch_min")
            }
            "forbidden_items" => Some("entry"),
            "item_enchantment_template" => Some("entry,ench"),
            "areatrigger_teleport" => Some("id,patch"),
            _ => None,
        };
        if let Some(key) = key {
            columns.push(format!("PRIMARY KEY ({key})"));
        }
        db.execute_batch(&format!("CREATE TABLE \"{table}\" ({})", columns.join(",")))
            .unwrap();
    }
    db
}

pub fn output_text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
