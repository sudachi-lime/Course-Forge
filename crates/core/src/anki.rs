//! Sends queued card drafts to Anki through the AnkiConnect add-on.
//!
//! Cards are queued in SQLite first (see `db.rs`) and only leave the queue once
//! Anki says it added them. If anything goes wrong, the card stays put and you
//! can try again.

use std::time::Duration;

use serde_json::{Value, json};
use thiserror::Error;

use crate::db::{CardDraft, Database, DbError};

#[derive(Debug, Error)]
pub enum AnkiError {
    #[error("could not talk to Anki (is it running with AnkiConnect installed?): {0}")]
    Network(#[from] reqwest::Error),
    #[error("AnkiConnect said: {0}")]
    Api(String),
    #[error("unexpected reply from AnkiConnect")]
    InvalidResponse,
    #[error(transparent)]
    Database(#[from] DbError),
}

/// What happened during a sync.
#[derive(Debug, Default)]
pub struct SyncReport {
    /// Cards Anki accepted.
    pub pushed: usize,
    /// Cards Anki refused, with its reason. They are still in the queue.
    pub failed: Vec<(i64, String)>,
}

pub struct AnkiConnectClient {
    url: String,
    http: reqwest::Client,
}

impl AnkiConnectClient {
    pub fn new(url: impl Into<String>) -> Result<Self, AnkiError> {
        let http = reqwest::Client::builder()
            // Anki is local. A system-wide proxy must not get in the way.
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            url: url.into(),
            http,
        })
    }

    /// Call one AnkiConnect action and return its `result`.
    async fn call(&self, action: &str, params: Value) -> Result<Value, AnkiError> {
        let body = json!({ "action": action, "version": 6, "params": params });
        let mut reply: Value = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await?
            .json()
            .await?;

        match reply.get("error") {
            Some(Value::Null) => Ok(reply["result"].take()),
            Some(error) => Err(AnkiError::Api(
                error.as_str().unwrap_or("unknown error").to_string(),
            )),
            None => Err(AnkiError::InvalidResponse),
        }
    }

    /// Add one card to a deck named after its course.
    async fn add_card(&self, card: &CardDraft) -> Result<(), AnkiError> {
        // Does nothing if the deck already exists.
        self.call("createDeck", json!({ "deck": card.course_code }))
            .await?;

        let note = json!({
            "deckName": card.course_code,
            "modelName": "Basic",
            "fields": { "Front": to_html(&card.front), "Back": to_html(&card.back) },
            "tags": ["course-forge"],
            "options": { "duplicateScope": "deck" },
        });
        let result = self.call("addNote", json!({ "note": note })).await?;

        // Success is the new note's ID. Anything else is not success.
        result
            .as_u64()
            .map(|_| ())
            .ok_or(AnkiError::InvalidResponse)
    }
}

/// Anki fields are HTML. Escape them so `Vec<String>` shows up as typed.
fn to_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', "<br>")
}

/// Send every pending card. One refused card doesn't stop the others, but
/// losing the connection stops the whole run.
pub async fn sync_pending(
    db: &Database,
    client: &AnkiConnectClient,
) -> Result<SyncReport, AnkiError> {
    let mut report = SyncReport::default();
    for card in db.pending_cards()? {
        match client.add_card(&card).await {
            Ok(()) => {
                db.mark_card_pushed(card.id)?;
                report.pushed += 1;
            }
            Err(AnkiError::Api(reason)) => report.failed.push((card.id, reason)),
            Err(other) => return Err(other),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A stand-in for AnkiConnect that refuses any note mentioning "REFUSE".
    async fn fake_anki() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 1024];
                // The request is complete once its JSON body parses.
                loop {
                    let n = socket.read(&mut chunk).await.unwrap();
                    request.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request);
                    let body = text.split_once("\r\n\r\n").map(|(_, body)| body);
                    if n == 0 || body.is_some_and(|b| serde_json::from_str::<Value>(b).is_ok()) {
                        break;
                    }
                }
                let reply = if String::from_utf8_lossy(&request).contains("REFUSE") {
                    r#"{"result":null,"error":"cannot create note"}"#
                } else {
                    r#"{"result":1,"error":null}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        url
    }

    #[tokio::test]
    async fn only_accepted_cards_leave_the_queue() {
        let db = Database::open_in_memory().unwrap();
        db.add_card_draft("C1", "good", "a").unwrap();
        let refused = db.add_card_draft("C1", "REFUSE", "a").unwrap();

        let client = AnkiConnectClient::new(fake_anki().await).unwrap();
        let report = sync_pending(&db, &client).await.unwrap();

        assert_eq!(report.pushed, 1);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(db.pending_cards().unwrap()[0].id, refused);
    }

    #[tokio::test]
    async fn unreachable_anki_changes_nothing() {
        let db = Database::open_in_memory().unwrap();
        db.add_card_draft("C1", "q", "a").unwrap();

        // Port 1 has nothing listening.
        let client = AnkiConnectClient::new("http://127.0.0.1:1").unwrap();
        assert!(sync_pending(&db, &client).await.is_err());
        assert_eq!(db.pending_cards().unwrap().len(), 1);
    }

    #[test]
    fn card_text_is_escaped() {
        assert_eq!(to_html("a<b>\n&"), "a&lt;b&gt;<br>&amp;");
    }
}
