//! Feedback from a local model through Ollama.
//!
//! A provider only accepts a [`GatedRequest`], so no model can be asked for
//! help before the student has made an attempt. The instructions below ask the
//! model not to hand over answers, but a model can ignore instructions, so
//! treat that as strong guidance rather than a guarantee.

use std::time::Duration;

use serde_json::{Value, json};
use thiserror::Error;

use crate::config::OllamaSettings;
use crate::policy::{GatedRequest, StudyMode, WorkContext};

#[derive(Debug, Error)]
pub enum AiError {
    #[error("could not reach Ollama (is it running?): {0}")]
    Network(#[from] reqwest::Error),
    #[error("Ollama said: {0}")]
    Provider(String),
    #[error("Ollama sent an empty or unreadable reply")]
    InvalidResponse,
}

#[async_trait::async_trait]
pub trait AiProvider: Send + Sync {
    /// Questions and hints about the student's attempt, never the answer.
    async fn feedback(&self, request: &GatedRequest) -> Result<String, AiError>;

    /// The model's name, for showing where feedback came from.
    fn name(&self) -> &str;
}

/// What the model is told before it sees the attempt.
fn instructions(mode: StudyMode, context: WorkContext) -> String {
    let task = match mode {
        StudyMode::Quiz => {
            "The student answered a topic in their own words. Say what is right, point out \
             what is wrong or missing, then ask one follow-up question."
        }
        StudyMode::NoteOrganize => {
            "The student shared their notes. Suggest how to group and order them, and name gaps."
        }
        StudyMode::ConceptCheck => {
            "The student explained a concept. Point out misunderstandings and ask a question \
             that would test the weakest part."
        }
        StudyMode::DraftCritique => {
            "The student shared a draft. Critique its clarity, accuracy and structure, \
             most important problem first."
        }
    };
    let limit = match context {
        WorkContext::GradedAssignment => {
            "This work will be graded. Do not rewrite it, supply wording, facts, code or \
             solutions. Only point to weak places and ask questions."
        }
        // A live assessment never gets this far: the gate refuses it.
        WorkContext::Practice | WorkContext::LiveAssessment => {
            "Do not write out the full answer. Give hints the student can follow up."
        }
    };
    format!(
        "You are a study coach. {task} {limit} Be honest and brief: under 200 words, plain text."
    )
}

pub struct OllamaProvider {
    url: String,
    model: String,
    http: reqwest::Client,
}

impl OllamaProvider {
    pub fn new(settings: &OllamaSettings) -> Result<Self, AiError> {
        let http = reqwest::Client::builder()
            .no_proxy()
            // Generous, because the first request has to load the model.
            .timeout(Duration::from_secs(180))
            .build()?;
        Ok(Self {
            url: format!("{}/api/chat", settings.url.trim_end_matches('/')),
            model: settings.model.clone(),
            http,
        })
    }
}

#[async_trait::async_trait]
impl AiProvider for OllamaProvider {
    async fn feedback(&self, request: &GatedRequest) -> Result<String, AiError> {
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": instructions(request.mode(), request.context()) },
                { "role": "user", "content": format!(
                    "Topic: {}\n\nMy attempt:\n{}", request.prompt(), request.attempt()
                ) },
            ],
            // One complete reply, without the model's hidden reasoning step.
            "stream": false,
            "think": false,
            "keep_alive": "10m",
            "options": { "num_ctx": 8192 },
        });

        let response = self.http.post(&self.url).json(&body).send().await?;
        let status = response.status();
        let reply: Value = response
            .json()
            .await
            .map_err(|_| AiError::InvalidResponse)?;

        // For example: the model has not been pulled yet.
        if let Some(error) = reply["error"].as_str() {
            return Err(AiError::Provider(error.to_string()));
        }
        match reply["message"]["content"].as_str().map(str::trim) {
            Some(text) if status.is_success() && !text.is_empty() => Ok(text.to_string()),
            _ => Err(AiError::InvalidResponse),
        }
    }

    fn name(&self) -> &str {
        &self.model
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{StudyRequest, enforce_study_gate};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn request(context: WorkContext) -> GatedRequest {
        enforce_study_gate(StudyRequest {
            mode: StudyMode::ConceptCheck,
            context,
            prompt: "TCP".into(),
            attempt: "it opens a reliable connection using three separate small messages".into(),
        })
        .unwrap()
    }

    /// A stand-in for Ollama that sends one fixed reply and returns what it got.
    async fn fake_ollama(
        status: &'static str,
        reply: &'static str,
    ) -> (OllamaSettings, tokio::task::JoinHandle<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let settings = OllamaSettings {
            url: format!("http://{}/", listener.local_addr().unwrap()),
            ..Default::default()
        };
        let seen = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            let body = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0, "request ended early");
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request);
                if let Some((_, body)) = text.split_once("\r\n\r\n")
                    && let Ok(json) = serde_json::from_str::<Value>(body)
                {
                    break json;
                }
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            body
        });
        (settings, seen)
    }

    #[tokio::test]
    async fn sends_the_attempt_and_reads_the_reply() {
        let (settings, seen) =
            fake_ollama("200 OK", r#"{"message":{"content":" Why three? "}}"#).await;
        let provider = OllamaProvider::new(&settings).unwrap();
        let reply = provider
            .feedback(&request(WorkContext::GradedAssignment))
            .await
            .unwrap();
        assert_eq!(reply, "Why three?");

        let sent = seen.await.unwrap();
        assert_eq!(sent["model"], "gemma4:12b");
        assert_eq!(sent["stream"], false);
        let messages = &sent["messages"];
        assert!(messages[0]["content"].as_str().unwrap().contains("graded"));
        assert!(
            messages[1]["content"]
                .as_str()
                .unwrap()
                .contains("three separate")
        );
    }

    #[tokio::test]
    async fn a_missing_model_is_explained() {
        let (settings, _seen) =
            fake_ollama("404 Not Found", r#"{"error":"model not found"}"#).await;
        let error = OllamaProvider::new(&settings)
            .unwrap()
            .feedback(&request(WorkContext::Practice))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("model not found"));
    }
}
