use scatto_build::CheckOutput;
use scatto_diagnostics::Span;
use scatto_types::{HoleBinding, HoleCandidate, HoleFunction, HoleObligation, TypedHole};
use serde_json::{Value, json};

pub(crate) const CHECK_SCHEMA_VERSION: u32 = 2;
pub(crate) const INSPECT_SCHEMA_VERSION: u32 = 1;
pub(crate) const MAX_HOLE_INVENTORY: usize = 200;
pub(crate) const MAX_SEMANTIC_BYTES: usize = 64 * 1024;
pub(crate) const MAX_SEMANTIC_ITEMS: usize = 200;

pub(crate) fn check_v2_json(output: &CheckOutput) -> Result<String, serde_json::Error> {
    let mut value = output.report().to_json_value()?;
    value["schema_version"] = json!(CHECK_SCHEMA_VERSION);
    let mut holes = output.holes().iter().collect::<Vec<_>>();
    holes.sort_by(|left, right| {
        hole_sort_key(left)
            .cmp(&hole_sort_key(right))
            .then_with(|| left.public_id.cmp(&right.public_id))
    });
    let truncated = holes.len() > MAX_HOLE_INVENTORY;
    value["holes"] = Value::Array(
        holes
            .into_iter()
            .take(MAX_HOLE_INVENTORY)
            .map(hole_summary_json)
            .collect(),
    );
    value["holes_truncated"] = Value::Bool(truncated);
    serde_json::to_string(&value)
}

pub(crate) fn inspect_hole_json(
    output: &CheckOutput,
    public_id: &str,
    expected_revision: Option<&str>,
    page: Option<&str>,
    limit: usize,
) -> Result<String, String> {
    let revision = output.revision();
    if let Some(expected) = expected_revision
        && expected != revision
    {
        return Err(format!(
            "stale revision: expected {expected}, current {revision}"
        ));
    }
    let hole = output
        .holes()
        .iter()
        .find(|hole| hole.public_id == public_id)
        .ok_or_else(|| format!("typed hole `{public_id}` was not found in revision {revision}"))?;
    let start = match page {
        Some(token) => decode_page_token(token, revision, public_id)?,
        None => 0,
    };
    if start > hole.candidates.len() {
        return Err(format!(
            "page cursor is outside the candidate inventory for `{public_id}`"
        ));
    }

    let mut page_size = limit.min(MAX_SEMANTIC_ITEMS);
    loop {
        let end = start.saturating_add(page_size).min(hole.candidates.len());
        let truncated = end < hole.candidates.len();
        let next_page = truncated.then(|| encode_page_token(revision, public_id, end));
        let value = inspect_value(
            revision,
            hole,
            &hole.candidates[start..end],
            truncated,
            next_page,
        );
        let rendered = serde_json::to_string(&value)
            .map_err(|error| format!("cannot serialize hole inspection: {error}"))?;
        if rendered.len() <= MAX_SEMANTIC_BYTES {
            return Ok(rendered);
        }
        if page_size == 0 {
            return Err(format!(
                "hole inspection for `{public_id}` exceeds the {MAX_SEMANTIC_BYTES}-byte response limit"
            ));
        }
        page_size /= 2;
    }
}

pub(crate) fn parse_limit(value: &str) -> Result<usize, String> {
    let limit = value
        .parse::<usize>()
        .map_err(|_| "limit must be a positive integer".to_owned())?;
    if (1..=MAX_SEMANTIC_ITEMS).contains(&limit) {
        Ok(limit)
    } else {
        Err(format!("limit must be between 1 and {MAX_SEMANTIC_ITEMS}"))
    }
}

fn inspect_value(
    revision: &str,
    hole: &TypedHole,
    candidates: &[HoleCandidate],
    truncated: bool,
    next_page: Option<String>,
) -> Value {
    json!({
        "schema_version": INSPECT_SCHEMA_VERSION,
        "revision": revision,
        "hole": hole_summary_json(hole),
        "function": hole.function.as_ref().map(function_json),
        "bindings": hole.bindings.iter().map(binding_json).collect::<Vec<_>>(),
        "moved_bindings": hole
            .moved_bindings
            .iter()
            .map(binding_json)
            .collect::<Vec<_>>(),
        "effects_allowed": hole.effects_allowed,
        "resource_obligations": hole
            .resource_obligations
            .iter()
            .map(obligation_json)
            .collect::<Vec<_>>(),
        "task_obligations": hole
            .task_obligations
            .iter()
            .map(obligation_json)
            .collect::<Vec<_>>(),
        "candidates": candidates.iter().map(candidate_json).collect::<Vec<_>>(),
        "analysis_complete": hole.expected_type.is_some(),
        "truncated": truncated,
        "next_page": next_page,
    })
}

fn hole_summary_json(hole: &TypedHole) -> Value {
    json!({
        "id": hole.public_id,
        "name": hole.name,
        "expected_type": hole.expected_type,
        "span": span_json(&hole.span),
        "analysis_complete": hole.expected_type.is_some(),
    })
}

fn function_json(function: &HoleFunction) -> Value {
    json!({
        "id": function.id,
        "name": function.name,
        "signature": function.signature,
        "is_async": function.is_async,
    })
}

fn binding_json(binding: &HoleBinding) -> Value {
    json!({
        "id": binding.id,
        "name": binding.name,
        "type": binding.ty,
        "span": span_json(&binding.span),
        "mutable": binding.mutable,
        "kind": binding.kind,
        "state": binding.state,
    })
}

fn obligation_json(obligation: &HoleObligation) -> Value {
    json!({
        "name": obligation.name,
        "type": obligation.ty,
        "state": obligation.state,
    })
}

fn candidate_json(candidate: &HoleCandidate) -> Value {
    json!({
        "id": candidate.id,
        "signature": candidate.signature,
        "effects": candidate.effects,
        "origin": candidate.origin,
        "consumption": candidate.consumption,
    })
}

fn span_json(span: &Span) -> Value {
    json!({
        "path": span.path(),
        "start_byte": span.start_byte(),
        "end_byte": span.end_byte(),
    })
}

fn hole_sort_key(hole: &TypedHole) -> (&str, usize, usize, &str) {
    (
        hole.span.path(),
        hole.span.start_byte(),
        hole.span.end_byte(),
        &hole.public_id,
    )
}

fn encode_page_token(revision: &str, public_id: &str, offset: usize) -> String {
    let digest = page_digest(revision, public_id, offset);
    format!("v1:{offset}:{digest}")
}

fn decode_page_token(token: &str, revision: &str, public_id: &str) -> Result<usize, String> {
    let mut parts = token.split(':');
    let (Some("v1"), Some(offset), Some(digest), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("invalid hole inspection page cursor".to_owned());
    };
    let offset = offset
        .parse::<usize>()
        .map_err(|_| "invalid hole inspection page cursor".to_owned())?;
    if digest != page_digest(revision, public_id, offset) {
        return Err("hole inspection page cursor is stale or belongs to another query".to_owned());
    }
    Ok(offset)
}

fn page_digest(revision: &str, public_id: &str, offset: usize) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"scatto-inspect-hole-page-v1\0");
    hasher.update(revision.as_bytes());
    hasher.update(&[0]);
    hasher.update(public_id.as_bytes());
    hasher.update(&[0]);
    hasher.update(offset.to_string().as_bytes());
    hasher.finalize().to_hex().to_string()
}
