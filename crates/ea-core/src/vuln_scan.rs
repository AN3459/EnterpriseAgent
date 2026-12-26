//! Built-in Open Source Software (OSS) dependency scanner & advisory matcher.
//! Parses common lockfiles/manifests (`Cargo.lock`, `package-lock.json`, `package.json`,
//! `requirements.txt`, `go.mod`) inside a workspace, queries Google OSV (`api.osv.dev/v1/querybatch`)
//! when online, and cross-checks a deterministic local advisory catalog for offline/CI runs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParsedDependency {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub manifest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VulnerabilityFinding {
    pub advisory_id: String,
    pub severity: String,
    pub ecosystem: String,
    pub package: String,
    pub installed_version: String,
    pub fixed_version: String,
    pub manifest: String,
    pub summary: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VulnScanReport {
    pub manifests_scanned: Vec<String>,
    pub dependencies_checked: usize,
    pub online_osv_checked: bool,
    pub findings: Vec<VulnerabilityFinding>,
}

struct KnownAdvisory {
    ecosystem: &'static str,
    package: &'static str,
    affected_below: &'static str,
    fixed_version: &'static str,
    advisory_id: &'static str,
    severity: &'static str,
    summary: &'static str,
}

/// Curated offline catalog of real public OSS advisories so scanning stays deterministic
/// even in air-gapped environments or automated tests without external network access.
const KNOWN_ADVISORIES: &[KnownAdvisory] = &[
    KnownAdvisory {
        ecosystem: "npm",
        package: "lodash",
        affected_below: "4.17.21",
        fixed_version: "4.17.21",
        advisory_id: "CVE-2021-23337",
        severity: "HIGH",
        summary: "Command injection via template function in lodash < 4.17.21",
    },
    KnownAdvisory {
        ecosystem: "npm",
        package: "minimist",
        affected_below: "1.2.6",
        fixed_version: "1.2.8",
        advisory_id: "CVE-2021-44906",
        severity: "CRITICAL",
        summary: "Prototype pollution in minimist < 1.2.6",
    },
    KnownAdvisory {
        ecosystem: "npm",
        package: "semver",
        affected_below: "7.5.2",
        fixed_version: "7.5.4",
        advisory_id: "CVE-2022-25883",
        severity: "HIGH",
        summary: "Regular Expression Denial of Service (ReDoS) in semver",
    },
    KnownAdvisory {
        ecosystem: "npm",
        package: "axios",
        affected_below: "1.6.0",
        fixed_version: "1.7.7",
        advisory_id: "CVE-2023-45857",
        severity: "MEDIUM",
        summary: "Cross-Site Request Forgery token exposure in axios < 1.6.0",
    },
    KnownAdvisory {
        ecosystem: "npm",
        package: "express",
        affected_below: "4.19.2",
        fixed_version: "4.21.1",
        advisory_id: "CVE-2024-29041",
        severity: "MEDIUM",
        summary: "Open redirect vulnerability in express.response.redirect",
    },
    KnownAdvisory {
        ecosystem: "crates.io",
        package: "smallvec",
        affected_below: "1.6.1",
        fixed_version: "1.13.2",
        advisory_id: "RUSTSEC-2021-0003",
        severity: "HIGH",
        summary: "Heap buffer overflow in SmallVec::insert_many",
    },
    KnownAdvisory {
        ecosystem: "crates.io",
        package: "time",
        affected_below: "0.2.23",
        fixed_version: "0.3.36",
        advisory_id: "RUSTSEC-2020-0071",
        severity: "HIGH",
        summary: "Potential segfault in localtime_r via time < 0.2.23",
    },
    KnownAdvisory {
        ecosystem: "crates.io",
        package: "regex",
        affected_below: "1.5.5",
        fixed_version: "1.10.6",
        advisory_id: "CVE-2022-24713",
        severity: "HIGH",
        summary: "Arbitrary complexity ReDoS in regex crate < 1.5.5",
    },
    KnownAdvisory {
        ecosystem: "crates.io",
        package: "hyper",
        affected_below: "0.14.18",
        fixed_version: "0.14.31",
        advisory_id: "CVE-2022-24773",
        severity: "MEDIUM",
        summary: "HTTP header parsing flaw leading to request smuggling",
    },
    KnownAdvisory {
        ecosystem: "crates.io",
        package: "openssl",
        affected_below: "0.10.55",
        fixed_version: "0.10.66",
        advisory_id: "RUSTSEC-2023-0044",
        severity: "HIGH",
        summary: "OpenSSL vulnerability exposure in older rust-openssl bindings",
    },
    KnownAdvisory {
        ecosystem: "PyPI",
        package: "urllib3",
        affected_below: "2.0.7",
        fixed_version: "2.2.3",
        advisory_id: "CVE-2023-45803",
        severity: "MEDIUM",
        summary: "Request body not stripped on cross-origin redirect in urllib3",
    },
    KnownAdvisory {
        ecosystem: "PyPI",
        package: "requests",
        affected_below: "2.31.0",
        fixed_version: "2.32.3",
        advisory_id: "CVE-2023-32681",
        severity: "MEDIUM",
        summary: "Proxy-Authorization header leak to destination server on redirect",
    },
];

