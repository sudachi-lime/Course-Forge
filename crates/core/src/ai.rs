//! The interface an AI helper has to implement.
//!
//! No real model is connected yet. An Ollama provider belongs here: it would
//! implement [`AiProvider`] and make an HTTP call. Because `feedback` only
//! accepts a [`GatedRequest`], no provider can be asked for help before the
//! student has made an attempt.

use thiserror::Error;

use crate::policy::GatedRequest;

#[derive(Debug, Error)]
pub enum AiError {
    #[error("AI provider error: {0}")]
    Provider(String),
}

#[async_trait::async_trait]
pub trait AiProvider: Send + Sync {
    /// Questions and hints about the student's attempt, never the answer.
    async fn feedback(&self, request: &GatedRequest) -> Result<String, AiError>;

    /// Short name, for showing where feedback came from.
    fn name(&self) -> &'static str;
}

/// A canned reply, for tests. It never pretends to be a real model.
pub struct MockAiProvider;

#[async_trait::async_trait]
impl AiProvider for MockAiProvider {
    async fn feedback(&self, request: &GatedRequest) -> Result<String, AiError> {
        Ok(format!(
            "(test reply) What part of \"{}\" are you least sure about?",
            request.prompt()
        ))
    }

    fn name(&self) -> &'static str {
        "mock"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{StudyMode, StudyRequest, WorkContext, enforce_study_gate};

    #[tokio::test]
    async fn mock_replies_to_a_gated_request() {
        let request = enforce_study_gate(StudyRequest {
            mode: StudyMode::SocraticQuiz,
            context: WorkContext::Practice,
            prompt: "TCP".into(),
            attempt: "it opens connections with messages".into(),
        })
        .unwrap();
        assert!(
            MockAiProvider
                .feedback(&request)
                .await
                .unwrap()
                .contains("TCP")
        );
    }
}
