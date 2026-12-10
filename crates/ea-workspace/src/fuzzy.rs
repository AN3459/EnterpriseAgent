use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
pub use xai_fuzzy_file_search::{
    FuzzyFileMatcher, FuzzyFileMatcherDaemon, FuzzyMatchResult, FuzzyMatcherStatus,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFuzzyMatch {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub score: u32,
    pub indices: Vec<u32>,
}

/// Runs a bounded-latency fuzzy file search over `workspace_root` using `xai-fuzzy-file-search`.
pub fn search_workspace_files(
    workspace_root: &Path,
    query: &str,
    limit: usize,
    dirs_only: bool,
) -> Vec<WorkspaceFuzzyMatch> {
    let limit = limit.clamp(1, 200);
    let mut matcher = FuzzyFileMatcher::new(workspace_root);
    matcher.restart_walk();
    matcher.set_query(query.trim(), dirs_only);

    let deadline = Instant::now() + Duration::from_millis(800);
    while Instant::now() < deadline {
        let status = matcher.tick(15);
        if status.done {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    matcher
        .get_top_k(limit)
        .into_iter()
        .map(|m| {
            let path = m.path.to_string();
            let name = Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            WorkspaceFuzzyMatch {
                path,
                name,
                is_dir: m.is_dir,
                score: m.score,
                indices: m.indices,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_search_finds_nested_files_and_supports_empty_browse() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/utils")).unwrap();
        std::fs::write(dir.path().join("README.md"), "# Hi\n").unwrap();
        std::fs::write(dir.path().join("src/utils/invoice_parser.rs"), "fn parse() {}\n").unwrap();

        let browse = search_workspace_files(dir.path(), "", 20, false);
        assert!(browse.iter().any(|m| m.path == "README.md"));

        let hits = search_workspace_files(dir.path(), "invpars", 10, false);
        assert!(
            hits.iter().any(|m| m.path.ends_with("invoice_parser.rs")),
            "expected invoice_parser.rs in hits: {hits:?}"
        );
    }
}
