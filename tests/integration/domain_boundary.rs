//! ADR 0005: the domain crate depends only on what this list allows.

#[test]
fn domain_dependencies_stay_inside_the_allow_list() {
    let manifest = include_str!("../../src/mcli-domain/Cargo.toml");
    let allowed = ["mcli-contracts", "mcli-core", "tracing"];
    let mut in_deps = false;
    let mut seen = 0;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            // Also catches `[dependencies.x]` and target-specific tables.
            assert!(
                line == "[dependencies]"
                    || !line.ends_with("dependencies]")
                    || line == "[dev-dependencies]",
                "unexpected dependency table {line}"
            );
            assert!(!line.starts_with("[dependencies."), "{line}");
            in_deps = line == "[dependencies]";
        } else if in_deps && !line.is_empty() && !line.starts_with('#') {
            let name = line.split(['=', '.', ' ']).next().unwrap_or_default();
            assert!(
                allowed.contains(&name),
                "{name} is not allowed in mcli-domain"
            );
            seen += 1;
        }
    }
    assert!(
        seen > 0,
        "no dependencies found; the check is not reading the manifest"
    );
}
