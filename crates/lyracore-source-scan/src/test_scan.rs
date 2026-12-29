use std::io::Write;

pub use crate::source_scan::in_comment as on_comment_line;

pub fn line_of(content: &str, byte_idx: usize) -> usize {
    content[..byte_idx].matches('\n').count() + 1
}

fn is_standalone_ident(content: &str, byte_idx: usize, name: &str) -> bool {
    let before_ok = content[..byte_idx]
        .chars()
        .next_back()
        .map(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .unwrap_or(true);
    let after_ok = content[byte_idx + name.len()..]
        .chars()
        .next()
        .map(|c| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(true);
    before_ok && after_ok
}

pub fn raw_table_reads(
    content: &str,
    accessors: &[&'static str],
    opens: impl Fn(&str, usize) -> bool,
) -> Vec<(usize, &'static str)> {
    let code = crate::source_scan::code_only(content);
    let content = code.as_str();
    let mut out = Vec::new();
    let mut handles = Vec::new();
    for accessor in accessors {
        let call = format!("{accessor}()");
        for (idx, _) in content.match_indices(&call) {
            if content[..idx].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            if opens(content, idx + call.len()) {
                out.push((line_of(content, idx), *accessor));
            }
            // A handle bound from any receiver, by value or by reference: `let x = &db.table();`.
            if !content[idx + call.len()..].starts_with(';') {
                continue;
            }
            let line_start = content[..idx].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let head = content[line_start..idx]
                .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '.')
                .trim_end();
            let head = head.strip_suffix('&').unwrap_or(head).trim_end();
            let Some(head) = head.strip_suffix('=') else {
                continue;
            };
            let mut words = head.split_whitespace();
            if words.next() != Some("let") {
                continue;
            }
            let Some(name) = words.next_back() else {
                continue;
            };
            if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let start = idx + call.len() + 1;
            let mut depth = 0;
            let end = content[start..]
                .char_indices()
                .find_map(|(offset, character)| match character {
                    '{' => {
                        depth += 1;
                        None
                    }
                    '}' if depth == 0 => Some(start + offset),
                    '}' => {
                        depth -= 1;
                        None
                    }
                    _ => None,
                })
                .unwrap_or(content.len());
            handles.push((name.to_string(), *accessor, start, end));
        }
    }
    for (name, accessor, start, end) in &handles {
        for (relative, _) in content[*start..*end].match_indices(name.as_str()) {
            let idx = start + relative;
            if !is_standalone_ident(content, idx, name) {
                continue;
            }
            if opens(content, idx + name.len()) {
                out.push((line_of(content, idx), *accessor));
            }
        }
    }
    out.sort();
    out
}

pub fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("this crate is two directories below the repo root")
        .to_path_buf()
}

// Skip a missing file only when its owning Package or its `scripts/` root is absent.
fn optional_owner(rel: &str) -> Option<String> {
    let mut segs = rel.split('/');
    match segs.next()? {
        "packages" => segs.next().map(|pkg| format!("packages/{pkg}")),
        "scripts" => Some("scripts".to_string()),
        _ => None,
    }
}

pub fn is_installed(rel: &str) -> bool {
    optional_owner(rel).is_none_or(|dir| repo_root().join(dir).is_dir())
}

pub fn read_scanned(rel: &str) -> Option<String> {
    match std::fs::read_to_string(repo_root().join(rel)) {
        Ok(src) => Some(src),
        Err(_) if !is_installed(rel) => {
            let dir = optional_owner(rel).unwrap_or_default();
            let _ = writeln!(
                std::io::stderr(),
                "note: skipping the scan of {rel} — {dir}/ is not installed in this checkout"
            );
            None
        }
        Err(e) => panic!(
            "cannot read {rel}: {e}; its directory exists, so fix the path or move the pin with the file"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_table_reads_ignores_comments_and_literals_but_keeps_live_reads() {
        let src = r###"fn f() {
    assert!(!tick.contains("game_world_entity().iter()"));
    /* game_world_entity().iter(); /* nested */ */
    let example = r#"game_world_entity().iter()"#;
    ctx.db.game_world_entity().iter();
    sweep_transfer_game_world_entity().iter();
    #[cfg(test)] { ctx.db.game_world_entity().iter(); }
}"###;
        let found = raw_table_reads(src, &["game_world_entity"], |content, byte_idx| {
            content[byte_idx..].starts_with(".iter()")
        });
        assert_eq!(found, [(5, "game_world_entity")]);
    }

    #[test]
    fn table_handles_only_apply_inside_their_binding_scope() {
        let source = "fn first() {
let rows = ctx.db.game_world_entity();
rows.insert(entity);
}
fn second() {
let rows = ctx.db.package_rows();
rows.insert(state);
}
fn third() {
let rows = ctx.db.game_world_entity();
rows.insert(entity);
}";
        let found = raw_table_reads(source, &["game_world_entity"], |content, offset| {
            content[offset..].starts_with(".insert(")
        });
        assert_eq!(found, [(3, "game_world_entity"), (11, "game_world_entity")]);
    }

    #[test]
    fn optional_owner_scopes_a_package_to_its_own_directory() {
        assert_eq!(
            optional_owner("packages/sample_package/src/mod.rs").as_deref(),
            Some("packages/sample_package"),
            "a missing package is skipped per package, not for all of `packages/`"
        );
        assert_eq!(
            optional_owner("scripts/publish-module.sh").as_deref(),
            Some("scripts")
        );
        assert_eq!(optional_owner("module/src/world.rs"), None);
        assert_eq!(optional_owner("native-host/src/mod.rs"), None);
        assert_eq!(optional_owner("crates/lyracore-shared/src/lib.rs"), None);
    }

    #[test]
    fn read_scanned_reads_a_shipped_file() {
        let src = read_scanned("crates/lyracore-source-scan/src/test_scan.rs")
            .expect("crates/ is never optional, so this can never be skipped");
        assert_eq!(
            src,
            std::fs::read_to_string(
                repo_root().join("crates/lyracore-source-scan/src/test_scan.rs")
            )
            .unwrap()
        );
    }

    #[test]
    #[should_panic(expected = "its directory exists")]
    fn read_scanned_panics_on_a_missing_file_whose_directory_is_installed() {
        let _ = read_scanned("module/src/no-such-file-exists.rs");
    }

    #[test]
    fn read_scanned_skips_a_package_that_is_not_installed() {
        assert!(
            read_scanned("packages/definitely-not-installed/src/mod.rs").is_none(),
            "an uninstalled package is skipped"
        );
    }
}
