use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Quick,
    Full,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema_version: u32,
    pub revision: String,
    pub timestamp: String,
    pub host: HostReport,
    pub profile: Profile,
    pub seed: u64,
    pub toolchains: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compiler: Option<crate::platform::CompilerProvenance>,
    pub cases: Vec<CaseReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostReport {
    pub os: String,
    pub arch: String,
    pub cpu: String,
    pub ram_bytes: u64,
    pub power_mode: String,
    pub runner_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CaseReport {
    pub id: String,
    pub workload_hash: String,
    pub language: String,
    pub target: String,
    pub flags: Vec<String>,
    pub argv: Vec<String>,
    pub cache_state: String,
    pub measurement_scope: String,
    pub status: String,
    pub reason: Option<String>,
    pub samples: Vec<SampleReport>,
    pub metrics: MetricsReport,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SampleReport {
    pub wall_ms: Option<f64>,
    pub cpu_ms: Option<f64>,
    pub peak_rss_bytes: Option<u64>,
    pub exit_code: Option<i32>,
    pub output_hash: Option<String>,
    pub correct: Option<bool>,
    pub cache_hit: Option<bool>,
    pub phases: Option<PhaseReport>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PhaseReport {
    pub check: Option<f64>,
    pub cache_lookup: Option<f64>,
    pub mir: Option<f64>,
    pub codegen: Option<f64>,
    pub object_write: Option<f64>,
    pub link: Option<f64>,
    pub cache_publish: Option<f64>,
    pub total: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MetricsReport {
    pub median_wall_ms: Option<f64>,
    pub p95_wall_ms: Option<f64>,
    pub toolchain_bytes: Option<u64>,
    pub packages_bytes: Option<u64>,
    pub cache_bytes: Option<u64>,
    pub dist_bytes: Option<u64>,
    pub peak_temp_bytes: Option<u64>,
    pub binary_bytes: Option<u64>,
}

impl CaseReport {
    #[allow(clippy::too_many_arguments)]
    pub fn from_samples(
        id: impl Into<String>,
        workload_hash: String,
        language: impl Into<String>,
        target: impl Into<String>,
        flags: Vec<String>,
        argv: Vec<String>,
        cache_state: impl Into<String>,
        measurement_scope: impl Into<String>,
        status: impl Into<String>,
        reason: Option<String>,
        samples: Vec<SampleReport>,
        metrics: MetricsReport,
        warnings: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            workload_hash,
            language: language.into(),
            target: target.into(),
            flags,
            argv,
            cache_state: cache_state.into(),
            measurement_scope: measurement_scope.into(),
            status: status.into(),
            reason,
            samples,
            metrics,
            warnings,
        }
    }
}

impl MetricsReport {
    pub fn from_samples(samples: &[SampleReport]) -> Self {
        let walls: Vec<f64> = samples.iter().filter_map(|sample| sample.wall_ms).collect();
        Self {
            median_wall_ms: percentile(&walls, 0.5),
            p95_wall_ms: percentile(&walls, 0.95),
            toolchain_bytes: None,
            packages_bytes: None,
            cache_bytes: None,
            dist_bytes: None,
            peak_temp_bytes: None,
            binary_bytes: None,
        }
    }
}

pub fn percentile(values: &[f64], fraction: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (fraction.clamp(0.0, 1.0) * sorted.len() as f64).ceil() as usize;
    sorted
        .get(rank.saturating_sub(1).min(sorted.len() - 1))
        .copied()
}

pub fn write_report(report: Report, output: Option<&Path>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    if let Some(path) = output {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        fs::write(path, format!("{text}\n")).map_err(|error| error.to_string())?;
        eprintln!(
            "scatto-bench: wrote {} cases to {}",
            report.cases.len(),
            path.display()
        );
    } else {
        println!("{text}");
    }
    Ok(())
}

pub fn compare_reports(
    baseline_path: &str,
    candidate_path: &str,
) -> Result<serde_json::Value, String> {
    let baseline = read_report(baseline_path)?;
    let candidate = read_report(candidate_path)?;
    let baseline_cases = baseline
        .get("cases")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "baseline has no cases array".to_owned())?;
    let candidate_cases = candidate
        .get("cases")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "candidate has no cases array".to_owned())?;
    let mut pairs = Vec::new();
    for baseline_case in baseline_cases {
        let Some(key) = case_key(baseline_case) else {
            continue;
        };
        let Some(candidate_case) = candidate_cases
            .iter()
            .find(|candidate| case_key(candidate).as_ref() == Some(&key))
        else {
            pairs.push(serde_json::json!({
                "id": key,
                "status": "incomparable",
                "reason": "candidate case is missing"
            }));
            continue;
        };
        let old = baseline_case.pointer("/metrics/median_wall_ms");
        let new = candidate_case.pointer("/metrics/median_wall_ms");
        let comparable = baseline_case.get("status").and_then(|v| v.as_str()) == Some("ok")
            && candidate_case.get("status").and_then(|v| v.as_str()) == Some("ok");
        match (
            comparable,
            old.and_then(serde_json::Value::as_f64),
            new.and_then(serde_json::Value::as_f64),
        ) {
            (true, Some(old), Some(new)) if old > 0.0 => {
                let delta_percent = (new - old) / old * 100.0;
                pairs.push(serde_json::json!({
                    "id": key,
                    "status": "ok",
                    "baseline_median_wall_ms": old,
                    "candidate_median_wall_ms": new,
                    "delta_percent": delta_percent,
                    "direction": "lower_is_better"
                }));
            }
            _ => pairs.push(serde_json::json!({
                "id": key,
                "status": "incomparable",
                "reason": "status or median wall time is unavailable"
            })),
        }
    }
    let all_comparable = !pairs.is_empty()
        && pairs
            .iter()
            .all(|pair| pair.get("status").and_then(|v| v.as_str()) == Some("ok"));
    Ok(serde_json::json!({
        "schema_version": 1,
        "status": if all_comparable { "ok" } else { "incomplete" },
        "pairs": pairs
    }))
}

pub fn render_markdown(path: &str) -> Result<String, String> {
    let report = read_report(path)?;
    let revision = report
        .get("revision")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let timestamp = report
        .get("timestamp")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let profile = report
        .get("profile")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let host = report.get("host").cloned().unwrap_or_default();
    let mut output = String::new();
    output.push_str("# Scatto benchmark report\n\n");
    output.push_str(&format!("- Revision: `{revision}`\n"));
    output.push_str(&format!("- Timestamp: `{timestamp}`\n"));
    output.push_str(&format!("- Profile: `{profile}`\n"));
    for key in ["os", "arch", "cpu", "power_mode", "runner_id"] {
        if let Some(value) = host.get(key).and_then(serde_json::Value::as_str) {
            output.push_str(&format!("- {key}: `{value}`\n"));
        }
    }
    if let Some(compiler) = report.get("compiler") {
        if let Some(abi) = compiler.get("abi").and_then(serde_json::Value::as_str) {
            output.push_str(&format!("- compiler ABI: `{abi}`\n"));
        }
        if let Some(path) = compiler.get("path").and_then(serde_json::Value::as_str) {
            output.push_str(&format!("- compiler path: `{path}`\n"));
        }
        if let Some(bytes) = compiler.get("bytes").and_then(serde_json::Value::as_u64) {
            output.push_str(&format!("- compiler bytes: `{bytes}`\n"));
        }
        if let Some(json) = compiler
            .get("version_json")
            .and_then(serde_json::Value::as_str)
        {
            output.push_str(&format!("- compiler version: `{json}`\n"));
        }
        if let Some(tree) = compiler
            .get("runtime_tree")
            .and_then(serde_json::Value::as_str)
        {
            output.push_str(&format!("- runtime tree: `{tree}`\n"));
        }
        if let Some(tree) = compiler.get("abi_tree").and_then(serde_json::Value::as_str) {
            output.push_str(&format!("- abi tree: `{tree}`\n"));
        }
    }
    output.push_str("- Note: `revision` is the harness checkout, not the compiler under test.\n");
    output.push_str("\n| Case | Status | Samples | Median ms | p95 ms | Peak RSS MiB | Binary bytes | Warnings |\n");
    output.push_str("|---|---|---:|---:|---:|---:|---:|---|\n");
    if let Some(cases) = report.get("cases").and_then(serde_json::Value::as_array) {
        for case in cases {
            let id = case
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            let status = case
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            let sample_count = case
                .get("samples")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len);
            let median = optional_number(case.pointer("/metrics/median_wall_ms"));
            let p95 = optional_number(case.pointer("/metrics/p95_wall_ms"));
            let rss = case
                .pointer("/samples/0/peak_rss_bytes")
                .and_then(serde_json::Value::as_u64)
                .map(|bytes| format!("{:.1}", bytes as f64 / 1_048_576.0))
                .unwrap_or_else(|| "null".to_owned());
            let binary = case
                .pointer("/metrics/binary_bytes")
                .and_then(serde_json::Value::as_u64)
                .map_or_else(|| "null".to_owned(), |bytes| bytes.to_string());
            let warnings = case
                .get("warnings")
                .and_then(serde_json::Value::as_array)
                .map(|warnings| {
                    warnings
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_default();
            output.push_str(&format!(
                "| `{id}` | {status} | {sample_count} | {median} | {p95} | {rss} | {binary} | {warnings} |\n"
            ));
        }
    }
    output.push_str(
        "\nGenerated directly from the versioned raw JSON report; missing values remain `null`.\n",
    );
    Ok(output)
}

fn optional_number(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_f64)
        .map_or_else(|| "null".to_owned(), |number| format!("{number:.3}"))
}

fn read_report(path: &str) -> Result<serde_json::Value, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("{path}: {error}"))
}

