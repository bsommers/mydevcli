//! 02-TC-04
use mcli_contracts::{parse, read_limited, Kind, MAX_DOCUMENT_BYTES};

fn rejected(bytes: &[u8], expect: &str) {
    let faults = parse(Kind::Pack, bytes).expect_err(expect);
    assert!(format!("{faults:?}").contains(expect), "{faults:?}");
}

#[test]
fn oversize_document_is_refused_without_reading_it_all() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.json");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(100 * 1024 * 1024)
        .unwrap();
    let e = read_limited(&path).expect_err("too big");
    assert!(e.message.contains("limit"), "{e:?}");
    rejected(&vec![b' '; MAX_DOCUMENT_BYTES + 1], "limit");
}

#[test]
fn deep_nesting_is_refused() {
    let mut json = "[".repeat(1_000_000);
    json.push_str(&"]".repeat(1_000_000));
    rejected(json.as_bytes(), "depth");
    // YAML flow and block nesting.
    rejected(format!("a: {}", "[".repeat(4_000_000)).as_bytes(), "depth");
    rejected(format!("{}x", "- ".repeat(1_000_000)).as_bytes(), "depth");
    let block: String = (0..2_000)
        .map(|i| format!("{}a:\n", " ".repeat(i)))
        .collect();
    rejected(block.as_bytes(), "depth");
}

#[test]
fn alias_expansion_is_bounded() {
    let mut y = String::from("a0: &a0 [x,x,x,x,x,x,x,x,x,x]\n");
    for i in 1..12 {
        let refs = vec![format!("*a{}", i - 1); 10].join(",");
        y.push_str(&format!("a{i}: &a{i} [{refs}]\n"));
    }
    rejected(y.as_bytes(), "");
}
