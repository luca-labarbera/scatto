use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Base, Constraints, Location, Method, Service, Shape, Wire};
use crate::{Diagnostic, MAX_DEPTH};

pub(crate) fn validate(service: &Service) -> Result<(), Vec<Diagnostic>> {
    let mut diagnostics = Vec::new();
    if semver::Version::parse(&service.version).is_err() {
        diagnostics.push(Diagnostic::new("/version", "BE0105", "invalid SemVer"));
    }

    let mut names = BTreeMap::new();
    let mut edges = Vec::new();
    for (index, named) in service.types.iter().enumerate() {
        let path = format!("/types/{index}");
        insert(
            &mut names,
            &named.name,
            index,
            format!("{path}/name"),
            &mut diagnostics,
        );
        let mut local = BTreeSet::new();
        let members: Vec<_> = match &named.shape {
            Shape::Record { fields } => fields
                .iter()
                .enumerate()
                .map(|(i, field)| {
                    unique(
                        &mut local,
                        &field.name,
                        format!("{path}/fields/{i}/name"),
                        &mut diagnostics,
                    );
                    (&field.ty, format!("{path}/fields/{i}/type"))
                })
                .collect(),
            Shape::Enum { variants } => variants
                .iter()
                .enumerate()
                .filter_map(|(i, variant)| {
                    unique(
                        &mut local,
                        &variant.tag,
                        format!("{path}/variants/{i}/tag"),
                        &mut diagnostics,
                    );
                    variant
                        .value
                        .as_ref()
                        .map(|ty| (ty, format!("{path}/variants/{i}/value")))
                })
                .collect(),
            Shape::Scalar { base, constraints } => {
                check_constraints(*base, constraints, &path, &mut diagnostics);
                Vec::new()
            }
        };
        edges.push(members);
    }

    let mut complete = vec![None; service.types.len()];
    let mut visiting = vec![false; service.types.len()];
    let mut graph = Graph {
        edges,
        names,
        complete: &mut complete,
        visiting: &mut visiting,
    };
    for i in 0..service.types.len() {
        graph.named_depth(i, &format!("/types/{i}"), 0, &mut diagnostics);
    }

    let mut operation_ids = BTreeSet::new();
    let mut routes: Vec<(Method, Vec<Segment<'_>>)> = Vec::new();
    for (i, op) in service.operations.iter().enumerate() {
        let path = format!("/operations/{i}");
        unique(
            &mut operation_ids,
            &op.id,
            format!("{path}/id"),
            &mut diagnostics,
        );
        let segments = parse_path(&op.path);
        let mut placeholders = BTreeSet::new();
        match segments {
            Some(segments) => {
                for segment in &segments {
                    if let Segment::Parameter(name) = segment {
                        unique(
                            &mut placeholders,
                            *name,
                            format!("{path}/path"),
                            &mut diagnostics,
                        );
                    }
                }
                if routes
                    .iter()
                    .any(|(method, earlier)| *method == op.method && ambiguous(earlier, &segments))
                {
                    diagnostics.push(Diagnostic::new(
                        format!("{path}/path"),
                        "BE0110",
                        "overlapping routes with equal static priority",
                    ));
                }
                routes.push((op.method, segments));
            }
            None => diagnostics.push(Diagnostic::new(
                format!("{path}/path"),
                "BE0110",
                "invalid path template",
            )),
        }

        let mut parameters = BTreeSet::new();
        for (j, param) in op.parameters.iter().enumerate() {
            let ptr = format!("{path}/parameters/{j}");
            unique(
                &mut parameters,
                (param.location, param.name.as_str()),
                format!("{ptr}/name"),
                &mut diagnostics,
            );
            if param.location == Location::Path
                && (!param.required || !placeholders.remove(param.name.as_str()))
            {
                diagnostics.push(Diagnostic::new(
                    &ptr,
                    "BE0111",
                    "path parameter must match a required placeholder",
                ));
            }
            if let Wire::Ref { name } = &param.ty {
                match graph.names.get(name.as_str()) {
                    Some(index) if matches!(service.types[*index].shape, Shape::Scalar { .. }) => {}
                    _ => diagnostics.push(Diagnostic::new(
                        format!("{ptr}/type/name"),
                        "BE0111",
                        "parameter must reference a declared scalar",
                    )),
                }
            }
        }
        if !placeholders.is_empty() {
            diagnostics.push(Diagnostic::new(
                format!("{path}/parameters"),
                "BE0111",
                "missing path parameter declaration",
            ));
        }
        if let Some(body) = &op.body {
            if op.method == Method::Get {
                diagnostics.push(Diagnostic::new(
                    format!("{path}/body"),
                    "BE0112",
                    "GET does not accept a body",
                ));
            }
            graph.wire_depth(body, &format!("{path}/body"), 0, &mut diagnostics);
        }
        let mut statuses = BTreeSet::new();
        for (j, response) in op.responses.iter().enumerate() {
            let ptr = format!("{path}/responses/{j}");
            unique(
                &mut statuses,
                response.status,
                format!("{ptr}/status"),
                &mut diagnostics,
            );
            if let Some(body) = &response.body {
                if matches!(response.status, 204 | 304) {
                    diagnostics.push(Diagnostic::new(
                        format!("{ptr}/body"),
                        "BE0112",
                        "this status does not accept a body",
                    ));
                }
                graph.wire_depth(body, &format!("{ptr}/body"), 0, &mut diagnostics);
            }
        }
        if !statuses.iter().any(|status| (200..=299).contains(status)) {
            diagnostics.push(Diagnostic::new(
                format!("{path}/responses"),
                "BE0112",
                "at least one success status is required",
            ));
        }
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        diagnostics.sort();
        diagnostics.dedup();
        Err(diagnostics)
    }
}

fn unique<T: Ord>(
    set: &mut BTreeSet<T>,
    key: T,
    pointer: String,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !set.insert(key) {
        diagnostics.push(Diagnostic::new(pointer, "BE0106", "duplicate declaration"));
    }
}

fn insert<'a>(
    map: &mut BTreeMap<&'a str, usize>,
    key: &'a str,
    index: usize,
    pointer: String,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if map.insert(key, index).is_some() {
        diagnostics.push(Diagnostic::new(pointer, "BE0106", "duplicate declaration"));
    }
}