/// Scans manifests under `workspace_cwd`, queries OSV if permitted & reachable, and formats
/// both structured findings and an actionable remediation report.
pub async fn scan_workspace_oss_vulnerabilities(
    workspace_cwd: &Path,
    subpath: Option<&str>,
    offline_only: bool,
) -> anyhow::Result<VulnScanReport> {
    let root = match subpath.map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
        Some(sub) => ea_workspace::resolve_workspace_path(workspace_cwd, sub, false)?,
        None => ea_workspace::resolve_workspace_path(workspace_cwd, ".", false)?,
    };

    let mut manifests = BTreeSet::new();
    let mut deps = Vec::new();
    collect_dependencies_recursive(&root, workspace_cwd, 0, &mut manifests, &mut deps);

    // Deduplicate identical (ecosystem, name, version, manifest) tuples while keeping deterministic order.
    let mut unique: BTreeMap<(String, String, String, String), ParsedDependency> = BTreeMap::new();
    for d in deps {
        let key = (
            d.ecosystem.clone(),
            d.name.to_ascii_lowercase(),
            d.version.clone(),
            d.manifest.clone(),
        );
        unique.entry(key).or_insert(d);
    }
    let deps_list: Vec<ParsedDependency> = unique.into_values().collect();

    let mut findings: Vec<VulnerabilityFinding> = Vec::new();
    let mut seen_ids: BTreeSet<(String, String, String)> = BTreeSet::new();

    // 1. Offline known-CVE/GHSA catalog pass
    for dep in &deps_list {
        for adv in KNOWN_ADVISORIES {
            if dep.ecosystem == adv.ecosystem
                && dep.name.eq_ignore_ascii_case(adv.package)
                && semver_lt(&dep.version, adv.affected_below)
            {
                let k = (
                    adv.advisory_id.to_string(),
                    dep.name.to_ascii_lowercase(),
                    dep.manifest.clone(),
                );
                if seen_ids.insert(k) {
                    findings.push(VulnerabilityFinding {
                        advisory_id: adv.advisory_id.to_string(),
                        severity: adv.severity.to_string(),
                        ecosystem: dep.ecosystem.clone(),
                        package: dep.name.clone(),
                        installed_version: dep.version.clone(),
                        fixed_version: adv.fixed_version.to_string(),
                        manifest: dep.manifest.clone(),
                        summary: adv.summary.to_string(),
                        source: "local-catalog".to_string(),
                    });
                }
            }
        }
    }

    // 2. Online Google OSV batch API query (up to 100 dependencies per scan)
    let mut online_checked = false;
    if !offline_only && !deps_list.is_empty() {
        if let Ok(osv_findings) = query_osv_batch(&deps_list[..deps_list.len().min(100)]).await {
            online_checked = true;
            for f in osv_findings {
                let k = (
                    f.advisory_id.clone(),
                    f.package.to_ascii_lowercase(),
                    f.manifest.clone(),
                );
                if seen_ids.insert(k) {
                    findings.push(f);
                }
            }
        }
    }

    Ok(VulnScanReport {
        manifests_scanned: manifests.into_iter().collect(),
        dependencies_checked: deps_list.len(),
        online_osv_checked: online_checked,
        findings,
    })
}

pub fn format_vuln_report_for_llm(report: &VulnScanReport) -> String {
    if report.manifests_scanned.is_empty() {
        return "No supported dependency manifests found (looked for Cargo.lock, package-lock.json, package.json, requirements.txt, go.mod).".to_string();
    }

    let mut out = format!(
        "OSS Vulnerability Scan Summary:\n- Status: {}\n- Manifests scanned ({}): {}\n- Dependencies checked: {}\n- OSV.dev live query: {}\n",
        if report.findings.is_empty() { "CLEAN" } else { "VULNERABLE" },
        report.manifests_scanned.len(),
        report.manifests_scanned.join(", "),
        report.dependencies_checked,
        if report.online_osv_checked { "connected" } else { "offline/fallback" },
    );

    if report.findings.is_empty() {
        out.push_str("\nNo known vulnerabilities detected.");
    } else {
        out.push_str(&format!("\nFindings ({}):\n", report.findings.len()));
        for f in &report.findings {
            out.push_str(&format!(
                "- [{}] {} ({}) package `{}` `{}` -> upgrade to `{}` in `{}`: {} (source: {})\n",
                f.severity,
                f.advisory_id,
                f.ecosystem,
                f.package,
                f.installed_version,
                f.fixed_version,
                f.manifest,
                f.summary,
                f.source
            ));
        }
    }
    out
}

