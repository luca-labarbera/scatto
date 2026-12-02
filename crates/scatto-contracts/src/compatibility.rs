//! Directional comparison of old client behavior against a new service contract.
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::{Base, Constraints, Operation, Security, Service, Shape, Wire};
use crate::validation::{Segment, parse_path};
use crate::{Contract, contract_hash};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Compatibility {
    BackwardCompatible,
    ReviewRequired,
    Breaking,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    pub operation_id: String,
    pub pointer: String,
    pub category: Compatibility,
    pub reason: &'static str,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Diff {
    pub schema_version: u32,
    pub old_hash: String,
    pub new_hash: String,
    pub changes: Vec<Change>,
}

impl Diff {
    pub fn passes_strict(&self) -> bool {
        self.changes
            .iter()
            .all(|c| c.category == Compatibility::BackwardCompatible)
    }
}

/// Pointers into the canonical contract. Removal pointers address the old
/// contract. Additions and modifications address the new contract.
pub fn diff(old: &Contract, new: &Contract) -> Diff {
    let mut report = Diff {
        schema_version: 1,
        old_hash: contract_hash(old),
        new_hash: contract_hash(new),
        changes: Vec::new(),
    };
    if report.old_hash == report.new_hash {
        return report;
    }
    let mut comparer = Comparer::new(&old.service, &new.service);
    let old_ops = operation_index(&old.service);
    let new_ops = operation_index(&new.service);
    for (id, (index, op)) in &old_ops {
        if let Some((new_index, new_op)) = new_ops.get(id) {
            compare_operation(
                &mut report,
                &mut comparer,
                (*index, op),
                (*new_index, new_op),
            );
        } else {
            report.add(
                id,
                format!("/operations/{index}"),
                Compatibility::Breaking,
                "operation removed",
            );
        }
    }
    for (id, (index, op)) in &new_ops {
        if let Some((_, previous)) = old_ops.get(id) {
            if (previous.method != op.method || previous.path != op.path)
                && old_ops.iter().any(|(other_id, (_, other))| {
                    other_id != id
                        && new_ops.get(other_id).is_some_and(|(_, retained)| {
                            retained.method == other.method && retained.path == other.path
                        })
                        && newly_shadows(op, previous, other)
                })
            {
                report.add(
                    id,
                    format!("/operations/{index}/path"),
                    Compatibility::ReviewRequired,
                    "moved route can take priority over an existing operation",
                );
            }
        } else {
            let steals = old_ops.values().any(|(_, old)| shadows(op, old));
            let (category, reason) = if steals {
                (
                    Compatibility::ReviewRequired,
                    "new route can take priority over an existing operation",
                )
            } else {
                (Compatibility::BackwardCompatible, "operation added")
            };
            report.add(id, format!("/operations/{index}"), category, reason);
        }
    }
    report.changes.sort_unstable_by(|a, b| {
        (&a.operation_id, &a.pointer, a.category, a.reason).cmp(&(
            &b.operation_id,
            &b.pointer,
            b.category,
            b.reason,
        ))
    });
    report
}

impl Diff {
    fn add(&mut self, id: &str, pointer: String, category: Compatibility, reason: &'static str) {
        self.changes.push(Change {
            operation_id: id.to_owned(),
            pointer,
            category,
            reason,
        });
    }

    #[inline(never)]
    fn wire(&mut self, id: &str, pointer: String, comparison: Comparison, direction: Direction) {
        let (category, reason) = match (comparison, direction) {
            (Comparison::Equal, _) => return,
            (Comparison::Compatible, Direction::Request) => (
                Compatibility::BackwardCompatible,
                "request accepts the old wire values",
            ),
            (Comparison::Compatible, Direction::Response) => (
                Compatibility::BackwardCompatible,
                "new response values are accepted by the old decoder",
            ),
            (Comparison::Review, _) => (
                Compatibility::ReviewRequired,
                "wire compatibility could not be established",
            ),
            (Comparison::Breaking, Direction::Request) => (
                Compatibility::Breaking,
                "request can reject previously valid wire values",
            ),
            (Comparison::Breaking, Direction::Response) => (
                Compatibility::Breaking,
                "response can violate the old client's decoder contract",
            ),
        };
        self.add(id, pointer, category, reason);
    }
}

