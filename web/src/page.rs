//! Builds the HTML. Everything that came from a person goes through [`escape`].

use std::fmt::Write;

use course_forge_core::db::{CardDraft, SessionSummary};
use course_forge_core::policy::{StudyMode, StudyRequest, WorkContext};

/// The banner at the top of the page.
pub struct Message {
    text: Option<String>,
    is_error: bool,
    feedback: Option<String>,
}

impl Message {
    pub fn notice(text: Option<&str>) -> Self {
        Self {
            text: text.map(str::to_string),
            is_error: false,
            feedback: None,
        }
    }

    pub fn with_feedback(mut self, feedback: Option<String>) -> Self {
        self.feedback = feedback;
        self
    }

    pub fn error(text: String) -> Self {
        Self {
            text: Some(text),
            is_error: true,
            feedback: None,
        }
    }
}

/// Form contents to put back after a rejected submission.
#[derive(Default)]
pub struct Typed {
    pub mode: Option<StudyMode>,
    pub context: Option<WorkContext>,
    pub prompt: String,
    pub attempt: String,
    pub course: String,
    pub front: String,
    pub back: String,
}

impl Typed {
    pub fn study(request: &StudyRequest) -> Self {
        Self {
            mode: Some(request.mode),
            context: Some(request.context),
            prompt: request.prompt.clone(),
            attempt: request.attempt.clone(),
            ..Default::default()
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `concept_check` reads better as "Concept check".
fn label(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => spaced,
    }
}

fn options(names: &[&str], selected: Option<&str>) -> String {
    names
        .iter()
        .map(|name| {
            let mark = if Some(*name) == selected {
                " selected"
            } else {
                ""
            };
            format!("<option value=\"{name}\"{mark}>{}</option>", label(name))
        })
        .collect()
}

fn layout(body: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>course-forge</title>
<style>
  :root {{ color-scheme: light dark; }}
  body {{ font-family: system-ui, sans-serif; max-width: 46rem; margin: 0 auto; padding: 1rem; line-height: 1.5; }}
  label {{ display: block; margin-top: .75rem; font-weight: 600; }}
  input, select, textarea, button {{ font: inherit; padding: .4rem; }}
  input, textarea {{ width: 100%; box-sizing: border-box; }}
  button {{ margin-top: .75rem; cursor: pointer; }}
  table {{ width: 100%; border-collapse: collapse; }}
  th, td {{ text-align: left; vertical-align: top; padding: .35rem; border-bottom: 1px solid #8884; overflow-wrap: anywhere; }}
  td button {{ margin: 0; }}
  summary {{ cursor: pointer; }}
  .attempt {{ white-space: pre-wrap; margin-top: .35rem; }}
  .notice, .error {{ padding: .5rem .75rem; border-left: 4px solid #2a7; }}
  .error {{ border-color: #c33; }}
</style>
</head>
<body>
<h1>course-forge</h1>
{body}
</body>
</html>"#
    )
}

pub fn failure(reason: &str) -> String {
    layout(&format!("<p class=\"error\">{}</p>", escape(reason)))
}

pub fn home(
    message: &Message,
    typed: &Typed,
    sessions: &[SessionSummary],
    cards: &[CardDraft],
) -> String {
    let mut body = String::new();
    if let Some(text) = &message.text {
        let class = if message.is_error { "error" } else { "notice" };
        let _ = write!(body, "<p class=\"{class}\">{}</p>", escape(text));
    }

    if let Some(feedback) = &message.feedback {
        let _ = write!(
            body,
            "<h2>Feedback</h2><div class=\"attempt\">{}</div>",
            escape(feedback)
        );
    }

    let modes = StudyMode::ALL.map(StudyMode::as_str);
    let contexts = WorkContext::ALL.map(WorkContext::as_str);
    // A line break right after <textarea> is dropped by browsers, so one is
    // added to keep any the student typed first.
    let _ = write!(
        body,
        r#"<h2>Study</h2>
<p>Write your own attempt first.</p>
<form method="post" action="/study">
<label for="mode">Mode</label>
<select id="mode" name="mode">{modes}</select>
<label for="context">What is this for?</label>
<select id="context" name="context">{contexts}</select>
<label for="prompt">Topic or question</label>
<input id="prompt" name="prompt" required value="{prompt}">
<label for="attempt">Your attempt</label>
<textarea id="attempt" name="attempt" rows="8">
{attempt}</textarea>
<button>Save attempt</button>
<p>Feedback can take a minute the first time.</p>
</form>
<h2>Card drafts</h2>
<form method="post" action="/cards">
<label for="course">Course code</label>
<input id="course" name="course" required value="{course}">
<label for="front">Front</label>
<input id="front" name="front" required value="{front}">
<label for="back">Back</label>
<input id="back" name="back" required value="{back}">
<button>Add card</button>
</form>
<p>Send cards to Anki with <code>course-forge card sync</code>.</p>"#,
        modes = options(&modes, typed.mode.map(StudyMode::as_str)),
        contexts = options(&contexts, typed.context.map(WorkContext::as_str)),
        prompt = escape(&typed.prompt),
        attempt = escape(&typed.attempt),
        course = escape(&typed.course),
        front = escape(&typed.front),
        back = escape(&typed.back),
    );

    if !cards.is_empty() {
        body.push_str("<table><tr><th>Course</th><th>Front</th><th>Back</th><th></th></tr>");
        for card in cards {
            let _ = write!(
                body,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>\
                 <form method=\"post\" action=\"/cards/{}/discard\">\
                 <button>Discard</button></form></td></tr>",
                escape(&card.course_code),
                escape(&card.front),
                escape(&card.back),
                card.id,
            );
        }
        body.push_str("</table>");
    }

    body.push_str("<h2>History</h2>");
    if sessions.is_empty() {
        body.push_str("<p>No sessions yet.</p>");
    } else {
        body.push_str("<table><tr><th>When (UTC)</th><th>Mode</th><th>Topic</th></tr>");
        for s in sessions {
            let _ = write!(
                body,
                "<tr><td>{}</td><td>{}</td><td><details><summary>{}</summary>\
                 <div class=\"attempt\">{}</div>{}</details></td></tr>",
                escape(&s.created_at),
                escape(&label(&s.mode)),
                escape(&s.prompt),
                escape(&s.attempt),
                s.feedback.as_deref().map_or_else(String::new, |f| format!(
                    "<strong>Feedback</strong><div class=\"attempt\">{}</div>",
                    escape(f)
                )),
            );
        }
        body.push_str("</table>");
    }
    layout(&body)
}
