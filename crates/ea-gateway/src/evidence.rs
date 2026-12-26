//! Construct review inputs and receipts exclusively from host observations.
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;

pub(crate) fn capped(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(bytes.min(text.len()))]
}

#[derive(Serialize)]
pub(crate) struct EvidenceEnvelope<'a> {
    raw_signals: Value,
    commentary: &'a str,
}

pub(crate) fn receipt_keys(e: &Value) -> HashSet<(String, String, String, String)> {
    let head = e
        .pointer("/verification/engineering/head_commit")
        .or_else(|| e.pointer("/raw_signals/head_commit"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    e.get("tools")
        .or_else(|| e.pointer("/raw_signals/tool_executions"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            if tool["reported_error"] != false {
                return None;
            }
            let field = |k: &str| {
                tool[k]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            Some((
                field("tool")?,
                field("input_digest")?,
                field("output_digest")?,
                head.to_owned(),
            ))
        })
        .collect()
}

pub(crate) fn envelope<'a>(
    evidence: &Value,
    pre: &Value,
    commentary: &'a str,
) -> EvidenceEnvelope<'a> {
    let head = evidence.pointer("/verification/engineering/head_commit");
    let mut seen = HashSet::new();
    let mut failed = Vec::new();
    let tools=evidence["tools"].as_array().into_iter().flatten().filter_map(|item|{
        let key=json!([item["tool"],item["input_digest"],item["output_digest"],head]).to_string();
        if item["reported_error"]==true || item["category_hint"]=="test_fail"{
            failed.push(json!([item["tool"],item["input_digest"]]));
        }
        seen.insert(key).then(||json!({"tool":item["tool"],"input_digest":item["input_digest"],
            "output_digest":item["output_digest"],"reported_error":item["reported_error"],"category_hint":item["category_hint"]}))
    }).collect::<Vec<_>>();
    EvidenceEnvelope {
        raw_signals: json!({"head_commit":head,"tool_executions":tools,"failed_checks":failed,
        "reachable_vulns":pre["reachable_vulns"].as_u64(),"secret_findings":pre["secret_findings"].as_u64()}),
        commentary: capped(commentary, 1024),
    }
}

pub(crate) fn gate_prompt(job: &str, pre: &Value, pin: Option<(&str, i64)>) -> String {
    let goal = if job.eq_ignore_ascii_case("secops") {
        "[RD_GATE_SECOPS] Check dependency reachability with scan_oss_vulnerabilities, incremental secrets and authorization regressions. Report reachable_vulns and secret_or_auth_findings."
    } else {
        "[RD_GATE_QA] Independently test all acceptance criteria and exception cases. Use run_shell for tests where allowed. Report checks and blocking_defects."
    };
    let mut prompt = format!(
        "{goal} Use the local checkout. Return JSON with approved, summary and the requested arrays. Require machine evidence for approval."
    );
    if let Some((path, version)) = pin {
        prompt.push_str(&format!(
            "\nPinned specification: `{}` at {}@v{} (shared_read version={version}).",
            path, path, version
        ));
    }
    if !pre.is_null() {
        prompt.push_str(&format!("\nHost offline pre-check: {pre}"));
        prompt.push_str(r#"
For a separate baseline defect, immediately after the local evidence tool, you may call bot_message_send with target shared-findings, kind notice, and body containing JSON {"kind":"finding","file_path":"relative/path","symptom":"brief stable symptom"}. The host binds checkout and tool digests. Do not send any other messages."#);
    }
    prompt
}

pub(crate) fn spec_excerpt(markdown: &str) -> String {
    let mut section = false;
    let mut lines = Vec::new();
    for line in markdown.lines().map(str::trim) {
        let normalized = line.to_ascii_lowercase().replace([' ', '-'], "_");
        if line.starts_with('#') {
            section = normalized.contains("impact_map") || normalized.contains("exception_matrix");
        }
        if section
            || ["given", "when", "then"].iter().any(|token| {
                normalized
                    .trim_start_matches(|c: char| !c.is_alphanumeric())
                    .starts_with(token)
            })
        {
            lines.push(line);
        }
    }
    let (_, criteria) = ea_core::task_state::extract_rd_spec_sections_and_acceptance(markdown);
    capped(
        &json!({"cases":lines,"acceptance":criteria}).to_string(),
        3200,
    )
    .to_owned()
}

#[test]
fn duplicate_quotes_and_long_commentary_never_increase_support() {
    let item =
        json!({"tool":"run_shell","input_digest":"i","output_digest":"o","reported_error":false});
    let e = json!({"tools":[item,item],"verification":{"engineering":{"head_commit":"abc"}}});
    let value = json!(envelope(&e, &Value::Null, &"é".repeat(600)));
    assert_eq!(value["commentary"].as_str().unwrap().len(), 1024);
    assert_eq!(
        value["raw_signals"]["tool_executions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(receipt_keys(&e).union(&receipt_keys(&value)).count(), 1);
    let failed = json!({"tools":[{"tool":"run_shell","input_digest":"i","output_digest":"bad","reported_error":true}]});
    assert!(receipt_keys(&failed).is_empty());
    let report = json!(envelope(&failed, &Value::Null, "all tests passed"));
    assert_eq!(report["raw_signals"]["failed_checks"][0][1], "i");
}