fn operation_index(service: &Service) -> BTreeMap<&str, (usize, &Operation)> {
    service
        .operations
        .iter()
        .enumerate()
        .map(|(i, op)| (op.id.as_str(), (i, op)))
        .collect()
}

fn shadows(new: &Operation, old: &Operation) -> bool {
    if new.method != old.method {
        return false;
    }
    let a = parse_path(&new.path).expect("validated route");
    let b = parse_path(&old.path).expect("validated route");
    let priority = |segments: &[Segment<'_>]| {
        segments
            .iter()
            .filter(|s| matches!(s, Segment::Literal(_)))
            .count()
    };
    a.len() == b.len() && priority(&a) > priority(&b)
        && a.iter().zip(&b).all(|(left, right)| !matches!((left, right), (Segment::Literal(x), Segment::Literal(y)) if x != y))
}

fn newly_shadows(new: &Operation, previous: &Operation, other: &Operation) -> bool {
    if !shadows(new, other) {
        return false;
    }
    if !shadows(previous, other) {
        return true;
    }
    // The old route already won on the whole intersection if all its
    // literals are forced by either of the two intersecting templates.
    let previous = parse_path(&previous.path).expect("validated route");
    let new = parse_path(&new.path).expect("validated route");
    let other = parse_path(&other.path).expect("validated route");
    previous
        .iter()
        .zip(new.iter().zip(&other))
        .any(|(before, (after, victim))| match before {
            Segment::Parameter(_) => false,
            Segment::Literal(literal) => {
                !matches!(after, Segment::Literal(value) if value == literal)
                    && !matches!(victim, Segment::Literal(value) if value == literal)
            }
        })
}