fn case_key(value: &serde_json::Value) -> Option<String> {
    let id = value.get("id")?.as_str()?;
    let hash = value.get("workload_hash")?.as_str()?;
    let language = value.get("language")?.as_str()?;
    let target = value.get("target")?.as_str()?;
    let scope = value.get("measurement_scope")?.as_str()?;
    Some(format!("{id} | {hash} | {language} | {target} | {scope}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_percentiles_are_deterministic() {
        let values = [10.0, 20.0, 30.0, 40.0];
        assert_eq!(percentile(&values, 0.5), Some(20.0));
        assert_eq!(percentile(&values, 0.95), Some(40.0));
        assert_eq!(percentile(&[], 0.5), None);
    }

    #[test]
    fn serialized_report_matches_the_draft_schema() {
        let report = Report {
            schema_version: 1,
            revision: "test".to_owned(),
            timestamp: "2026-11-27T00:00:00Z".to_owned(),
            host: HostReport {
                os: "test".to_owned(),
                arch: "arm64".to_owned(),
                cpu: "test".to_owned(),
                ram_bytes: 1,
                power_mode: "AC".to_owned(),
                runner_id: "test".to_owned(),
            },
            profile: Profile::Quick,
            seed: 1,
            toolchains: BTreeMap::new(),
            compiler: None,
            cases: vec![CaseReport::from_samples(
                "case",
                "hash".to_owned(),
                "scatto",
                "aarch64-apple-darwin",
                Vec::new(),
                vec!["check".to_owned()],
                "other",
                "test",
                "ok",
                None,
                vec![SampleReport {
                    wall_ms: Some(1.0),
                    cpu_ms: None,
                    peak_rss_bytes: None,
                    exit_code: Some(0),
                    output_hash: Some("hash".to_owned()),
                    correct: Some(true),
                    cache_hit: None,
                    phases: None,
                }],
                MetricsReport {
                    median_wall_ms: Some(1.0),
                    p95_wall_ms: Some(1.0),
                    toolchain_bytes: None,
                    packages_bytes: None,
                    cache_bytes: None,
                    dist_bytes: None,
                    peak_temp_bytes: None,
                    binary_bytes: None,
                },
                Vec::new(),
            )],
        };
        let value = serde_json::to_value(report).unwrap();
        let schema: serde_json::Value = serde_json::from_str(include_str!(
            "../../../schemas/extensions/benchmark-report.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        assert!(
            validator.is_valid(&value),
            "{}",
            validator
                .iter_errors(&value)
                .map(|error| error.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    fn markdown_summary_uses_raw_values_and_never_invents_missing_numbers() {
        let path =
            std::env::temp_dir().join(format!("scatto-bench-report-{}.json", std::process::id()));
        let report = serde_json::json!({
            "schema_version": 1,
            "revision": "abc",
            "timestamp": "2026-11-27T00:00:00Z",
            "host": {"os":"test","arch":"arm64","cpu":"cpu","ram_bytes":1,"power_mode":"AC","runner_id":"r"},
            "profile": "quick",
            "seed": 1,
            "toolchains": {},
            "cases": [{
                "id":"case","workload_hash":"h","language":"scatto","target":"t","flags":[],"argv":[],
                "cache_state":"other","measurement_scope":"test","status":"ok","reason":null,
                "samples":[],"metrics":{"median_wall_ms":12.5,"p95_wall_ms":null,"toolchain_bytes":null,"packages_bytes":null,"cache_bytes":null,"dist_bytes":null,"peak_temp_bytes":null,"binary_bytes":null},"warnings":[]
            }]
        });
        fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
        let markdown = render_markdown(path.to_str().unwrap()).unwrap();
        fs::remove_file(path).unwrap();
        assert!(markdown.contains("| `case` | ok | 0 | 12.500 | null |"));
    }
}
