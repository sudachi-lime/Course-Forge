//! Degree packs: user-supplied JSON describing courses and topics.
//!
//! Packs are untrusted input. IDs and course codes will later become file
//! names, and titles will be written into Markdown, so both are restricted.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SCHEMA_VERSION: u32 = 1;
const MAX_SLUG_LEN: usize = 64;
const MAX_TITLE_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DegreePack {
    pub schema_version: u32,
    pub id: String,
    pub title: String,
    pub courses: Vec<Course>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Course {
    pub code: String,
    pub title: String,
    pub topics: Vec<Topic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Topic {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Error)]
pub enum PackError {
    #[error("could not read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid pack JSON: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("unsupported schema_version {0}, expected {SCHEMA_VERSION}")]
    UnsupportedSchema(u32),
    #[error("{field}: invalid identifier {value:?} (use A-Z, a-z, 0-9, '-' or '_')")]
    InvalidSlug { field: String, value: String },
    #[error("{field}: must be 1-{MAX_TITLE_LEN} characters on one line without HTML comments")]
    InvalidTitle { field: String },
    #[error("{field}: needs at least one entry")]
    Empty { field: String },
    #[error("{field}: duplicate identifier {value:?}")]
    Duplicate { field: String, value: String },
}

impl DegreePack {
    /// Parse and validate. Prefer this over deserializing directly.
    pub fn from_json(json: &str) -> Result<Self, PackError> {
        // Tolerate the byte-order mark some Windows editors write.
        let pack: Self = serde_json::from_str(json.trim_start_matches('\u{feff}'))?;
        pack.validate()?;
        Ok(pack)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, PackError> {
        let path = path.as_ref();
        let json = fs::read_to_string(path).map_err(|source| PackError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_json(&json)
    }

    pub fn validate(&self) -> Result<(), PackError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(PackError::UnsupportedSchema(self.schema_version));
        }
        check_slug("id", &self.id)?;
        check_title("title", &self.title)?;
        if self.courses.is_empty() {
            return Err(PackError::Empty {
                field: "courses".into(),
            });
        }

        let mut codes = HashSet::new();
        for (i, course) in self.courses.iter().enumerate() {
            let at = format!("courses[{i}]");
            check_slug(&format!("{at}.code"), &course.code)?;
            check_title(&format!("{at}.title"), &course.title)?;
            check_unique(&mut codes, &format!("{at}.code"), &course.code)?;
            if course.topics.is_empty() {
                return Err(PackError::Empty {
                    field: format!("{at}.topics"),
                });
            }

            let mut topic_ids = HashSet::new();
            for (j, topic) in course.topics.iter().enumerate() {
                let at = format!("{at}.topics[{j}]");
                check_slug(&format!("{at}.id"), &topic.id)?;
                check_title(&format!("{at}.title"), &topic.title)?;
                check_unique(&mut topic_ids, &format!("{at}.id"), &topic.id)?;
            }
        }
        Ok(())
    }
}

/// Device names Windows will not allow as file names.
fn is_windows_reserved(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            upper
                .strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
        })
}

pub(crate) fn check_slug(field: &str, value: &str) -> Result<(), PackError> {
    let ok = !value.is_empty()
        && value.len() <= MAX_SLUG_LEN
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !is_windows_reserved(value);
    if ok {
        Ok(())
    } else {
        Err(PackError::InvalidSlug {
            field: field.into(),
            value: value.into(),
        })
    }
}

fn check_title(field: &str, value: &str) -> Result<(), PackError> {
    let ok = !value.trim().is_empty()
        && value.chars().count() <= MAX_TITLE_LEN
        && !value.chars().any(char::is_control)
        // Would otherwise be able to forge courseforge:managed markers.
        && !value.contains("<!--")
        && !value.contains("-->");
    if ok {
        Ok(())
    } else {
        Err(PackError::InvalidTitle {
            field: field.into(),
        })
    }
}

/// Case-insensitive, because Windows file names are.
fn check_unique(seen: &mut HashSet<String>, field: &str, value: &str) -> Result<(), PackError> {
    if seen.insert(value.to_ascii_lowercase()) {
        Ok(())
    } else {
        Err(PackError::Duplicate {
            field: field.into(),
            value: value.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../packs/example-degree-pack.json");

    fn example() -> DegreePack {
        DegreePack::from_json(EXAMPLE).expect("shipped example must be valid")
    }

    #[test]
    fn shipped_example_is_valid_and_round_trips() {
        let pack = example();
        let json = serde_json::to_string(&pack).unwrap();
        assert_eq!(DegreePack::from_json(&json).unwrap(), pack);
    }

    #[test]
    fn byte_order_mark_is_accepted() {
        assert!(DegreePack::from_json(&format!("\u{feff}{EXAMPLE}")).is_ok());
    }

    #[test]
    fn unknown_schema_version_is_rejected() {
        let mut pack = example();
        pack.schema_version = 2;
        assert!(matches!(
            pack.validate(),
            Err(PackError::UnsupportedSchema(2))
        ));
    }

    #[test]
    fn unknown_field_is_rejected() {
        let json = EXAMPLE.replacen('{', r#"{"answers": [],"#, 1);
        assert!(matches!(
            DegreePack::from_json(&json),
            Err(PackError::Parse(_))
        ));
    }

    #[test]
    fn unsafe_identifiers_are_rejected() {
        let long = "a".repeat(MAX_SLUG_LEN + 1);
        for bad in [
            "", "..", "../etc", "a/b", "a\\b", "a b", "con", "LPT1", &long,
        ] {
            let mut pack = example();
            pack.courses[0].code = bad.into();
            assert!(
                matches!(pack.validate(), Err(PackError::InvalidSlug { .. })),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn unsafe_titles_are_rejected() {
        for bad in ["  ", "two\nlines", "<!-- courseforge:managed:end -->"] {
            let mut pack = example();
            pack.courses[0].topics[0].title = bad.into();
            assert!(
                matches!(pack.validate(), Err(PackError::InvalidTitle { .. })),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn empty_lists_are_rejected() {
        let mut pack = example();
        pack.courses[0].topics.clear();
        assert!(matches!(pack.validate(), Err(PackError::Empty { .. })));
        pack.courses.clear();
        assert!(matches!(pack.validate(), Err(PackError::Empty { .. })));
    }

    #[test]
    fn duplicates_are_rejected_ignoring_case() {
        let mut pack = example();
        let mut copy = pack.courses[0].clone();
        copy.code = copy.code.to_lowercase();
        pack.courses.push(copy);
        assert!(matches!(pack.validate(), Err(PackError::Duplicate { .. })));

        let mut pack = example();
        let copy = pack.courses[0].topics[0].clone();
        pack.courses[0].topics.push(copy);
        assert!(matches!(pack.validate(), Err(PackError::Duplicate { .. })));
    }

    #[test]
    fn missing_file_reports_path() {
        let err = DegreePack::load("no-such-pack.json").unwrap_err();
        assert!(matches!(err, PackError::Read { .. }));
    }
}
