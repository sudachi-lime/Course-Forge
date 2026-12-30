//! The `course-forge` command line. It only handles input and output; the
//! rules live in `course-forge-core`.

mod prompt;

use std::error::Error;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Parser, Subcommand};
use course_forge_core::ai::{AiProvider, OllamaProvider};
use course_forge_core::anki::{AnkiConnectClient, sync_pending};
use course_forge_core::config::AppPaths;
use course_forge_core::db::Database;
use course_forge_core::ingestion::{Ingested, ingest_file};
use course_forge_core::pack::DegreePack;
use course_forge_core::policy::{
    GatedRequest, StudyMode, StudyRequest, WorkContext, enforce_study_gate,
};

#[derive(Parser)]
#[command(name = "course-forge")]
#[command(
    version,
    about = "A study coach that asks for your attempt first",
    after_help = "Start here: course-forge study"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show where files are kept
    Paths,

    /// Show the config file and current settings, creating it if needed
    Config,

    /// Validate a degree pack
    Pack {
        #[command(subcommand)]
        pack_command: PackCommands,
    },

    /// Write an attempt. Anything you leave out is asked for.
    Study {
        #[arg(short, long, value_parser = mode_parser())]
        mode: Option<StudyMode>,

        /// What the work is for
        #[arg(short, long, value_parser = context_parser())]
        context: Option<WorkContext>,

        /// Topic or question
        #[arg(short, long, visible_alias = "topic")]
        prompt: Option<String>,
    },

    /// List past attempts
    History {
        /// How many to show
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },

    /// Read one past attempt
    Show {
        /// The ID from `history`
        id: i64,
    },

    /// Manage card drafts for Anki
    Card {
        #[command(subcommand)]
        card_command: CardCommands,
    },

    /// Save a text or Markdown file and its citations
    Ingest {
        /// The file to read
        #[arg(long)]
        path: PathBuf,
    },
}

#[derive(Subcommand)]
enum PackCommands {
    /// Validate a degree pack
    Validate {
        /// Path to the pack file
        file: String,
    },
}

#[derive(Subcommand)]
enum CardCommands {
    /// Add a card draft. Anything you leave out is asked for.
    Add {
        /// The course code
        #[arg(long)]
        course: Option<String>,

        /// The front of the card (question)
        #[arg(long)]
        front: Option<String>,

        /// The back of the card (answer)
        #[arg(long)]
        back: Option<String>,
    },

    /// List pending cards
    List,

    /// Discard a card draft
    Discard {
        /// The card ID to discard
        id: i64,
    },

    /// Send pending cards to Anki
    Sync,
}

/// The `--mode` values, with a line of help for each.
fn mode_parser() -> impl TypedValueParser<Value = StudyMode> {
    let values = StudyMode::ALL.map(|m| PossibleValue::new(m.as_str()).help(prompt::mode_help(m)));
    PossibleValuesParser::new(values).try_map(|name| name.parse::<StudyMode>())
}

