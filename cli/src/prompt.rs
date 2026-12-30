//! Asking questions in the terminal.
//!
//! Everything reads from and writes to what it is given, not the real terminal,
//! so the conversations can be tested.

use std::io::{self, BufRead, Write};

use course_forge_core::policy::{
    GatedRequest, PolicyError, StudyMode, StudyRequest, WorkContext, enforce_study_gate,
};

fn ended() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "stopped, nothing was saved")
}

/// One line of input. Ctrl-D (or Ctrl-Z on Windows) counts as giving up.
fn read_line(input: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Err(ended());
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// Ask until the answer isn't blank.
pub fn ask(input: &mut impl BufRead, out: &mut impl Write, question: &str) -> io::Result<String> {
    loop {
        write!(out, "{question}: ")?;
        out.flush()?;
        let answer = read_line(input)?.trim().to_string();
        if !answer.is_empty() {
            return Ok(answer);
        }
    }
}

/// Show a numbered menu. The number or the name both work.
fn choose<T: Copy>(
    input: &mut impl BufRead,
    out: &mut impl Write,
    title: &str,
    choices: &[(T, &str, &str)],
) -> io::Result<T> {
    writeln!(out, "{title}")?;
    for (number, (_, name, about)) in choices.iter().enumerate() {
        writeln!(out, "  {}) {name:<18} {about}", number + 1)?;
    }
    loop {
        let answer = ask(input, out, "Choose")?;
        let by_number = answer
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| choices.get(i));
        let found = by_number.or_else(|| choices.iter().find(|(_, name, _)| *name == answer));
        match found {
            Some((value, _, _)) => return Ok(*value),
            None => writeln!(out, "Enter a number from 1 to {}.", choices.len())?,
        }
    }
}

pub fn mode_help(mode: StudyMode) -> &'static str {
    match mode {
        StudyMode::Quiz => "answer a question in your own words",
        StudyMode::NoteOrganize => "sort out notes you wrote",
        StudyMode::ConceptCheck => "explain an idea to check it",
        StudyMode::DraftCritique => "review a draft you wrote",
    }
}

pub fn context_help(context: WorkContext) -> &'static str {
    match context {
        WorkContext::Practice => "studying on your own",
        WorkContext::GradedAssignment => "work that will be marked",
        WorkContext::LiveAssessment => "a test in progress (no help)",
    }
}

pub fn choose_mode(input: &mut impl BufRead, out: &mut impl Write) -> io::Result<StudyMode> {
    let choices = StudyMode::ALL.map(|m| (m, m.as_str(), mode_help(m)));
    choose(input, out, "What kind of session?", &choices)
}

pub fn choose_context(input: &mut impl BufRead, out: &mut impl Write) -> io::Result<WorkContext> {
    let choices = WorkContext::ALL.map(|c| (c, c.as_str(), context_help(c)));
    choose(input, out, "What is this for?", &choices)
}

/// Collect an attempt until it passes the gate. A short answer is never thrown
/// away: the reason is shown and you keep writing where you left off.
pub fn write_attempt(
    input: &mut impl BufRead,
    out: &mut impl Write,
    mut request: StudyRequest,
) -> Result<GatedRequest, Box<dyn std::error::Error>> {
    writeln!(
        out,
        "Write your attempt. Finish with a single \".\" on its own line."
    )?;
    loop {
        loop {
            let line = read_line(input)?;
            if line.trim() == "." {
                break;
            }
            request.attempt.push_str(&line);
            request.attempt.push('\n');
        }
        match enforce_study_gate(request.clone()) {
            Ok(gated) => return Ok(gated),
            Err(
                reason @ (PolicyError::MissingAttempt
                | PolicyError::AttemptTooShort { .. }
                | PolicyError::NotOwnWork { .. }),
            ) => writeln!(out, "{reason}. Add more, then \".\" again.")?,
            // Writing more cannot fix anything else.
            Err(other) => return Err(other.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_accepts_numbers_and_names() {
        let mut out = Vec::new();
        let mut input = "9\n0\n2\n".as_bytes();
        assert_eq!(
            choose_context(&mut input, &mut out).unwrap(),
            WorkContext::GradedAssignment
        );
        let mut input = "quiz\n".as_bytes();
        assert_eq!(choose_mode(&mut input, &mut out).unwrap(), StudyMode::Quiz);
    }

    fn quiz() -> StudyRequest {
        StudyRequest {
            mode: StudyMode::Quiz,
            context: WorkContext::Practice,
            prompt: "TCP".into(),
            attempt: String::new(),
        }
    }

    #[test]
    fn a_short_attempt_can_be_continued() {
        let mut out = Vec::new();
        let mut input = "it opens\n.\nconnections with messages\n.\n".as_bytes();
        let gated = write_attempt(&mut input, &mut out, quiz()).unwrap();
        assert_eq!(gated.attempt(), "it opens\nconnections with messages\n");
        assert!(String::from_utf8(out).unwrap().contains("too short"));
    }

    #[test]
    fn giving_up_saves_nothing() {
        let mut input = "no idea\n".as_bytes();
        assert!(write_attempt(&mut input, &mut Vec::new(), quiz()).is_err());
    }
}
