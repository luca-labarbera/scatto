use std::collections::BTreeSet;
use std::path::Path;

use scatto_abi::ALL_RUNTIME_SYMBOLS;

fn runtime_symbols(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).expect("read P-ticket document");
    text.lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|line| line.split('`'))
        .filter(|token| {
            token.starts_with("scatto_rt_")
                && token
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
        .map(str::to_owned)
        .collect()
}

fn source_abi_version(text: &str) -> Option<&str> {
    text.lines()
        .find(|line| line.starts_with("pub const ABI_VERSION"))
        .and_then(|line| line.split('"').nth(1))
}

fn documented_abi_version(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).expect("read ABI document");
    let marker = "runtime ABI `";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find('`')?;
    Some(rest[..end].to_owned())
}

#[test]
fn p7_classification_covers_the_complete_native_inventory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let inventory = runtime_symbols(&root.join("docs/22-native-adapter-inventory.md"));
    let classified =
        runtime_symbols(&root.join("docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md"));

    assert_eq!(
        inventory.len(),
        ALL_RUNTIME_SYMBOLS.len(),
        "native inventory count changed"
    );
    assert_eq!(
        classified.len(),
        ALL_RUNTIME_SYMBOLS.len(),
        "P7 classification count changed"
    );

    let inventory_unique = inventory.iter().cloned().collect::<BTreeSet<_>>();
    let classified_unique = classified.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(
        inventory_unique, classified_unique,
        "P7 classification and native inventory disagree"
    );
}

#[test]
fn p7_documents_match_the_compiled_abi_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let abi_source = std::fs::read_to_string(root.join("crates/scatto-abi/src/lib.rs"))
        .expect("read ABI source");
    let compiled = source_abi_version(&abi_source).expect("ABI_VERSION declaration");
    let inventory = documented_abi_version(&root.join("docs/22-native-adapter-inventory.md"))
        .expect("inventory ABI version");
    let classification = documented_abi_version(
        &root.join("docs/implementation/multicore/P7-ADAPTER-CLASSIFICATION.md"),
    )
    .expect("classification ABI version");

    assert_eq!(inventory, compiled, "inventory ABI version is stale");
    assert_eq!(
        classification, compiled,
        "classification ABI version is stale"
    );
}

#[test]
fn p1_ledger_does_not_disclaim_the_implemented_task_timeout_surface() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let ledger = std::fs::read_to_string(root.join("docs/implementation/multicore/STATUS.md"))
        .expect("read multicore status ledger");
    let plan =
        std::fs::read_to_string(root.join("docs/implementation/multicore/INTEGRATION-PLAN.md"))
            .expect("read multicore integration plan");

    for (name, text) in [
        ("docs/implementation/multicore/STATUS.md", ledger),
        ("docs/implementation/multicore/INTEGRATION-PLAN.md", plan),
    ] {
        assert!(
            !text.contains("public timeout admission"),
            "{name} still reports the implemented std.task.timeout surface as missing"
        );
        assert!(
            !text.contains("public scope/timeout APIs"),
            "{name} still groups the implemented timeout surface with arbitrary scopes"
        );
    }
}
