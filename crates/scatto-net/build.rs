use std::collections::BTreeMap;
use std::env;
use std::fs::{File, write};
use std::io::{BufWriter, Write};
use std::path::PathBuf;

const PREFIX: u8 = 0;
const SUFFIX: u8 = 1;
const EXCEPTION: u8 = 2;

#[derive(Default)]
struct Branch {
    flag: u8,
    children: BTreeMap<String, Branch>,
}

impl Branch {
    fn insert(&mut self, rule: &str) {
        let (name, flag) = if let Some(name) = rule.strip_prefix('!') {
            assert!(
                name.contains('.'),
                "exception at the root of the suffix list"
            );
            (name, EXCEPTION)
        } else {
            (rule, SUFFIX)
        };
        let mut branch = self;
        for label in name.rsplit('.') {
            assert!(!label.is_empty(), "empty public suffix label");
            branch = branch.children.entry(label.to_owned()).or_default();
        }
        branch.flag = flag;
    }
}

#[derive(Default)]
struct Packed {
    nodes: Vec<(u16, u16, u8)>,
    edges: Vec<(u32, u16, u16)>,
    labels: Vec<u8>,
}

impl Packed {
    fn push(&mut self, branch: Branch) -> u16 {
        let id = u16::try_from(self.nodes.len()).expect("public suffix node index");
        let first = self.edges.len();
        let count = branch.children.len();
        self.nodes.push((
            u16::try_from(first).expect("public suffix edge index"),
            u16::try_from(count).expect("public suffix edge count"),
            branch.flag,
        ));
        // Reserve a node's sorted edge range before packing the subtrees.
        self.edges.resize(first + count, (0, 0, 0));
        for (index, (label, child)) in branch.children.into_iter().enumerate() {
            let start = u32::try_from(self.labels.len()).expect("public suffix label offset");
            let len = u16::try_from(label.len()).expect("public suffix label length");
            self.labels.extend_from_slice(label.as_bytes());
            let child = self.push(child);
            self.edges[first + index] = (start, len, child);
        }
        id
    }
}

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=data/public_suffix_list.dat");
    let mut list = Branch::default();
    let mut rules = false;
    // Both sections are needed. Normalize labels with the same IDNA
    // dependency as the pinned publicsuffix implementation.
    for line in include_str!("data/public_suffix_list.dat").lines() {
        if line.contains("BEGIN ICANN DOMAINS") || line.contains("BEGIN PRIVATE DOMAINS") {
            rules = true;
        } else if rules
            && !line.starts_with("//")
            && let Some(rule) = line.split_whitespace().next()
        {
            list.insert(rule);
            let ascii = idna::domain_to_ascii(rule).expect("invalid IDNA public suffix rule");
            if ascii != rule {
                list.insert(&ascii);
            }
        }
    }
    assert_eq!(list.flag, PREFIX);
    assert!(!list.children.is_empty(), "empty public suffix list");
    let mut packed = Packed::default();
    packed.push(list);

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    write(out.join("suffix-labels.bin"), packed.labels)?;
    let mut code = BufWriter::new(File::create(out.join("suffix-table.rs"))?);
    writeln!(code, "const NODES: &[(u16, u16, u8)] = &[")?;
    for (first, count, flag) in packed.nodes {
        writeln!(code, "    ({first}, {count}, {flag}),")?;
    }
    writeln!(code, "];\nconst EDGES: &[(u32, u16, u16)] = &[")?;
    for (offset, length, child) in packed.edges {
        writeln!(code, "    ({offset}, {length}, {child}),")?;
    }
    writeln!(code, "];")?;
    code.flush()
}
