//! Attempt-first study gate.
//!
//! What this guarantees: a [`GatedRequest`] can only be built by
//! [`enforce_study_gate`]. Any code that talks to an AI provider must accept
//! `&GatedRequest`, never `&StudyRequest`.
//!
//! What this cannot guarantee: that the attempt is honest, or that the text is
//! not graded work. [`WorkContext`] is self-declared, and the word checks only
//! stop empty, trivial, or pasted-back attempts.
//!
//! There is deliberately no way to build a `GatedRequest` directly:
//!
//! ```compile_fail
//! use course_forge_core::policy::{GatedRequest, StudyMode};
//!
//! let _ = GatedRequest {
//!     mode: StudyMode::ConceptCheck,
//!     context: course_forge_core::policy::WorkContext::Practice,
//!     prompt: String::new(),
//!     attempt: String::new(),
//! };
//! ```

use std::collections::HashSet;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Supported study activities. There is intentionally no homework-solving mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudyMode {
    SocraticQuiz,
    NoteOrganize,
    ConceptCheck,
    DraftCritique,
}

impl StudyMode {
    /// Minimum words in an attempt. These are starting heuristics, not
    /// research-backed thresholds.
    pub const fn min_attempt_words(self) -> usize {
        match self {
            Self::SocraticQuiz => 5,
            Self::ConceptCheck => 10,
            Self::NoteOrganize => 20,
            Self::DraftCritique => 50,
        }
    }

    /// Every mode, for menus and tests.
    pub const ALL: [Self; 4] = [
        Self::SocraticQuiz,
        Self::NoteOrganize,
        Self::ConceptCheck,
        Self::DraftCritique,
    ];

    /// Stable name used by serde, the CLI and the database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SocraticQuiz => "socratic_quiz",
            Self::NoteOrganize => "note_organize",
            Self::ConceptCheck => "concept_check",
            Self::DraftCritique => "draft_critique",
        }
    }
}

impl FromStr for StudyMode {
    type Err = UnknownName;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|m| m.as_str() == s)
            .ok_or_else(|| UnknownName(s.into()))
    }
}

/// What the student says the material is. No `Default`: callers must ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkContext {
    Practice,
    GradedAssignment,
    LiveAssessment,
}

impl WorkContext {
    pub const fn allows(self, mode: StudyMode) -> bool {
        // Graded work only gets help that reviews what you already wrote.
        match self {
            Self::Practice => true,
            Self::GradedAssignment => {
                matches!(mode, StudyMode::ConceptCheck | StudyMode::DraftCritique)
            }
            Self::LiveAssessment => false,
        }
    }

    /// Every context, for menus and tests.
    pub const ALL: [Self; 3] = [Self::Practice, Self::GradedAssignment, Self::LiveAssessment];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Practice => "practice",
            Self::GradedAssignment => "graded_assignment",
            Self::LiveAssessment => "live_assessment",
        }
    }
}

impl FromStr for WorkContext {
    type Err = UnknownName;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .ok_or_else(|| UnknownName(s.into()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown value {0:?}")]
pub struct UnknownName(pub String);

/// Untrusted input from a CLI or web form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyRequest {
    pub mode: StudyMode,
    pub context: WorkContext,
    /// The topic or question being studied.
    pub prompt: String,
    /// The student's own work, written before any help.
    pub attempt: String,
}

/// A request that passed the gate. Fields are private and it does not
/// implement `Deserialize`, so it cannot be forged from JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatedRequest {
    mode: StudyMode,
    context: WorkContext,
    prompt: String,
    attempt: String,
}

impl GatedRequest {
    pub fn mode(&self) -> StudyMode {
        self.mode
    }

