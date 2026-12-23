mod support;

use std::process::Command;

use support::output_text;

const WORLD_SOURCE: &str = "MELD_LYRACORE_WORLD_SOURCE";

fn read_spell() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lyracore-importer"));
    command.args(["--read-spell-source", "133"]);
    command
}

#[test]
fn the_editor_can_read_a_spell_from_its_world_source_and_dump_takes_priority() {
    let source = std::env::temp_dir().join(format!("editor-spell-{}.sqlite", std::process::id()));
    support::world_source(&source)
        .execute_batch(
            "INSERT INTO spell_template (entry, build, name) VALUES (133, 5875, 'Test bolt')",
        )
        .unwrap();

    let from_env = read_spell().env(WORLD_SOURCE, &source).output().unwrap();
    let from_flag = read_spell()
        .env(WORLD_SOURCE, source.with_extension("missing"))
        .arg("--dump")
        .arg(&source)
        .output()
        .unwrap();
    std::fs::remove_file(source).unwrap();

    for output in [from_env, from_flag] {
        assert!(output.status.success(), "{}", output_text(&output));
        let spell: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(spell["name"], "Test bolt");
    }
}

#[test]
fn a_missing_world_source_names_both_ways_to_set_it() {
    for output in [
        read_spell().env_remove(WORLD_SOURCE).output().unwrap(),
        read_spell().env(WORLD_SOURCE, "").output().unwrap(),
    ] {
        assert!(!output.status.success());
        let message = output_text(&output);
        assert!(
            message.contains("--dump") && message.contains(WORLD_SOURCE),
            "{message}"
        );
    }
}