async fn query_osv_batch(deps: &[ParsedDependency]) -> anyhow::Result<Vec<VulnerabilityFinding>> {
    let queries: Vec<Value> = deps
        .iter()
        .map(|d| {
            json!({
                "version": d.version,
                "package": {
                    "name": d.name,
                    "ecosystem": d.ecosystem,
                }
            })
        })
        .collect();

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .build()?;
    let resp = client
        .post("https://api.osv.dev/v1/querybatch")
        .header("User-Agent", "EnterpriseAgent-OSSScanner/0.1")
        .json(&json!({ "queries": queries }))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("OSV API returned HTTP {}", resp.status());
    }
    let body: Value = resp.json().await?;
    let mut findings = Vec::new();
    let Some(results) = body.get("results").and_then(|v| v.as_array()) else {
        return Ok(findings);
    };

    for (idx, res) in results.iter().enumerate() {
        let Some(dep) = deps.get(idx) else { continue };
        let Some(vulns) = res.get("vulns").and_then(|v| v.as_array()) else {
            continue;
        };
        for v in vulns {
            let id = v
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or("OSV-UNKNOWN")
                .to_string();
            let summary = v
                .get("summary")
                .or_else(|| v.get("details"))
                .and_then(|x| x.as_str())
                .unwrap_or("Public OSV advisory detected")
                .chars()
                .take(180)
                .collect::<String>();
            let fixed = extract_osv_fixed_version(v).unwrap_or_else(|| "latest".to_string());
            findings.push(VulnerabilityFinding {
                advisory_id: id,
                severity: "ADVISORY".to_string(),
                ecosystem: dep.ecosystem.clone(),
                package: dep.name.clone(),
                installed_version: dep.version.clone(),
                fixed_version: fixed,
                manifest: dep.manifest.clone(),
                summary,
                source: "osv.dev".to_string(),
            });
        }
    }
    Ok(findings)
}

