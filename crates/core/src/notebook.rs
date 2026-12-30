//! Writes study notes into Obsidian Markdown files.
//!
//! course-forge only owns the text between two markers. Everything above and
//! below them is yours and is copied back exactly as it was. If the markers look
//! wrong (one missing, or more than one pair) nothing is written.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

const START: &str = "<!-- courseforge:managed:start -->";
const END: &str = "<!-- courseforge:managed:end -->";

#[derive(Debug, Error)]
pub enum NotebookError {
    #[error("IO error: {0}")]
    Io(#[from] io::Error),
    #[error("{0}: the courseforge markers are damaged, so the file was left alone")]
    BadMarkers(PathBuf),
    #[error("note content cannot contain a courseforge marker")]
    MarkerInContent,
}

/// One `## Heading` and the text under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub content: String,
}

/// The parts of a file: your text, our block, your text.
struct Parts<'a> {
    before: &'a str,
    managed: &'a str,
    after: &'a str,
}

/// Split a file around the markers. `Ok(None)` means it has no markers yet.
/// Returns `Err(())` if they are unpaired, repeated or out of order.
fn split(text: &str) -> Result<Option<Parts<'_>>, ()> {
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    let mut offset = 0;
    // `split_inclusive` keeps line endings, so offsets stay exact.
    for line in text.split_inclusive('\n') {
        let marker = line.trim_start_matches('\u{feff}').trim_end();
        if marker == START {
            starts.push((offset, offset + line.len()));
        } else if marker == END {
            ends.push((offset, offset + line.len()));
        }
        offset += line.len();
    }

    match (starts.as_slice(), ends.as_slice()) {
        ([], []) => Ok(None),
        (&[(start, body)], &[(end, after)]) if start < end => Ok(Some(Parts {
            before: &text[..start],
            managed: &text[body..end],
            after: &text[after..],
        })),
        _ => Err(()),
    }
}

/// Read the file, treating one that doesn't exist as empty.
fn read_or_empty(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// The sections currently in the managed block.
pub fn read_sections(path: &Path) -> Result<Vec<Section>, NotebookError> {
    let text = read_or_empty(path)?;
    let parts = split(&text).map_err(|()| NotebookError::BadMarkers(path.into()))?;
    let Some(parts) = parts else {
        return Ok(Vec::new());
    };

    let mut sections: Vec<Section> = Vec::new();
    for line in parts.managed.lines() {
        if let Some(name) = line.strip_prefix("## ") {
            sections.push(Section {
                name: name.trim().to_string(),
                content: String::new(),
            });
        } else if let Some(section) = sections.last_mut() {
            section.content.push_str(line);
            section.content.push('\n');
        }
    }
    for section in &mut sections {
        section.content = section.content.trim().to_string();
    }
    Ok(sections)
}

/// Replace the managed block with `sections`. The rest of the file is read from
/// disk at this moment, so your latest edits are kept.
pub fn write_sections(path: &Path, sections: &[Section]) -> Result<(), NotebookError> {
    let mut block = format!("{START}\n");
    for section in sections {
        if [&section.name, &section.content]
            .iter()
            .any(|text| text.contains(START) || text.contains(END))
        {
            return Err(NotebookError::MarkerInContent);
        }
        block.push_str(&format!("## {}\n\n{}\n\n", section.name, section.content));
    }
    block.push_str(END);
    block.push('\n');

    let text = read_or_empty(path)?;
    let updated = match split(&text).map_err(|()| NotebookError::BadMarkers(path.into()))? {
        Some(parts) => format!("{}{block}{}", parts.before, parts.after),
        // No block yet: add ours at the end.
        None if text.is_empty() => block,
        None => format!("{}\n\n{block}", text.trim_end_matches('\n')),
    };
    fs::write(path, updated)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(name: &str, content: &str) -> Section {
        Section {
            name: name.into(),
            content: content.into(),
        }
    }

    #[test]
    fn your_text_is_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("n.md");
        let before = "# Mine\r\nabove\n\n";
        let after = "\nbelow, no newline at the end";
        fs::write(&path, format!("{before}{START}\nold\n{END}\n{after}")).unwrap();

        let new = [section("A", "one"), section("Empty", "")];
        write_sections(&path, &new).unwrap();
        write_sections(&path, &new).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(&format!("{before}{START}\n")), "{text:?}");
        assert!(text.ends_with(&format!("{END}\n{after}")), "{text:?}");
        assert_eq!(read_sections(&path).unwrap(), new);
    }

    #[test]
    fn a_note_without_markers_keeps_everything() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("n.md");
        fs::write(&path, "my note\n").unwrap();
        write_sections(&path, &[section("A", "one")]).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with("my note\n\n")
        );
    }

    #[test]
    fn damaged_markers_stop_the_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("n.md");
        let damaged = format!("keep\n{START}\nno end marker\n");
        fs::write(&path, &damaged).unwrap();
        assert!(write_sections(&path, &[]).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
    }
}
