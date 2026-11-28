use std::collections::BTreeSet;
use std::path::Path;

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

#[test]
fn p7_classification_covers_the_complete_native_inventory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let inventory = runtime_symbols(&root.join("docs/22-native-adapter-inventory.md"));
    let classified = runtime_symbols(&root.join("P7-ADAPTER-CLASSIFICATION.md"));

    assert_eq!(inventory.len(), 54, "native inventory count changed");
    assert_eq!(classified.len(), 54, "P7 classification count changed");

    let inventory_unique = inventory.iter().cloned().collect::<BTreeSet<_>>();
    let classified_unique = classified.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(
        inventory_unique, classified_unique,
        "P7 classification and native inventory disagree"
    );
}
