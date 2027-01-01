//! The Realm Record, a file in the data directory. docs/danger-zones.md#the-realm-record has its rules.

use anyhow::{ensure, Context, Result};
use spacetimedb::host::native::watchdog;
use spacetimedb_paths::server::ServerDataDir;
use std::{fs, io, io::Write as _, path::Path};

/// The Format Number of the data that this Host writes.
const FORMAT: u32 = 1;
/// Released Hosts look for this name and for the names of the fields, so neither can change.
const FILE: &str = "realm.json";
/// The Releases of 0.1 wrote no record, so it is not known which one created the Realm.
pub const LINE_0_1: &str = "0.1";
const SOURCE: &str = "source";

#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
struct Record {
    format: u32,
    created_by: String,
    updated_by: String,
}

/// Ends the Host and its watchdog if only a later Release can read the data.
pub fn require_readable(data_dir: &ServerDataDir) {
    if let Err(error) = check(data_dir) {
        eprintln!("Error: {error:#}");
        std::process::exit(watchdog::REFUSED);
    }
}

/// Fails if only a later Release can read the data.
pub fn check(data_dir: &ServerDataDir) -> Result<()> {
    read(&data_dir.0, &this_release()).map(|_| ())
}

/// Writes the record of this Release. It keeps the creator of a Realm that has a record.
pub fn write(data_dir: &ServerDataDir, creator: Option<&str>) -> Result<()> {
    update(&data_dir.0, creator, &this_release())
}

fn read(data_dir: &Path, this: &str) -> Result<Option<Record>> {
    let path = data_dir.join(FILE);
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let record: Record = serde_json::from_slice(&text).with_context(|| {
        format!(
            "{} is damaged. Nothing was changed. Take this file from a backup",
            path.display()
        )
    })?;
    ensure!(
        record.format <= FORMAT,
        "the data of this Realm has format {}, from {}. This is {}, which reads only up to format {FORMAT}. \
         Nothing was changed. Run the Realm with that version or a later one, or go back to a copy of the data \
         from before the update",
        record.format,
        name(&record.updated_by),
        name(this),
    );
    Ok(Some(record))
}

fn update(data_dir: &Path, creator: Option<&str>, this: &str) -> Result<()> {
    let old = read(data_dir, this)?;
    let created_by = old.as_ref().map(|old| old.created_by.as_str());
    let new = Record {
        format: FORMAT,
        created_by: created_by.or(creator).unwrap_or(this).to_owned(),
        updated_by: this.to_owned(),
    };
    if old.as_ref() == Some(&new) {
        return Ok(());
    }
    let (path, unfinished) = (data_dir.join(FILE), data_dir.join("realm.json.new"));
    let mut file = fs::File::create(&unfinished)?;
    serde_json::to_writer_pretty(&mut file, &new)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::rename(unfinished, path)?;
    fs::File::open(data_dir)?.sync_all()?;
    Ok(())
}

fn name(version: &str) -> String {
    if version == SOURCE {
        "a Source Checkout of LyraCore".into()
    } else {
        format!("LyraCore {version}")
    }
}

/// The version of the Release that this Host is a part of.
fn this_release() -> String {
    let host = std::env::current_exe().unwrap_or_default();
    release_of(&host).unwrap_or_else(|| SOURCE.into())
}

/// A Release has the Host in `libexec/`, and `release.json` beside that folder.
fn release_of(host: &Path) -> Option<String> {
    let manifest = fs::read(host.parent()?.parent()?.join("release.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest).ok()?;
    Some(manifest["version"].as_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(data: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(data.join(FILE)).unwrap()).unwrap()
    }

    fn record(created_by: &str, updated_by: &str) -> serde_json::Value {
        serde_json::json!({"format": 1, "created_by": created_by, "updated_by": updated_by})
    }

    #[test]
    fn an_update_changes_the_last_release_and_not_the_first() {
        let data = tempfile::tempdir().unwrap();
        update(data.path(), None, "0.2.0").unwrap();
        assert_eq!(written(data.path()), record("0.2.0", "0.2.0"));
        update(data.path(), None, "0.2.1+mine").unwrap();
        assert_eq!(written(data.path()), record("0.2.0", "0.2.1+mine"));
    }

    #[test]
    fn a_realm_from_0_1_says_so_also_after_a_second_conversion() {
        let data = tempfile::tempdir().unwrap();
        update(data.path(), Some(LINE_0_1), "0.2.0").unwrap();
        assert_eq!(written(data.path()), record("0.1", "0.2.0"));
        update(data.path(), None, "0.2.1").unwrap();
        assert_eq!(written(data.path()), record("0.1", "0.2.1"));
    }

    #[test]
    fn a_start_of_the_same_release_writes_nothing() {
        let data = tempfile::tempdir().unwrap();
        update(data.path(), None, "0.2.0").unwrap();
        let inode =
            || std::os::unix::fs::MetadataExt::ino(&data.path().join(FILE).metadata().unwrap());
        let before = inode();
        update(data.path(), None, "0.2.0").unwrap();
        assert_eq!(inode(), before);
    }

    #[test]
    fn a_later_format_is_refused_with_both_versions_and_stays_as_it_is() {
        for (later, named) in [
            ("0.3.0", "LyraCore 0.3.0"),
            (SOURCE, "a Source Checkout of LyraCore"),
        ] {
            let data = tempfile::tempdir().unwrap();
            let text = format!(
                r#"{{"format": 2, "created_by": "0.2.0", "updated_by": "{later}", "later": [1]}}"#
            );
            fs::write(data.path().join(FILE), &text).unwrap();
            for refusal in [
                read(data.path(), "0.2.0").map(|_| ()),
                update(data.path(), None, "0.2.0"),
            ] {
                let refusal = refusal.unwrap_err().to_string();
                for part in ["format 2", named, "LyraCore 0.2.0", "format 1."] {
                    assert!(refusal.contains(part), "{refusal}");
                }
            }
            assert_eq!(fs::read_to_string(data.path().join(FILE)).unwrap(), text);
        }
    }

    #[test]
    fn a_damaged_record_is_not_replaced() {
        let data = tempfile::tempdir().unwrap();
        fs::write(data.path().join(FILE), "{").unwrap();
        assert!(update(data.path(), None, "0.2.0").is_err());
        assert_eq!(fs::read_to_string(data.path().join(FILE)).unwrap(), "{");
    }

    #[test]
    fn a_host_finds_the_release_that_it_is_a_part_of() {
        let release = tempfile::tempdir().unwrap();
        let host = release.path().join("libexec/spacetimedb-standalone");
        assert_eq!(release_of(&host), None);
        fs::write(
            release.path().join("release.json"),
            r#"{"version": "0.2.0", "os": "linux"}"#,
        )
        .unwrap();
        assert_eq!(release_of(&host).as_deref(), Some("0.2.0"));
    }
}