fn extract_osv_fixed_version(vuln: &Value) -> Option<String> {
    let affected = vuln.get("affected")?.as_array()?;
    for aff in affected {
        if let Some(ranges) = aff.get("ranges").and_then(|r| r.as_array()) {
            for r in ranges {
                if let Some(events) = r.get("events").and_then(|e| e.as_array()) {
                    for ev in events {
                        if let Some(f) = ev.get("fixed").and_then(|x| x.as_str()) {
                            return Some(f.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

fn collect_dependencies_recursive(
    dir: &Path,
    workspace_root: &Path,
    depth: usize,
    manifests: &mut BTreeSet<String>,
    out: &mut Vec<ParsedDependency>,
) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    let mut has_package_lock = false;

    let items: Vec<_> = entries.flatten().collect();
    for entry in &items {
        if !entry.path().is_symlink()
            && entry.path().file_name().and_then(|s| s.to_str()) == Some("package-lock.json")
        {
            has_package_lock = true;
            break;
        }
    }

    for entry in items {
        let p = entry.path();
        if p.is_symlink() { continue; }
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if p.is_dir() {
            if matches!(
                name,
                ".git" | "target" | "node_modules" | "vendor" | "dist" | "build" | ".next"
            ) {
                continue;
            }
            subdirs.push(p);
            continue;
        }
        let rel = p
            .strip_prefix(workspace_root)
            .unwrap_or(&p)
            .to_string_lossy()
            .to_string();
        match name {
            "Cargo.lock" => {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    manifests.insert(rel.clone());
                    parse_cargo_lock(&raw, &rel, out);
                }
            }
            "package-lock.json" => {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    manifests.insert(rel.clone());
                    parse_package_lock(&raw, &rel, out);
                }
            }
            "package.json" if !has_package_lock => {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    manifests.insert(rel.clone());
                    parse_package_json(&raw, &rel, out);
                }
            }
            "requirements.txt" => {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    manifests.insert(rel.clone());
                    parse_requirements_txt(&raw, &rel, out);
                }
            }
            "go.mod" => {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    manifests.insert(rel.clone());
                    parse_go_mod(&raw, &rel, out);
                }
            }
            _ => {}
        }
    }

    for sd in subdirs {
        collect_dependencies_recursive(&sd, workspace_root, depth + 1, manifests, out);
    }
}

fn parse_cargo_lock(raw: &str, manifest: &str, out: &mut Vec<ParsedDependency>) {
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    for line in raw.lines() {
        let t = line.trim();
        if t == "[[package]]" {
            if let (Some(n), Some(v)) = (name.take(), version.take()) {
                out.push(ParsedDependency {
                    ecosystem: "crates.io".to_string(),
                    name: n,
                    version: v,
                    manifest: manifest.to_string(),
                });
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("name = ") {
            name = Some(rest.trim_matches('"').to_string());
        } else if let Some(rest) = t.strip_prefix("version = ") {
            version = Some(rest.trim_matches('"').to_string());
        }
    }
    if let (Some(n), Some(v)) = (name, version) {
        out.push(ParsedDependency {
            ecosystem: "crates.io".to_string(),
            name: n,
            version: v,
            manifest: manifest.to_string(),
        });
    }
}

fn parse_package_lock(raw: &str, manifest: &str, out: &mut Vec<ParsedDependency>) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    if let Some(pkgs) = val.get("packages").and_then(|v| v.as_object()) {
        for (path_key, meta) in pkgs {
            if path_key.is_empty() {
                continue;
            }
            let pkg_name = path_key
                .rsplit("node_modules/")
                .next()
                .unwrap_or(path_key)
                .to_string();
            if let Some(ver) = meta.get("version").and_then(|v| v.as_str()) {
                out.push(ParsedDependency {
                    ecosystem: "npm".to_string(),
                    name: pkg_name,
                    version: normalize_semver_prefix(ver),
                    manifest: manifest.to_string(),
                });
            }
        }
    } else if let Some(deps) = val.get("dependencies").and_then(|v| v.as_object()) {
        for (pkg_name, meta) in deps {
            if let Some(ver) = meta.get("version").and_then(|v| v.as_str()) {
                out.push(ParsedDependency {
                    ecosystem: "npm".to_string(),
                    name: pkg_name.clone(),
                    version: normalize_semver_prefix(ver),
                    manifest: manifest.to_string(),
                });
            }
        }
    }
}

fn parse_package_json(raw: &str, manifest: &str, out: &mut Vec<ParsedDependency>) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    for section in ["dependencies", "devDependencies"] {
        if let Some(map) = val.get(section).and_then(|v| v.as_object()) {
            for (pkg, ver_val) in map {
                if let Some(ver_raw) = ver_val.as_str() {
                    let clean = normalize_semver_prefix(ver_raw);
                    if !clean.is_empty() && clean.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                        out.push(ParsedDependency {
                            ecosystem: "npm".to_string(),
                            name: pkg.clone(),
                            version: clean,
                            manifest: manifest.to_string(),
                        });
                    }
                }
            }
        }
    }
}

fn parse_requirements_txt(raw: &str, manifest: &str, out: &mut Vec<ParsedDependency>) {
    for line in raw.lines() {
        let t = line.split('#').next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        if let Some((pkg, ver)) = t.split_once("==") {
            out.push(ParsedDependency {
                ecosystem: "PyPI".to_string(),
                name: pkg.trim().to_string(),
                version: ver.trim().to_string(),
                manifest: manifest.to_string(),
            });
        }
    }
}

fn parse_go_mod(raw: &str, manifest: &str, out: &mut Vec<ParsedDependency>) {
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("//") || t.is_empty() {
            continue;
        }
        let cleaned = t.strip_prefix("require ").unwrap_or(t).trim();
        let mut parts = cleaned.split_whitespace();
        if let (Some(module), Some(ver)) = (parts.next(), parts.next())
            && ver.starts_with('v')
        {
            out.push(ParsedDependency {
                ecosystem: "Go".to_string(),
                name: module.to_string(),
                version: ver.trim_start_matches('v').to_string(),
                manifest: manifest.to_string(),
            });
        }
    }
}

fn normalize_semver_prefix(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(['^', '~', '=', '>', '<', 'v'])
        .trim()
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string()
}

fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let base = v.split(['-', '+']).next().unwrap_or(v).trim();
    let mut parts = base.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn semver_lt(installed: &str, threshold: &str) -> bool {
    match (parse_semver_tuple(installed), parse_semver_tuple(threshold)) {
        (Some(a), Some(b)) => a < b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn offline_oss_scanner_detects_vulnerable_npm_and_cargo_lock_packages() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("package.json"),
            r#"{
              "name": "sample-service",
              "dependencies": {
                "lodash": "^4.17.15",
                "express": "4.21.1"
              }
            }"#,
        )
        .unwrap();
        std::fs::write(
            ws.path().join("Cargo.lock"),
            r#"
[[package]]
name = "regex"
version = "1.5.4"

[[package]]
name = "serde"
version = "1.0.210"
"#,
        )
        .unwrap();

        let report = scan_workspace_oss_vulnerabilities(ws.path(), None, true)
            .await
            .unwrap();
        assert_eq!(report.manifests_scanned.len(), 2);
        assert!(report.dependencies_checked >= 4);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.package == "lodash" && f.advisory_id == "CVE-2021-23337")
        );
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.package == "regex" && f.advisory_id == "CVE-2022-24713")
        );
        // Safe express 4.21.1 must not be flagged
        assert!(!report.findings.iter().any(|f| f.package == "express"));
    }
}
