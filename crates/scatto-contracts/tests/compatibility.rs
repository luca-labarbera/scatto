use scatto_contracts::{Compatibility, Contract, diff, parse_and_validate};
use serde_json::{Value, json};

const EXAMPLE: &str =
    include_str!("../../../docs/backend-production-track/contracts/example.service.json");
const SCHEMA: &str =
    include_str!("../../../docs/backend-production-track/contracts/diff-v1.schema.json");

fn example() -> Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

fn parse(data: &Value) -> Contract {
    parse_and_validate(&serde_json::to_vec(data).unwrap()).unwrap()
}

#[test]
fn additive_changes_match_the_old_decoder_and_have_stable_reports() {
    let old = example();
    let mut new = old.clone();
    new["operations"][0]["parameters"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name": "q", "location": "query", "required": false, "type": {"kind": "string"}
        }));
    new["types"][1]["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name": "futureField", "type": {"kind": "bool"}
        }));
    let report = diff(&parse(&old), &parse(&new));
    assert!(report.passes_strict());
    assert_ne!(report.old_hash, report.new_hash);
    let serialized = serde_json::to_value(&report).unwrap();
    assert_eq!(
        serialized["changes"],
        json!([
            {"operation_id": "createProject", "pointer": "/operations/0/responses/0/body", "category": "backward_compatible", "reason": "new response values are accepted by the old decoder"},
            {"operation_id": "getProject", "pointer": "/operations/2/responses/0/body", "category": "backward_compatible", "reason": "new response values are accepted by the old decoder"},
            {"operation_id": "listProjects", "pointer": "/operations/3/parameters/1", "category": "backward_compatible", "reason": "optional parameter added"},
            {"operation_id": "listProjects", "pointer": "/operations/3/responses/0/body", "category": "backward_compatible", "reason": "new response values are accepted by the old decoder"},
        ])
    );
    let schema = serde_json::from_str(SCHEMA).unwrap();
    assert!(
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&serialized)
    );
    new["operations"].as_array_mut().unwrap().reverse();
    new["types"].as_array_mut().unwrap().reverse();
    assert_eq!(report, diff(&parse(&old), &parse(&new)));
}

#[test]
fn compares_constraints_in_the_request_and_response_directions() {
    let old = example();
    let mut new = old.clone();
    new["types"][0]["constraints"]["min_int"] = json!("2");
    let report = diff(&parse(&old), &parse(&new));
    let change = |operation: &str, suffix: &str| {
        report
            .changes
            .iter()
            .find(|item| item.operation_id == operation && item.pointer.ends_with(suffix))
            .unwrap()
            .category
    };
    assert_eq!(
        change("getProject", "/parameters/0/type"),
        Compatibility::Breaking
    );
    assert_eq!(
        change("getProject", "/responses/0/body"),
        Compatibility::BackwardCompatible
    );
    assert!(!report.passes_strict());
}

#[test]
fn flags_unexpected_status_and_enum_and_overlapping_new_endpoints() {
    let old = example();
    let mut new = old.clone();
    new["operations"][0]["responses"][1]["status"] = json!(418);
    new["types"][3]["variants"]
        .as_array_mut()
        .unwrap()
        .push(json!({"tag": "FutureVariant"}));
    let mut current = new["operations"][2].clone();
    current["id"] = json!("getCurrent");
    current["path"] = json!("/projects/current");
    current["parameters"] = json!([]);
    new["operations"].as_array_mut().unwrap().push(current);
    let report = diff(&parse(&old), &parse(&new));
    assert!(!report.passes_strict());
    assert!(
        report
            .changes
            .iter()
            .any(|item| item.operation_id == "getCurrent"
                && item.category == Compatibility::ReviewRequired)
    );
    for reason in [
        "old clients treat the new status as unexpected",
        "declared response status removed",
        "response can violate the old client's decoder contract",
    ] {
        assert!(
            report
                .changes
                .iter()
                .any(|item| item.reason == reason && item.category == Compatibility::Breaking),
            "{reason}"
        );
    }
}

#[test]
fn moved_route_reports_only_new_precedence_over_a_retained_operation() {
    let mut old = example();
    let mut current = old["operations"][2].clone();
    current["id"] = json!("getCurrent");
    current["path"] = json!("/projects/current");
    current["parameters"] = json!([]);
    old["operations"].as_array_mut().unwrap().push(current);
    let mut new = old.clone();
    let reason = "moved route can take priority over an existing operation";

    new["operations"][4]["path"] = json!("/projects/latest");
    let report = diff(&parse(&old), &parse(&new));
    assert!(report.changes.iter().any(|change| {
        change.operation_id == "getCurrent"
            && change.reason == reason
            && change.category == Compatibility::ReviewRequired
            && change.pointer == "/operations/2/path"
    }));

    new["operations"][4]["path"] = json!("/archive/latest");
    let report = diff(&parse(&old), &parse(&new));
    assert!(!report.changes.iter().any(|change| change.reason == reason));
}

#[test]
fn narrowing_a_route_already_higher_priority_does_not_add_shadowing() {
    let old = json!({
        "schema_version": 1,
        "service": "routes",
        "version": "1.0.0",
        "types": [],
        "operations": [
            {
                "id": "generic", "method": "GET", "path": "/{first}/{second}",
                "security": "public", "body": null,
                "parameters": [
                    {"name": "first", "location": "path", "required": true, "type": {"kind": "string"}},
                    {"name": "second", "location": "path", "required": true, "type": {"kind": "string"}}
                ],
                "responses": [{"status": 200, "body": null}]
            },
            {
                "id": "specific", "method": "GET", "path": "/a/{second}",
                "security": "public", "body": null,
                "parameters": [
                    {"name": "second", "location": "path", "required": true, "type": {"kind": "string"}}
                ],
                "responses": [{"status": 200, "body": null}]
            }
        ]
    });
    let mut new = old.clone();
    new["operations"][1]["path"] = json!("/a/fixed");
    new["operations"][1]["parameters"] = json!([]);
    let report = diff(&parse(&old), &parse(&new));
    assert!(report.changes.iter().any(|change| {
        change.operation_id == "specific" && change.category == Compatibility::Breaking
    }));
    assert!(!report.changes.iter().any(|change| {
        change.reason == "moved route can take priority over an existing operation"
    }));
}
