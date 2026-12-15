//! Compile against the census wire-client. Parsing also runs Scenario::validate.
fn main() {
    let mut checked = 0;
    for path in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&path).unwrap();
        let case = wire_client::scenario::Scenario::parse(&text)
            .unwrap_or_else(|error| panic!("{path}: {error:#}"));
        assert_eq!(case.schema_version, 3);
        assert!(path.ends_with(&format!("{}.toml", case.id)));
        checked += 1;
    }
    assert!(checked > 0);
    println!("Validated {checked} standalone scenarios");
}
