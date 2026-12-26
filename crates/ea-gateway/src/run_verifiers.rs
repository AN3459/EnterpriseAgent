//! Domain-specific delivery verifiers for durable department runs.
//! Never trust model narration alone; verified completion requires independent tool/artifact evidence.

use std::path::Path;

use ea_protocol::{
    DeliveryKind, EngineeringVerification, OfficeVerification, RunEvidence, VerificationReport,
};

fn read_git_head_commit(cwd: &Path) -> Option<String> {
    let dot_git = cwd.join(".git");
    if !dot_git.exists() {
        return None;
    }
    let git_dir = if dot_git.is_file() {
        let content = std::fs::read_to_string(&dot_git).ok()?;
        let rel = content.strip_prefix("gitdir:")?.trim();
        let p = Path::new(rel);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        }
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    if let Some(ref_path) = head.strip_prefix("ref:") {
        let ref_rel = ref_path.trim();
        let ref_file = git_dir.join(ref_rel);
        if let Ok(sha) = std::fs::read_to_string(ref_file) {
            let trimmed = sha.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.chars().take(40).collect());
            }
        }
        // Fallback to packed-refs if ref isn't loose yet.
        if let Ok(packed) = std::fs::read_to_string(git_dir.join("packed-refs")) {
            for line in packed.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                    continue;
                }
                if let Some((sha, name)) = line.split_once(' ')
                    && name.trim() == ref_rel
                {
                    return Some(sha.chars().take(40).collect());
                }
            }
        }
        None
    } else if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(head.chars().take(40).collect())
    } else {
        None
    }
}

fn short_digest(hex: &str, len: usize) -> &str {
    &hex[..hex.len().min(len)]
}

pub(crate) fn head_matches(target: &str, head: Option<&str>) -> bool {
    if target == "HEAD" {
        return true;
    }
    let valid = |s: &str| (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit());
    valid(target)
        && head.is_some_and(|h| {
            valid(h)
                && (h
                    .to_ascii_lowercase()
                    .starts_with(&target.to_ascii_lowercase())
                    || target
                        .to_ascii_lowercase()
                        .starts_with(&h.to_ascii_lowercase()))
        })
}

fn verify_engineering_delivery(
    evidence: &RunEvidence,
    cwd: &Path,
    target: Option<&str>,
) -> VerificationReport {
    let head_commit = read_git_head_commit(cwd);
    let mut tests_executed = Vec::new();
    let mut has_test_pass = false;
    let mut has_test_fail = false;
    let mut any_tool_err = false;
    let mut pr_ref = None;
    let mut change_hasher = blake3::Hasher::new();
    let mut modified_count = 0usize;

    for tool in &evidence.tools {
        if tool.reported_error {
            any_tool_err = true;
        }
        if tool.modified_files {
            modified_count += 1;
            change_hasher.update(tool.output_digest.as_bytes());
        }
        match tool.category_hint.as_deref() {
            Some("test_pass") => {
                has_test_pass = true;
                tests_executed.push(format!("test_pass:{}", short_digest(&tool.input_digest, 8)));
            }
            Some("security_scan_pass") => {
                has_test_pass = true;
                tests_executed.push(format!(
                    "security_scan_pass:{}",
                    short_digest(&tool.input_digest, 8)
                ));
            }
            Some("test_fail") => {
                has_test_fail = true;
                tests_executed.push(format!("test_fail:{}", short_digest(&tool.input_digest, 8)));
            }
            Some("pr_created") => {
                pr_ref = Some(format!("pr:{}", short_digest(&tool.output_digest, 12)));
            }
            _ => {}
        }
    }

    let change_summary_digest = if modified_count > 0 {
        Some(change_hasher.finalize().to_hex().to_string())
    } else {
        None
    };

    let mut unexecuted_checks = Vec::new();
    if !has_test_pass {
        unexecuted_checks.push("independent_tests".to_string());
    }
    if has_test_fail {
        unexecuted_checks.push("clean_test_run".to_string());
    }
    if head_commit.is_none() && evidence.result_checkpoint.is_none() {
        unexecuted_checks.push("commit_or_checkpoint".to_string());
    }

    let matches = target.is_none_or(|sha| head_matches(sha, head_commit.as_deref()));
    if !matches {
        unexecuted_checks.push("commit_sha_mismatch".into());
    }
    let independent_evidence = matches
        && has_test_pass
        && !has_test_fail
        && !any_tool_err
        && !evidence.truncated
        && (head_commit.is_some() || evidence.result_checkpoint.is_some());

    let pending_items = unexecuted_checks.clone();

    VerificationReport {
        kind: DeliveryKind::Engineering,
        passed: independent_evidence,
        independent_evidence,
        unexecuted_checks: unexecuted_checks.clone(),
        engineering: Some(EngineeringVerification {
            change_summary_digest,
            baseline_commit: evidence.baseline_checkpoint.clone(),
            head_commit,
            tests_executed,
            tests_passed: has_test_pass && !has_test_fail,
            skipped_checks: unexecuted_checks,
            pr_ref,
            pending_items,
        }),
        office: None,
    }
}