    /// Needed downstream: graded work must get more restricted help.
    pub fn context(&self) -> WorkContext {
        self.context
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    pub fn attempt(&self) -> &str {
        &self.attempt
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PolicyError {
    #[error("enter a topic or question")]
    EmptyPrompt,
    #[error("write your own attempt first")]
    MissingAttempt,
    #[error("attempt too short: {found} words, need at least {required}")]
    AttemptTooShort { found: usize, required: usize },
    #[error(
        "attempt mostly repeats the prompt or itself: {found} new words, need at least {required}"
    )]
    NotOwnWork { found: usize, required: usize },
    #[error("no help is available during a live assessment")]
    LiveAssessment,
    #[error("{mode:?} is not allowed for graded work")]
    ModeNotAllowedForGradedWork { mode: StudyMode },
}

/// Lowercased words, ignoring punctuation, so "TCP," and "tcp" match.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The one way to get a [`GatedRequest`]. Checks, in order: is help allowed
/// at all, is there a topic, and did the student put in real effort.
pub fn enforce_study_gate(request: StudyRequest) -> Result<GatedRequest, PolicyError> {
    let StudyRequest {
        mode,
        context,
        prompt,
        attempt,
    } = request;

    // Context first: a live assessment is refused whatever else was typed.
    if !context.allows(mode) {
        return Err(match context {
            WorkContext::LiveAssessment => PolicyError::LiveAssessment,
            _ => PolicyError::ModeNotAllowedForGradedWork { mode },
        });
    }

    let prompt_words: HashSet<String> = words(&prompt).into_iter().collect();
    if prompt_words.is_empty() {
        return Err(PolicyError::EmptyPrompt);
    }

    let attempt_words = words(&attempt);
    if attempt_words.is_empty() {
        return Err(PolicyError::MissingAttempt);
    }

    let required = mode.min_attempt_words();
    if attempt_words.len() < required {
        return Err(PolicyError::AttemptTooShort {
            found: attempt_words.len(),
            required,
        });
    }

    // Distinct words the student added beyond the prompt.
    let new_words = attempt_words
        .iter()
        .filter(|w| !prompt_words.contains(*w))
        .collect::<HashSet<_>>()
        .len();
    let required_new = required.div_ceil(2);
    if new_words < required_new {
        return Err(PolicyError::NotOwnWork {
            found: new_words,
            required: required_new,
        });
    }

    Ok(GatedRequest {
        mode,
        context,
        prompt,
        attempt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_MODES: [StudyMode; 4] = [
        StudyMode::SocraticQuiz,
        StudyMode::NoteOrganize,
        StudyMode::ConceptCheck,
        StudyMode::DraftCritique,
    ];

    /// `n` distinct words that do not appear in the test prompt.
    fn distinct(n: usize) -> String {
        (0..n)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn request(mode: StudyMode, context: WorkContext, attempt: &str) -> StudyRequest {
        StudyRequest {
            mode,
            context,
            prompt: "Explain the TCP three way handshake".into(),
            attempt: attempt.into(),
        }
    }

    fn practice(mode: StudyMode, attempt: &str) -> Result<GatedRequest, PolicyError> {
        enforce_study_gate(request(mode, WorkContext::Practice, attempt))
    }

    #[test]
    fn every_mode_enforces_its_exact_minimum() {
        for mode in ALL_MODES {
            let min = mode.min_attempt_words();
            assert!(practice(mode, &distinct(min)).is_ok(), "{mode:?}");
            assert_eq!(
                practice(mode, &distinct(min - 1)),
                Err(PolicyError::AttemptTooShort {
                    found: min - 1,
                    required: min
                })
            );
        }
    }

    #[test]
    fn blank_or_punctuation_only_attempt_is_missing() {
        for attempt in ["", "   \n\t", "... ??? !!!"] {
            assert_eq!(
                practice(StudyMode::ConceptCheck, attempt),
                Err(PolicyError::MissingAttempt)
            );
        }
    }

    #[test]
    fn blank_prompt_is_rejected() {
        let mut r = request(
            StudyMode::ConceptCheck,
            WorkContext::Practice,
            &distinct(10),
        );
        r.prompt = "  ?  ".into();
        assert_eq!(enforce_study_gate(r), Err(PolicyError::EmptyPrompt));
    }

    #[test]
    fn pasting_the_prompt_back_is_rejected() {
        let pasted = "explain the TCP three-way handshake! Explain the TCP three way handshake.";
        assert!(matches!(
            practice(StudyMode::ConceptCheck, pasted),
            Err(PolicyError::NotOwnWork { found: 0, .. })
        ));
    }

    #[test]
    fn repeated_filler_is_rejected() {
        assert!(matches!(
            practice(StudyMode::ConceptCheck, &"idk ".repeat(30)),
            Err(PolicyError::NotOwnWork { found: 1, .. })
        ));
    }

    #[test]
    fn live_assessment_refuses_every_mode() {
        for mode in ALL_MODES {
            let r = request(mode, WorkContext::LiveAssessment, &distinct(60));
            assert_eq!(enforce_study_gate(r), Err(PolicyError::LiveAssessment));
        }
    }

    #[test]
    fn graded_work_allows_only_check_and_critique() {
        for mode in ALL_MODES {
            let r = request(mode, WorkContext::GradedAssignment, &distinct(60));
            let allowed = matches!(mode, StudyMode::ConceptCheck | StudyMode::DraftCritique);
            assert_eq!(enforce_study_gate(r).is_ok(), allowed, "{mode:?}");
        }
    }

    #[test]
    fn names_match_serde_and_parse_back() {
        for mode in StudyMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{}\"", mode.as_str()));
            assert_eq!(mode.as_str().parse(), Ok(mode));
        }
        for context in WorkContext::ALL {
            let json = serde_json::to_string(&context).unwrap();
            assert_eq!(json, format!("\"{}\"", context.as_str()));
            assert_eq!(context.as_str().parse(), Ok(context));
        }
        assert!("homework_solve".parse::<StudyMode>().is_err());
    }

    #[test]
    fn gated_request_keeps_its_context() {
        let r = request(
            StudyMode::ConceptCheck,
            WorkContext::GradedAssignment,
            &distinct(10),
        );
        let gated = enforce_study_gate(r).unwrap();
        assert_eq!(gated.context(), WorkContext::GradedAssignment);
    }

    #[test]
    fn there_is_no_homework_solve_mode() {
        for name in ["\"homework_solve\"", "\"HomeworkSolve\""] {
            assert!(serde_json::from_str::<StudyMode>(name).is_err());
        }
    }

    #[test]
    fn request_requires_context_and_rejects_unknown_fields() {
        let no_context = r#"{"mode":"concept_check","prompt":"p","attempt":"a"}"#;
        assert!(serde_json::from_str::<StudyRequest>(no_context).is_err());

        let extra = r#"{"mode":"concept_check","context":"practice","prompt":"p","attempt":"a","skip_gate":true}"#;
        assert!(serde_json::from_str::<StudyRequest>(extra).is_err());
    }
}
