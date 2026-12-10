//! Decoupled memory algorithmic core (chunking, query expansion, MMR diversity re-ranking,
//! schema & observation helpers, and Dream consolidation file locks).
//! Zero `~/.grok` implicit IO — callers supply explicit paths and preserve multi-tenant RBAC.

#![allow(dead_code)]

use serde::{Deserialize, Serialize};

pub mod chunker;
pub mod dream_lock;
pub mod mmr;
pub mod observation;
pub mod query_expansion;
pub mod schema;
pub mod text_utils;

/// Chunking parameters for markdown memory indexing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryIndexConfig {
    pub max_chunk_chars: usize,
    pub chunk_overlap_chars: usize,
}

impl Default for MemoryIndexConfig {
    fn default() -> Self {
        Self {
            max_chunk_chars: 1600,
            chunk_overlap_chars: 320,
        }
    }
}

/// Maximal Marginal Relevance (MMR) re-ranking configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MmrConfig {
    pub enabled: bool,
    pub lambda: f64,
}

impl Default for MmrConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            lambda: 0.7,
        }
    }
}

/// Ranked memory search result compatible with `mmr::mmr_rerank`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub chunk_id: String,
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub score: f64,
    pub snippet: String,
    pub source: String,
    pub created_at: i64,
}
