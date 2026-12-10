use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
pub use xai_codebase_graph::{
    IndexBuilder, IndexError, IndexStats, Location, NavigationError, NavigationResult, Navigator,
    ScopeGraphIndex,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolHit {
    pub symbol: String,
    pub path: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoStatusSummary {
    pub is_git_repo: bool,
    pub tracked_files: usize,
    pub dirty_entries: Vec<String>,
    pub thread_limit: usize,
}

/// Codebase graph facade built on `xai-codebase-graph` (Tree-sitter) + `xai-gix-status`.
pub struct WorkspaceCodeGraph {
    navigator: Navigator,
}

impl WorkspaceCodeGraph {
    pub fn build(workspace_root: &Path) -> Result<Self, IndexError> {
        let index = IndexBuilder::new()
            .with_threads(xai_gix_status::compute_gix_status_thread_limit())
            .build(workspace_root)?;
        Ok(Self {
            navigator: Navigator::new(Arc::new(index)),
        })
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        self.navigator.index().stats()
    }

    pub fn find_definitions(&self, symbol: &str) -> Vec<SymbolHit> {
        self.navigator
            .index()
            .find_definitions_smart(symbol, None, None)
            .into_iter()
            .map(|(path, line)| SymbolHit {
                symbol: symbol.to_string(),
                path,
                line,
            })
            .collect()
    }

    pub fn find_references(&self, symbol: &str) -> Vec<SymbolHit> {
        self.navigator
            .index()
            .find_references_smart(symbol, None, None)
            .into_iter()
            .map(|(sym, path, line)| SymbolHit {
                symbol: sym,
                path,
                line,
            })
            .collect()
    }

    pub fn goto_definition(
        &self,
        file_path: &Path,
        row: usize,
        col: usize,
    ) -> Result<NavigationResult, NavigationError> {
        self.navigator.goto_definition(file_path, row, col)
    }

    pub fn goto_references(
        &self,
        file_path: &Path,
        row: usize,
        col: usize,
        include_definition: bool,
    ) -> Result<NavigationResult, NavigationError> {
        self.navigator
            .goto_references(file_path, row, col, include_definition)
    }
}

/// Computes a thread-budgeted Git repository status summary using `gix` + `xai-gix-status`.
pub fn inspect_repo_status_budgeted(workspace_root: &Path) -> RepoStatusSummary {
    let thread_limit = xai_gix_status::compute_gix_status_thread_limit();
    let Ok(repo) = gix::discover(workspace_root) else {
        return RepoStatusSummary {
            is_git_repo: false,
            tracked_files: 0,
            dirty_entries: Vec::new(),
            thread_limit,
        };
    };

    let tracked_files = xai_fast_worktree::count_tracked_files(workspace_root).unwrap_or(0);
    let mut dirty_entries = Vec::new();
    if let Ok(platform) = repo.status(gix::progress::Discard) {
        let budgeted = xai_gix_status::with_budgeted_thread_limit(platform);
        if let Ok(iter) = budgeted.into_index_worktree_iter(Vec::<gix::bstr::BString>::new()) {
            for item in iter.flatten().take(200) {
                dirty_entries.push(item.rela_path().to_string());
            }
        }
    }

    RepoStatusSummary {
        is_git_repo: true,
        tracked_files,
        dirty_entries,
        thread_limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_graph_indexes_rust_definitions_and_references() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub fn compute_revenue(x: i32) -> i32 { x * 2 }\npub fn run() -> i32 { compute_revenue(21) }\n",
        )
        .unwrap();

        let graph = WorkspaceCodeGraph::build(dir.path()).unwrap();
        let defs = graph.find_definitions("compute_revenue");
        assert!(
            !defs.is_empty(),
            "expected definition for compute_revenue, stats={:?}",
            graph.stats()
        );
        let refs = graph.find_references("compute_revenue");
        assert!(
            !refs.is_empty(),
            "expected reference for compute_revenue"
        );
    }

    #[test]
    fn budgeted_gix_status_reports_tracked_and_dirty_files() {
        xai_test_utils::require_git!();
        let dir = tempfile::tempdir().unwrap();
        xai_test_utils::git::init_git_repo(dir.path());
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        xai_test_utils::git::git_commit_all(dir.path(), "init");
        std::fs::write(dir.path().join("a.txt"), "modified\n").unwrap();

        let summary = inspect_repo_status_budgeted(dir.path());
        assert!(summary.is_git_repo);
        assert_eq!(summary.tracked_files, 1);
        assert!(summary.thread_limit >= 1);
        assert!(
            summary.dirty_entries.iter().any(|e| e.contains("a.txt")),
            "expected a.txt in dirty_entries: {:?}",
            summary.dirty_entries
        );
    }
}
