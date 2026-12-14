//! 14-TC-04: no tier 1 or 2 name or IRI in anything a user or peer is shown.

use std::path::PathBuf;

use mcli_contracts::Registry;

#[test]
fn outputs_name_no_upper_tier_term() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../contracts/fixtures");
    let registry = Registry::builtin();
    let upper: Vec<_> = registry.concepts().filter(|c| c.tier <= 2).collect();
    assert!(!upper.is_empty());
    let mut seen = 0;
    for dir in ["golden", "golden/pack", "valid"] {
        for entry in std::fs::read_dir(fixtures.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            // The registry is the one place upper tiers are written down.
            let name = path.file_name().unwrap().to_str().unwrap();
            if !path.is_file() || name.starts_with("registry.") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for concept in &upper {
                // The PROV namespace itself is the record format (plan 13).
                for term in [
                    format!("\"{}\"", concept.id),
                    format!("\"{}\"", concept.iri),
                ] {
                    assert!(!text.contains(&term), "{}: {term}", path.display());
                }
            }
            for term in ["BFO", "CCO", "purl.obolibrary.org"] {
                assert!(!text.contains(term), "{}: {term}", path.display());
            }
            seen += 1;
        }
    }
    assert!(seen > 10, "{seen}");
}
