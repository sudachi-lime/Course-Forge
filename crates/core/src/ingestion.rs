//! Brings a local text or Markdown file into the database.
//!
//! The same text is only stored once, recognised by its SHA-256 hash. Citations
//! are picked out with simple patterns, so expect some misses.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::db::{Database, DbError};

#[derive(Debug, Error)]
pub enum IngestionError {
    #[error("could not read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Database(#[from] DbError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    pub text: String,
    /// "footnote", "author_year" or "url".
    pub kind: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ingested {
    New { citations: usize },
    Duplicate,
}

/// Read a UTF-8 file and save it, along with any citations found in it.
pub fn ingest_file(db: &Database, path: &Path) -> Result<Ingested, IngestionError> {
    let content = fs::read_to_string(path).map_err(|source| IngestionError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let hash = format!("{:x}", Sha256::digest(content.as_bytes()));
    let citations = extract_citations(&content);

    let added = db.insert_content(&hash, &content, &path.to_string_lossy(), &citations)?;
    Ok(if added {
        Ingested::New {
            citations: citations.len(),
        }
    } else {
        Ingested::Duplicate
    })
}

/// Find `[^1]` footnotes, `(Author, 2020)` or `[Author, 2020]` references,
/// and web links.
pub fn extract_citations(content: &str) -> Vec<Citation> {
    // Compiled once, the first time they're needed.
    static PATTERNS: LazyLock<[(&str, Regex); 3]> = LazyLock::new(|| {
        [
            ("footnote", r"\[\^\d+\]"),
            (
                "author_year",
                r"\([^()\n]+,\s*\d{4}\)|\[[^\[\]\n]+,\s*\d{4}\]",
            ),
            // Stops before brackets and trailing punctuation.
            ("url", r#"https?://[^\s<>()\[\]"']*[^\s<>()\[\]"'.,;:]"#),
        ]
        .map(|(kind, pattern)| (kind, Regex::new(pattern).expect("pattern is valid")))
    });

    PATTERNS
        .iter()
        .flat_map(|(kind, re)| {
            re.find_iter(content).map(|found| Citation {
                text: found.as_str().to_string(),
                kind,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_each_kind_of_citation() {
        let text = "A[^1] (Smith, 2020) [Lee, 2019] see https://example.com/a.";
        let found: Vec<_> = extract_citations(text)
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(
            found,
            [
                "[^1]",
                "(Smith, 2020)",
                "[Lee, 2019]",
                "https://example.com/a"
            ]
        );
    }

    #[test]
    fn a_file_is_only_stored_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.md");
        fs::write(&file, "see [^1]").unwrap();
        let db = Database::open_in_memory().unwrap();

        assert_eq!(
            ingest_file(&db, &file).unwrap(),
            Ingested::New { citations: 1 }
        );
        assert_eq!(ingest_file(&db, &file).unwrap(), Ingested::Duplicate);
    }
}