fn check_constraints(base: Base, c: &Constraints, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    let ptr = format!("{path}/constraints");
    let valid = match base {
        Base::String => {
            c.min_int.is_none()
                && c.max_int.is_none()
                && c.min_utf8_bytes.unwrap_or(0) <= c.max_utf8_bytes.unwrap_or(4 * 1024 * 1024)
        }
        Base::I32 | Base::I64 => {
            let (floor, ceiling) = if base == Base::I32 {
                (i64::from(i32::MIN), i64::from(i32::MAX))
            } else {
                (i64::MIN, i64::MAX)
            };
            let parse = |value: &str| {
                value
                    .parse::<i64>()
                    .ok()
                    .filter(|num| num.to_string() == value)
            };
            let min = c.min_int.as_deref().map_or(Some(floor), parse);
            let max = c.max_int.as_deref().map_or(Some(ceiling), parse);
            c.min_utf8_bytes.is_none()
                && c.max_utf8_bytes.is_none()
                && matches!((min, max), (Some(lo), Some(hi)) if floor <= lo && lo <= hi && hi <= ceiling)
        }
    };
    if !valid {
        diagnostics.push(Diagnostic::new(
            ptr,
            "BE0107",
            "invalid scalar bounds for the declared base",
        ));
    }
}

struct Graph<'a, 'b> {
    edges: Vec<Vec<(&'a Wire, String)>>,
    names: BTreeMap<&'a str, usize>,
    complete: &'b mut [Option<usize>],
    visiting: &'b mut [bool],
}

impl Graph<'_, '_> {
    fn named_depth(
        &mut self,
        index: usize,
        ptr: &str,
        nesting: usize,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> usize {
        if nesting > MAX_DEPTH {
            diagnostics.push(Diagnostic::new(
                ptr,
                "BE0109",
                "expanded type exceeds depth 32",
            ));
            return MAX_DEPTH + 1;
        }
        if self.visiting[index] {
            diagnostics.push(Diagnostic::new(ptr, "BE0109", "cyclic type reference"));
            return MAX_DEPTH + 1;
        }
        if let Some(depth) = self.complete[index] {
            return depth;
        }
        self.visiting[index] = true;
        let mut depth = 1;
        for i in 0..self.edges[index].len() {
            let (ty, path) = &self.edges[index][i];
            let path = path.clone();
            depth = depth.max(1 + self.wire_depth(ty, &path, nesting + 1, diagnostics));
        }
        self.visiting[index] = false;
        self.complete[index] = Some(depth);
        depth
    }

    fn wire_depth(
        &mut self,
        ty: &Wire,
        ptr: &str,
        nesting: usize,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> usize {
        if nesting > MAX_DEPTH {
            diagnostics.push(Diagnostic::new(
                ptr,
                "BE0109",
                "expanded type exceeds depth 32",
            ));
            return MAX_DEPTH + 1;
        }
        let depth = match ty {
            Wire::Array { item } | Wire::Map { item } | Wire::Option { item } => {
                if matches!(ty, Wire::Option { .. }) && matches!(**item, Wire::Option { .. }) {
                    diagnostics.push(Diagnostic::new(
                        ptr,
                        "BE0108",
                        "nested option has an ambiguous null representation",
                    ));
                }
                1 + self.wire_depth(item, &format!("{ptr}/item"), nesting + 1, diagnostics)
            }
            Wire::Ref { name } => match self.names.get(name.as_str()).copied() {
                Some(index) => {
                    self.named_depth(index, &format!("{ptr}/name"), nesting, diagnostics)
                }
                None => {
                    diagnostics.push(Diagnostic::new(
                        format!("{ptr}/name"),
                        "BE0108",
                        "unknown type reference",
                    ));
                    1
                }
            },
            _ => 1,
        };
        if nesting + depth - 1 > MAX_DEPTH {
            diagnostics.push(Diagnostic::new(
                ptr,
                "BE0109",
                "expanded type exceeds depth 32",
            ));
        }
        depth
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Segment<'a> {
    Literal(&'a str),
    Parameter(&'a str),
}

pub(crate) fn parse_path(path: &str) -> Option<Vec<Segment<'_>>> {
    let path = path.strip_prefix('/')?;
    if path.is_empty() {
        return Some(Vec::new());
    }
    path.split('/')
        .map(|segment| {
            if let Some(name) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                let mut chars = name.bytes();
                let first = chars.next()?;
                if name.len() <= 128
                    && (first.is_ascii_alphabetic() || first == b'_')
                    && chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    return Some(Segment::Parameter(name));
                }
                return None;
            }
            if !matches!(segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~'))
            {
                Some(Segment::Literal(segment))
            } else {
                None
            }
        })
        .collect()
}

fn ambiguous(a: &[Segment<'_>], b: &[Segment<'_>]) -> bool {
    let literals = |path: &[Segment<'_>]| {
        path.iter()
            .filter(|s| matches!(s, Segment::Literal(_)))
            .count()
    };
    a.len() == b.len() && literals(a) == literals(b)
        && a.iter().zip(b).all(|(x, y)| !matches!((x, y), (Segment::Literal(left), Segment::Literal(right)) if left != right))
}
