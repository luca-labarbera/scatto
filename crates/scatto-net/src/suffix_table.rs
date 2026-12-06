use cookie_store::CookieDomain;

include!(concat!(env!("OUT_DIR"), "/suffix-table.rs"));
const LABELS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/suffix-labels.bin"));
const SUFFIX: u8 = 1;
const EXCEPTION: u8 = 2;

pub(super) fn domain_is_public_suffix(domain: &CookieDomain) -> bool {
    domain.as_cow().is_some_and(|name| is_public_suffix(&name))
}

fn child(node: u16, label: &[u8]) -> Option<u16> {
    let (first, count, _) = NODES[usize::from(node)];
    let first = usize::from(first);
    let edges = &EDGES[first..first + usize::from(count)];
    let index = edges
        .binary_search_by(|&(offset, length, _)| {
            let start = offset as usize;
            LABELS[start..start + usize::from(length)].cmp(label)
        })
        .ok()?;
    Some(edges[index].2)
}

/// This predicate only needs to know whether the full name is a known
/// suffix. An implicit wildcard for an unknown TLD never qualifies.
fn is_public_suffix(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name);
    let mut labels = name.as_bytes().rsplit(|&byte| byte == b'.');
    let Some(mut node) = labels.next().and_then(|label| child(0, label)) else {
        return false;
    };
    for label in labels {
        let Some(next) = child(node, label).or_else(|| child(node, b"*")) else {
            return false;
        };
        node = next;
        if NODES[usize::from(node)].2 == EXCEPTION {
            return false;
        }
    }
    NODES[usize::from(node)].2 == SUFFIX
}

#[cfg(test)]
pub(super) fn public_suffix_list() -> &'static publicsuffix::List {
    use std::sync::OnceLock;
    static LIST: OnceLock<publicsuffix::List> = OnceLock::new();
    LIST.get_or_init(|| {
        publicsuffix::List::from_bytes(include_bytes!("../data/public_suffix_list.dat")).unwrap()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn compare(name: &str) {
        let reference =
            CookieDomain::Suffix(name.to_owned()).is_public_suffix(public_suffix_list());
        assert_eq!(
            is_public_suffix(name),
            reference,
            "suffix policy for {name:?}"
        );
    }

    #[test]
    fn packed_rules_agree_with_the_pinned_list() {
        let mut names = BTreeSet::new();
        for line in include_str!("../data/public_suffix_list.dat").lines() {
            if line.starts_with("//") {
                continue;
            }
            let Some(rule) = line.split_whitespace().next() else {
                continue;
            };
            for rule in [rule.to_owned(), idna::domain_to_ascii(rule).unwrap()] {
                let mut name = rule.strip_prefix('!').unwrap_or(&rule);
                loop {
                    names.insert(name.to_owned());
                    let Some((_, parent)) = name.split_once('.') else {
                        break;
                    };
                    name = parent;
                }
            }
        }
        for name in names {
            compare(&name);
            compare(&format!("{name}."));
            compare(&format!("scatto-suffix-probe.{name}"));
            compare(&format!("nested.scatto-suffix-probe.{name}"));
        }
        for name in [
            "",
            ".",
            "..",
            "unknown-tld",
            "a.unknown-tld",
            "COM",
            ".ck",
            "a..ck",
        ] {
            compare(name);
        }
    }
}