/// The `--context` values. `graded` and `live` are shorthands.
fn context_parser() -> impl TypedValueParser<Value = WorkContext> {
    let values = WorkContext::ALL.map(|c| {
        let value = PossibleValue::new(c.as_str()).help(prompt::context_help(c));
        match c {
            WorkContext::Practice => value,
            WorkContext::GradedAssignment => value.alias("graded"),
            WorkContext::LiveAssessment => value.alias("live"),
        }
    });
    PossibleValuesParser::new(values).try_map(|name| {
        match name.as_str() {
            "graded" => "graded_assignment",
            "live" => "live_assessment",
            other => other,
        }
        .parse::<WorkContext>()
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    match Cli::parse().command {
        Commands::Paths => {
            let paths = AppPaths::from_env()?;
            println!("config:   {}", paths.config_file().display());
            println!("database: {}", paths.database_file().display());
            println!("packs:    {}", paths.packs_dir().display());
        }
        Commands::Config => {
            let paths = AppPaths::from_env()?;
            let settings = paths.load_settings()?;
            println!("{}", paths.config_file().display());
            println!("web port: {}", settings.web.port);
            println!("anki url: {}", settings.anki.url);
            let ollama = settings.ollama;
            let state = if ollama.enabled { "on" } else { "off" };
            println!("ollama:   {state}, {} at {}", ollama.model, ollama.url);
        }
        Commands::Pack {
            pack_command: PackCommands::Validate { file },
        } => {
            let pack = DegreePack::load(file)?;
            println!("OK: {} ({} courses)", pack.title, pack.courses.len());
        }
        Commands::Study {
            mode,
            context,
            prompt,
        } => study(mode, context, prompt)?,
        Commands::History { limit } => history(limit)?,
        Commands::Show { id } => show(id)?,
        Commands::Card { card_command } => card(card_command)?,
        Commands::Ingest { path } => match ingest_file(&database()?, &path)? {
            Ingested::New { citations } => {
                println!("Saved {} ({citations} citations).", path.display());
            }
            Ingested::Duplicate => println!("Already saved, nothing changed."),
        },
    }
    Ok(())
}

/// A value from the command line, or else from asking. Scripts can't be asked,
/// so they get told which option is missing.
fn or_ask<T>(
    given: Option<T>,
    option: &str,
    ask: impl FnOnce() -> io::Result<T>,
) -> Result<T, Box<dyn Error>> {
    match given {
        Some(value) => Ok(value),
        None if io::stdin().is_terminal() => Ok(ask()?),
        None => Err(format!("missing --{option}").into()),
    }
}

fn study(
    mode: Option<StudyMode>,
    context: Option<WorkContext>,
    topic: Option<String>,
) -> Result<(), Box<dyn Error>> {
    // Questions go to stderr so that stdout holds only the result.
    let mut out = io::stderr();
    let mode = or_ask(mode, "mode", || {
        prompt::choose_mode(&mut io::stdin().lock(), &mut out)
    })?;
    let context = or_ask(context, "context", || {
        prompt::choose_context(&mut io::stdin().lock(), &mut out)
    })?;
    // Don't ask for a topic or attempt that the context would refuse anyway.
    let allowed = context.allows(mode);
    let topic = if allowed {
        or_ask(topic, "prompt", || {
            prompt::ask(&mut io::stdin().lock(), &mut out, "Topic or question")
        })?
    } else {
        topic.unwrap_or_default()
    };
    let mut request = StudyRequest {
        mode,
        context,
        prompt: topic,
        attempt: String::new(),
    };

    // Gate before opening the database: rejected attempts leave no trace.
    let gated = if allowed && io::stdin().is_terminal() {
        prompt::write_attempt(&mut io::stdin().lock(), &mut out, request)?
    } else {
        if allowed {
            io::stdin().read_to_string(&mut request.attempt)?;
        }
        enforce_study_gate(request)?
    };
    let id = database()?.record_session(&gated)?;
    println!("Saved as session {id}. Read it back with: course-forge show {id}");
    give_feedback(id, &gated)
}

/// Ask the model about a saved attempt. The attempt is already safe, so a model
/// that is missing or broken is a warning, not a failure.
fn give_feedback(id: i64, request: &GatedRequest) -> Result<(), Box<dyn Error>> {
    let settings = AppPaths::from_env()?.load_settings()?.ollama;
    if !settings.enabled {
        return Ok(());
    }
    let provider = OllamaProvider::new(&settings)?;
    eprintln!("Asking {}...", provider.name());
    match runtime()?.block_on(provider.feedback(request)) {
        Ok(feedback) => {
            database()?.save_feedback(id, &feedback)?;
            println!();
            print_text(&feedback);
        }
        Err(e) => eprintln!("No feedback: {}", one_line(&e.to_string())),
    }
    Ok(())
}

/// Print several lines, with terminal control sequences removed.
fn print_text(text: &str) {
    for line in text.lines() {
        println!("{}", one_line(line));
    }
}

/// Network calls are the only asynchronous work, so a runtime is made on demand.
fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn history(limit: usize) -> Result<(), Box<dyn Error>> {
    let sessions = database()?.sessions()?;
    if sessions.is_empty() {
        println!("No sessions yet. Start one with: course-forge study");
        return Ok(());
    }
    println!(
        "{:<5} {:<19} {:<15} {:<18} TOPIC",
        "ID", "WHEN (UTC)", "MODE", "FOR"
    );
    for s in sessions.iter().take(limit) {
        println!(
            "{:<5} {:<19} {:<15} {:<18} {}",
            s.id,
            s.created_at,
            s.mode,
            s.context,
            shorten(&s.prompt, 50)
        );
    }
    Ok(())
}

fn show(id: i64) -> Result<(), Box<dyn Error>> {
    let session = database()?
        .session(id)?
        .ok_or_else(|| format!("no session with id {id}"))?;
    println!("Session {id}  {} (UTC)", session.created_at);
    println!("Mode:  {}", session.mode);
    println!("For:   {}", session.context);
    println!("Topic: {}", one_line(&session.prompt));
    println!();
    print_text(&session.attempt);
    if let Some(feedback) = &session.feedback {
        println!("\nFeedback:");
        print_text(feedback);
    }
    Ok(())
}

fn card(command: CardCommands) -> Result<(), Box<dyn Error>> {
    match command {
        CardCommands::Add {
            course,
            front,
            back,
        } => {
            let question = |label: &'static str| {
                move || prompt::ask(&mut io::stdin().lock(), &mut io::stderr(), label)
            };
            let course = or_ask(course, "course", question("Course code"))?;
            let front = or_ask(front, "front", question("Front"))?;
            let back = or_ask(back, "back", question("Back"))?;
            let id = database()?.add_card_draft(&course, &front, &back)?;
            println!("Staged card {id}");
        }
        CardCommands::List => {
            let cards = database()?.pending_cards()?;
            if cards.is_empty() {
                println!("No cards waiting. Add one with: course-forge card add");
                return Ok(());
            }
            println!("{:<5} {:<12} {:<40} BACK", "ID", "COURSE", "FRONT");
            for c in cards {
                println!(
                    "{:<5} {:<12} {:<40} {}",
                    c.id,
                    c.course_code,
                    shorten(&c.front, 40),
                    shorten(&c.back, 40)
                );
            }
        }
        CardCommands::Discard { id } => {
            database()?.discard_card(id)?;
            println!("Discarded card {id}");
        }
        CardCommands::Sync => sync()?,
    }
    Ok(())
}

fn sync() -> Result<(), Box<dyn Error>> {
    let settings = AppPaths::from_env()?.load_settings()?;
    let client = AnkiConnectClient::new(settings.anki.url)?;
    let db = database()?;

    let report = runtime()?.block_on(sync_pending(&db, &client))?;

    println!("Synced {} cards with Anki.", report.pushed);
    for (id, reason) in &report.failed {
        eprintln!("card {id} not added: {}", one_line(reason));
    }
    if report.failed.is_empty() {
        Ok(())
    } else {
        Err(format!("{} cards are still pending", report.failed.len()).into())
    }
}

fn database() -> Result<Database, Box<dyn Error>> {
    let paths = AppPaths::from_env()?;
    paths.ensure_dirs()?;
    Ok(Database::open(paths.database_file())?)
}

/// Keep list output to one row and strip terminal control sequences.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `one_line`, cut to `width` characters so columns stay lined up.
fn shorten(text: &str, width: usize) -> String {
    let line = one_line(text);
    if line.chars().count() <= width {
        return line;
    }
    let kept: String = line.chars().take(width - 3).collect();
    format!("{kept}...")
}