fn verify_office_delivery(
    evidence: &RunEvidence,
    artifact_version: Option<String>,
    audience_scope: Option<String>,
) -> VerificationReport {
    let data_source_digests: Vec<String> = evidence
        .tools
        .iter()
        .map(|t| t.input_digest.clone())
        .collect();
    let reconciliation_checked = evidence
        .tools
        .iter()
        .any(|t| t.category_hint.as_deref() == Some("office_verify") && !t.reported_error);
    let any_tool_err = evidence.tools.iter().any(|t| t.reported_error);

    let mut unexecuted_checks = Vec::new();
    if !reconciliation_checked {
        unexecuted_checks.push("reconciliation_check".to_string());
    }
    if artifact_version.is_none() {
        unexecuted_checks.push("artifact_version".to_string());
    }
    if audience_scope.is_none() {
        unexecuted_checks.push("audience_scope".to_string());
    }

    let independent_evidence = reconciliation_checked
        && !any_tool_err
        && !evidence.truncated
        && artifact_version.is_some()
        && audience_scope.is_some();

    let reconciliation_summary = reconciliation_checked.then(|| {
        if independent_evidence {
            "verified_reconciliation".to_string()
        } else {
            "partial_reconciliation".to_string()
        }
    });

    VerificationReport {
        kind: DeliveryKind::Office,
        passed: independent_evidence,
        independent_evidence,
        unexecuted_checks: unexecuted_checks.clone(),
        engineering: None,
        office: Some(OfficeVerification {
            data_source_digests,
            reconciliation_checked,
            reconciliation_summary,
            artifact_version,
            audience_scope,
            skipped_checks: unexecuted_checks,
        }),
    }
}

/// Evaluates whether independent domain verification evidence proves a completed run.
/// Returns `None` for plain text / general runs that lack domain verifier triggers.
pub(crate) fn evaluate_run_verification(
    evidence: &RunEvidence,
    cwd: &Path,
    artifact_version: Option<String>,
    audience_scope: Option<String>,
    target: Option<&str>,
) -> Option<VerificationReport> {
    let is_office = evidence.tools.iter().any(|t| {
        t.tool.starts_with("excel_")
            || t.tool.starts_with("pptx_")
            || t.tool.starts_with("office_")
            || t.tool == "render_mermaid"
            || matches!(
                t.category_hint.as_deref(),
                Some("office_write") | Some("office_verify")
            )
    });
    if is_office && target.is_none() {
        return Some(verify_office_delivery(
            evidence,
            artifact_version,
            audience_scope,
        ));
    }

    let is_engineering = evidence.tools.iter().any(|t| {
        t.modified_files
            || matches!(
                t.category_hint.as_deref(),
                Some("test_pass")
                    | Some("test_fail")
                    | Some("pr_created")
                    | Some("security_scan_pass")
            )
    });
    if is_engineering || target.is_some() {
        return Some(verify_engineering_delivery(evidence, cwd, target));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gate_drift_cannot_be_covered_by_passing_tests_or_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        std::fs::create_dir(&git).unwrap();
        std::fs::write(git.join("HEAD"), "1212121212121212121212121212121212121212").unwrap();
        let mut evidence = RunEvidence {
            result_checkpoint: Some("receipt".into()),
            ..Default::default()
        };
        evidence.tools.push(ea_protocol::ToolEvidence {
            tool: "run_shell".into(),
            input_digest: "digest".into(),
            output_digest: "ok".into(),
            reported_error: false,
            modified_files: false,
            category_hint: Some("test_pass".into()),
        });
        let check = |sha| verify_engineering_delivery(&evidence, dir.path(), Some(sha));
        assert!(check("12121212").passed);
        assert!(check("HEAD").passed);
        for bad in ["12121", "1212121z", "13131313", ""] {
            let report = check(bad);
            assert!(!report.passed && !report.independent_evidence);
            assert!(
                report
                    .unexecuted_checks
                    .iter()
                    .any(|s| s == "commit_sha_mismatch")
            );
        }
        std::fs::remove_file(git.join("HEAD")).unwrap();
        assert!(!check("12121212").passed);
    }
}