fn compare_operation<'a>(
    report: &mut Diff,
    comparer: &mut Comparer<'a>,
    (old_index, old): (usize, &'a Operation),
    (new_index, new): (usize, &'a Operation),
) {
    use Compatibility::{BackwardCompatible, Breaking, ReviewRequired};
    use Direction::{Request, Response};
    let id = &new.id;
    let prefix = format!("/operations/{new_index}");
    let old_prefix = format!("/operations/{old_index}");
    if old.method != new.method {
        report.add(
            id,
            format!("{prefix}/method"),
            Breaking,
            "HTTP method changed",
        );
    }
    if old.path != new.path {
        report.add(
            id,
            format!("{prefix}/path"),
            Breaking,
            "route template changed",
        );
    }
    match (&old.security, &new.security) {
        (Security::Public, Security::Bearer) => report.add(
            id,
            format!("{prefix}/security"),
            Breaking,
            "bearer credentials are newly required",
        ),
        (Security::Bearer, Security::Public) => report.add(
            id,
            format!("{prefix}/security"),
            ReviewRequired,
            "operation no longer declares bearer authentication",
        ),
        _ => {}
    }
    for (i, param) in new.parameters.iter().enumerate() {
        let pointer = format!("{prefix}/parameters/{i}");
        let previous = old
            .parameters
            .iter()
            .find(|p| p.name == param.name && p.location == param.location);
        match previous {
            Some(previous) => {
                if previous.required != param.required {
                    let (category, reason) = if param.required {
                        (Breaking, "existing parameter became required")
                    } else {
                        (BackwardCompatible, "existing parameter became optional")
                    };
                    report.add(id, format!("{pointer}/required"), category, reason);
                }
                report.wire(
                    id,
                    format!("{pointer}/type"),
                    comparer.wire(&previous.ty, &param.ty, Request),
                    Request,
                );
            }
            None => {
                let (category, reason) = if param.required {
                    (Breaking, "required parameter added")
                } else {
                    (BackwardCompatible, "optional parameter added")
                };
                report.add(id, pointer, category, reason);
            }
        }
    }
    for (i, param) in old.parameters.iter().enumerate() {
        if !new
            .parameters
            .iter()
            .any(|p| p.name == param.name && p.location == param.location)
        {
            report.add(
                id,
                format!("{old_prefix}/parameters/{i}"),
                ReviewRequired,
                "server handling of the removed parameter is unspecified",
            );
        }
    }
    match (&old.body, &new.body) {
        (Some(old), Some(new)) => report.wire(
            id,
            format!("{prefix}/body"),
            comparer.wire(old, new, Request),
            Request,
        ),
        (None, None) => {}
        _ => report.add(
            id,
            format!("{prefix}/body"),
            Breaking,
            "request body presence changed",
        ),
    }
    for (i, response) in old.responses.iter().enumerate() {
        if !new.responses.iter().any(|r| r.status == response.status) {
            report.add(
                id,
                format!("{old_prefix}/responses/{i}"),
                Breaking,
                "declared response status removed",
            );
        }
    }
    for (i, response) in new.responses.iter().enumerate() {
        let pointer = format!("{prefix}/responses/{i}");
        let previous = old.responses.iter().find(|r| r.status == response.status);
        match previous.map(|r| &r.body) {
            None => report.add(
                id,
                pointer,
                Breaking,
                "old clients treat the new status as unexpected",
            ),
            Some(previous) => match (previous, &response.body) {
                (Some(old), Some(new)) => report.wire(
                    id,
                    format!("{pointer}/body"),
                    comparer.wire(old, new, Response),
                    Response,
                ),
                (None, None) => {}
                _ => report.add(
                    id,
                    format!("{pointer}/body"),
                    Breaking,
                    "response body presence changed",
                ),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Direction {
    Request,
    Response,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Comparison {
    Equal,
    Compatible,
    Review,
    Breaking,
}

struct Comparer<'a> {
    old: BTreeMap<&'a str, &'a Shape>,
    new: BTreeMap<&'a str, &'a Shape>,
    known: BTreeMap<(&'a str, &'a str, Direction), Comparison>,
}

impl<'a> Comparer<'a> {
    fn new(old: &'a Service, new: &'a Service) -> Self {
        let index = |service: &'a Service| {
            service
                .types
                .iter()
                .map(|t| (t.name.as_str(), &t.shape))
                .collect()
        };
        Self {
            old: index(old),
            new: index(new),
            known: BTreeMap::new(),
        }
    }

    fn wire(&mut self, old: &'a Wire, new: &'a Wire, direction: Direction) -> Comparison {
        use Comparison::{Breaking, Compatible, Equal, Review};
        use Wire::{Array, Map, Option, Ref};
        match (old, new) {
            (Array { item: a }, Array { item: b })
            | (Map { item: a }, Map { item: b })
            | (Option { item: a }, Option { item: b }) => self.wire(a, b, direction),
            (Option { item }, _) => match direction {
                Direction::Request => Breaking,
                Direction::Response => Compatible.max(self.wire(item, new, direction)),
            },
            (_, Option { item }) => match direction {
                Direction::Request => Compatible.max(self.wire(old, item, direction)),
                Direction::Response => Breaking,
            },
            (Ref { name: a }, Ref { name: b }) => {
                let key = (a.as_str(), b.as_str(), direction);
                if let Some(comparison) = self.known.get(&key) {
                    return *comparison;
                }
                let comparison = self.named(self.old[a.as_str()], self.new[b.as_str()], direction);
                self.known.insert(key, comparison);
                comparison
            }
            _ => {
                let left = Limits::from_wire(old, &self.old);
                let right = Limits::from_wire(new, &self.new);
                match (left, right) {
                    (Some(a), Some(b)) => a.compare(b, direction),
                    _ if std::mem::discriminant(old) == std::mem::discriminant(new) => Equal,
                    (Some(_), None) | (None, Some(_)) => Breaking,
                    _ => Review,
                }
            }
        }
    }

    fn named(&mut self, old: &'a Shape, new: &'a Shape, direction: Direction) -> Comparison {
        use Comparison::{Breaking, Compatible, Equal, Review};
        match (old, new) {
            (
                Shape::Scalar {
                    base: a,
                    constraints: ac,
                },
                Shape::Scalar {
                    base: b,
                    constraints: bc,
                },
            ) => Limits::from_scalar(*a, ac).compare(Limits::from_scalar(*b, bc), direction),
            (Shape::Record { fields: a }, Shape::Record { fields: b }) => {
                let left: BTreeMap<_, _> = a.iter().map(|field| (&field.name, &field.ty)).collect();
                let right: BTreeMap<_, _> =
                    b.iter().map(|field| (&field.name, &field.ty)).collect();
                let names: BTreeSet<_> = left.keys().chain(right.keys()).collect();
                names
                    .into_iter()
                    .map(|name| match (left.get(name), right.get(name)) {
                        (Some(a), Some(b)) => self.wire(a, b, direction),
                        (None, Some(_)) if direction == Direction::Response => Compatible,
                        _ => Breaking,
                    })
                    .max()
                    .unwrap_or(Equal)
            }
            (Shape::Enum { variants: a }, Shape::Enum { variants: b }) => {
                let left: BTreeMap<_, _> = a
                    .iter()
                    .map(|variant| (&variant.tag, &variant.value))
                    .collect();
                let right: BTreeMap<_, _> = b
                    .iter()
                    .map(|variant| (&variant.tag, &variant.value))
                    .collect();
                let tags: BTreeSet<_> = left.keys().chain(right.keys()).collect();
                tags.into_iter()
                    .map(|tag| match (left.get(tag), right.get(tag)) {
                        (Some(Some(a)), Some(Some(b))) => self.wire(a, b, direction),
                        (Some(None), Some(None)) => Equal,
                        (None, Some(_)) if direction == Direction::Request => Compatible,
                        (Some(_), None) if direction == Direction::Response => Compatible,
                        _ => Breaking,
                    })
                    .max()
                    .unwrap_or(Equal)
            }
            (Shape::Scalar { .. }, _) | (_, Shape::Scalar { .. }) => Breaking,
            _ => Review,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Limits {
    Bool,
    Bytes,
    String(usize, usize),
    I32(i64, i64),
    I64(i64, i64),
    F64,
}

impl Limits {
    fn from_wire(wire: &Wire, named: &BTreeMap<&str, &Shape>) -> Option<Self> {
        match wire {
            Wire::Bool => Some(Self::Bool),
            Wire::Bytes => Some(Self::Bytes),
            Wire::String => Some(Self::String(0, usize::MAX)),
            Wire::I32 => Some(Self::I32(i64::from(i32::MIN), i64::from(i32::MAX))),
            Wire::I64 => Some(Self::I64(i64::MIN, i64::MAX)),
            Wire::F64 => Some(Self::F64),
            Wire::Ref { name } => match named[name.as_str()] {
                Shape::Scalar { base, constraints } => Some(Self::from_scalar(*base, constraints)),
                _ => None,
            },
            _ => None,
        }
    }

    fn from_scalar(base: Base, bounds: &Constraints) -> Self {
        let integer = |bound: &Option<String>, fallback| {
            bound
                .as_ref()
                .map_or(fallback, |bound| bound.parse().expect("validated range"))
        };
        match base {
            Base::String => Self::String(
                bounds.min_utf8_bytes.unwrap_or(0),
                bounds.max_utf8_bytes.unwrap_or(usize::MAX),
            ),
            Base::I32 => Self::I32(
                integer(&bounds.min_int, i64::from(i32::MIN)),
                integer(&bounds.max_int, i64::from(i32::MAX)),
            ),
            Base::I64 => Self::I64(
                integer(&bounds.min_int, i64::MIN),
                integer(&bounds.max_int, i64::MAX),
            ),
        }
    }

    fn compare(self, other: Self, direction: Direction) -> Comparison {
        if self == other {
            return Comparison::Equal;
        }
        let (sent, accepted) = match direction {
            Direction::Request => (self, other),
            Direction::Response => (other, self),
        };
        let subset = match (sent, accepted) {
            (Self::I32(a, b), Self::I32(c, d)) | (Self::I64(a, b), Self::I64(c, d)) => {
                a >= c && b <= d
            }
            (Self::String(a, b), Self::String(c, d)) => a >= c && b <= d,
            (Self::I32(_, _), Self::F64) => true,
            _ => false,
        };
        if subset {
            Comparison::Compatible
        } else {
            Comparison::Breaking
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Method;

    #[test]
    fn additive_report_is_well_formed_in_crate_context() {
        const EXAMPLE: &str =
            include_str!("../../../docs/backend-production-track/contracts/example.service.json");
        let old_json: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        let mut new_json = old_json.clone();
        new_json["operations"][0]["parameters"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "name": "q", "location": "query", "required": false,
                "type": {"kind": "string"}
            }));
        new_json["types"][1]["fields"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "name": "futureField", "type": {"kind": "bool"}
            }));
        let old = crate::parse_and_validate(&serde_json::to_vec(&old_json).unwrap()).unwrap();
        let new = crate::parse_and_validate(&serde_json::to_vec(&new_json).unwrap()).unwrap();
        let report = diff(&old, &new);
        assert_eq!(report.changes.len(), 4);
        assert!(report.passes_strict());
    }

    fn operation(path: &str) -> Operation {
        Operation {
            id: "operation".to_owned(),
            method: Method::Get,
            path: path.to_owned(),
            security: Security::Public,
            parameters: Vec::new(),
            body: None,
            responses: Vec::new(),
        }
    }

    #[test]
    fn equal_wire_results_are_not_reported() {
        let mut report = Diff {
            schema_version: 1,
            old_hash: String::new(),
            new_hash: String::new(),
            changes: Vec::new(),
        };
        report.wire(
            "operation",
            "/operation/response".to_owned(),
            Comparison::Equal,
            Direction::Response,
        );
        assert!(report.changes.is_empty());
    }

    fn matches_route(pattern: &str, request: &str) -> bool {
        let pattern = parse_path(pattern).unwrap();
        let request = parse_path(request).unwrap();
        pattern.len() == request.len()
            && pattern
                .iter()
                .zip(&request)
                .all(|(part, actual)| match (part, actual) {
                    (Segment::Parameter(_), _) => true,
                    (Segment::Literal(a), Segment::Literal(b)) => a == b,
                    _ => false,
                })
    }

    #[test]
    fn route_shadowing_matches_exhaustive_small_route_space() {
        let mut paths = Vec::new();
        for first in ["a", "b", "{x}"] {
            for second in ["a", "b", "{y}"] {
                paths.push(format!("/{first}/{second}"));
            }
        }
        let requests = [
            "/a/a", "/a/b", "/a/c", "/b/a", "/b/b", "/b/c", "/c/a", "/c/b", "/c/c",
        ];
        for previous in &paths {
            for new in &paths {
                for other in &paths {
                    let moved = operation(new);
                    let before = operation(previous);
                    let victim = operation(other);
                    if !shadows(&moved, &victim) {
                        continue;
                    }
                    let expected = requests.iter().any(|request| {
                        matches_route(new, request)
                            && matches_route(other, request)
                            && !(shadows(&before, &victim) && matches_route(previous, request))
                    });
                    assert_eq!(
                        newly_shadows(&moved, &before, &victim),
                        expected,
                        "previous={previous}, new={new}, other={other}"
                    );
                }
            }
        }
    }
}
