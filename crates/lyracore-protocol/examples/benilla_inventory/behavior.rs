//! Test discovery records source presence, not execution or passing results.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{btree_map::Entry, BTreeMap};
use std::path::Path;
use syn::visit::{self, Visit};

pub fn inventory(root: &Path) -> Result<Value> {
    let ledger = lyracore_conformance::FeatureLedger::load(&root.join("conformance/features"))?;
    let mut behaviors = serde_json::to_value(ledger.behaviors())?;
    let rows = behaviors.as_array_mut().context("behavior list")?;
    let mut files = BTreeMap::new();
    for behavior in rows {
        for test in behavior["tests"].as_array_mut().context("behavior tests")? {
            let path = test["path"].as_str().context("test path")?;
            let name = test["function"].as_str().context("test function")?;
            let tests = match files.entry(path.to_owned()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let file = root.join(path);
                    let tests = if path.ends_with(".py") {
                        python_declarations(&file)
                    } else {
                        declarations(path, &std::fs::read_to_string(file)?)
                    }
                    .with_context(|| format!("parse behavior evidence {path}"))?;
                    entry.insert(tests)
                }
            };
            let ignored = test_evidence(tests, name)
                .with_context(|| format!("behavior evidence {path}::{name}"))?;
            test["source_present"] = json!(true);
            test["ignored_by_default"] = json!(ignored);
            test["execution"] = json!("not_run_by_inventory");
        }
    }
    Ok(behaviors)
}

pub fn matching_behaviors(message: &Value, behaviors: &Value) -> Value {
    let field = if message["direction"] == "client_to_module" {
        "requests"
    } else {
        "replies"
    };
    json!(behaviors
        .as_array()
        .into_iter()
        .flatten()
        .filter(|behavior| behavior[field]
            .as_array()
            .is_some_and(|opcodes| opcodes.contains(&message["opcode"])))
        .map(|behavior| &behavior["id"])
        .collect::<Vec<_>>())
}

// tier1.rs expands each declaration into an ignored #[test]. Parse only its
// item-level macro invocations, never names inside the runner expressions.
fn trace_tests(input: syn::parse::ParseStream<'_>) -> syn::Result<Vec<syn::Ident>> {
    let mut names = Vec::new();
    while !input.is_empty() {
        input.parse::<syn::Token![fn]>()?;
        names.push(input.parse()?);
        let args;
        syn::parenthesized!(args in input);
        if !args.is_empty() {
            return Err(args.error("expected a zero-argument trace test"));
        }
        input.parse::<syn::Token![=]>()?;
        input.parse::<syn::Expr>()?;
        input.parse::<syn::Token![;]>()?;
    }
    Ok(names)
}

const TIER1: &str = "module/tests/conformance/tier1.rs";

#[derive(Default)]
struct Tests {
    matches: BTreeMap<String, Vec<bool>>,
}

impl<'ast> Visit<'ast> for Tests {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let has_attribute = |name: &str| {
            item.attrs.iter().any(|attribute| {
                attribute
                    .path()
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == name)
            })
        };
        if has_attribute("test") {
            self.matches
                .entry(item.sig.ident.to_string())
                .or_default()
                .push(has_attribute("ignore"));
        }
        visit::visit_item_fn(self, item);
    }
}

// Inspect plain unittest methods without importing the module. Decorators can
// change discovery or skip status, so do not infer evidence for decorated tests.
fn python_declarations(path: &Path) -> Result<Tests> {
    let output = std::process::Command::new("python3")
        .args(["-I", "-B", "-c", r#"
import ast, pathlib, sys
tree = ast.parse(pathlib.Path(sys.argv[1]).read_bytes())
for case in tree.body:
    if not isinstance(case, ast.ClassDef) or case.decorator_list:
        continue
    if not any(isinstance(base, ast.Attribute) and base.attr == "TestCase"
               and isinstance(base.value, ast.Name) and base.value.id == "unittest"
               for base in case.bases):
        continue
    for method in case.body:
        if isinstance(method, ast.FunctionDef) and method.name.startswith("test_") and not method.decorator_list:
            print(method.name)
"#])
        .arg(path)
        .output()?;
    if !output.status.success() {
        bail!(
            "Python test discovery failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let mut tests = Tests::default();
    for name in std::str::from_utf8(&output.stdout)?.lines() {
        tests
            .matches
            .entry(name.to_owned())
            .or_default()
            .push(false);
    }
    Ok(tests)
}

fn declarations(path: &str, source: &str) -> Result<Tests> {
    let mut tests = Tests::default();
    let file = syn::parse_file(source)?;
    tests.visit_file(&file);
    if path == TIER1 {
        for item in &file.items {
            let syn::Item::Macro(item) = item else {
                continue;
            };
            if !item.mac.path.is_ident("golden_trace_tests") {
                continue;
            }
            for test in item.mac.parse_body_with(trace_tests)? {
                tests
                    .matches
                    .entry(test.to_string())
                    .or_default()
                    .push(true);
            }
        }
    }
    Ok(tests)
}

fn test_evidence(tests: &Tests, name: &str) -> Result<bool> {
    match tests
        .matches
        .get(name)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        [ignored] => Ok(*ignored),
        [] => bail!("named test is absent: {name}"),
        _ => bail!("named test is ambiguous: {name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_ledger_evidence_names_retained_rust_tests() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let behaviors = inventory(&root).unwrap();
        assert!(!behaviors.as_array().unwrap().is_empty());
    }

    fn evidence(path: &str, source: &str, name: &str) -> Result<bool> {
        test_evidence(&declarations(path, source)?, name)
    }

    #[test]
    fn evidence_requires_a_test_declaration() {
        let source = r##"
            // #[test] fn missing() {}
            fn ordinary() { let _ = "#[test] fn missing() {}"; }
            #[cfg(test)] mod tests {
                #[test] fn scenario() {}
                #[tokio::test] #[ignore = "private standalone"] async fn durable() {}
            }
        "##;
        assert!(evidence("tests.rs", source, "missing").is_err());
        assert!(evidence("tests.rs", source, "ordinary").is_err());
        assert!(!evidence("tests.rs", source, "scenario").unwrap());
        assert!(evidence("tests.rs", source, "durable").unwrap());
    }

    #[test]
    fn trace_evidence_requires_a_tier1_declaration() {
        let source = r#"golden_trace_tests! {
            fn first() = run("other");
            fn second() = run_with(|_, _| Ok(()));
        }"#;
        assert!(evidence(TIER1, source, "second").unwrap());
        assert!(evidence(TIER1, source, "other").is_err());
        assert!(evidence("other.rs", source, "first").is_err());
        let duplicate = format!("{source} #[test] fn first() {{}}");
        assert!(evidence(TIER1, &duplicate, "first").is_err());
    }

    #[test]
    fn evidence_refuses_ambiguous_test_names() {
        let source = "mod a { #[test] fn same() {} } mod b { #[test] fn same() {} }";
        assert!(evidence("tests.rs", source, "same").is_err());
    }

    #[test]
    fn behavior_links_respect_opcode_direction() {
        let behaviors = json!([
            {"id": "request", "requests": ["0x0040"], "replies": []},
            {"id": "reply", "requests": [], "replies": ["0x0040"]}
        ]);
        assert_eq!(
            matching_behaviors(
                &json!({"direction": "module_to_client", "opcode": "0x0040"}),
                &behaviors
            ),
            json!(["reply"])
        );
        assert_eq!(
            matching_behaviors(
                &json!({"direction": "client_to_module", "opcode": "0xFFFF"}),
                &behaviors
            ),
            json!([])
        );
    }
}
