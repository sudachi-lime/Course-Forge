//! The `course-forge` command line. It only handles input and output; the
//! rules live in `course-forge-core`.

use std::error::Error;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use course_forge_core::anki::{AnkiConnectClient, sync_pending};
use course_forge_core::config::AppPaths;
use course_forge_core::db::Database;
use course_forge_core::ingestion::{Ingested, ingest_file};
use course_forge_core::pack::DegreePack;
use course_forge_core::policy::{StudyMode, StudyRequest, WorkContext, enforce_study_gate};

#[derive(Parser)]
#[command(name = "course-forge")]
#[command(version, about = "A study coach that asks for your attempt first")]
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

    /// Start a study session
    Study {
        /// The study mode (socratic_quiz, note_organize, concept_check, draft_critique)
        #[arg(long, value_enum)]
        mode: StudyMode,

        /// The work context (practice, graded_assignment, live_assessment)
        #[arg(long, value_enum)]
        context: WorkContext,

        /// The prompt for the study session
        #[arg(long)]
        prompt: String,
    },

    /// Show study history
    History,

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
    /// Add a card draft
    Add {
        /// The course code
        #[arg(long)]
        course: String,

        /// The front of the card (question)
        #[arg(long)]
        front: String,

        /// The back of the card (answer)
        #[arg(long)]
        back: String,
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
        Commands::History => {
            for s in database()?.sessions()? {
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    s.id,
                    s.created_at,
                    s.mode,
                    s.context,
                    one_line(&s.prompt)
                );
            }
        }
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

fn study(mode: StudyMode, context: WorkContext, prompt: String) -> Result<(), Box<dyn Error>> {
    let mut request = StudyRequest {
        mode,
        context,
        prompt,
        attempt: String::new(),
    };

    // Don't ask for an attempt that the context would refuse anyway.
    if context.allows(mode) {
        eprintln!("Write your attempt, then press Ctrl-D (Windows: Ctrl-Z, Enter).");
        io::stdin().read_to_string(&mut request.attempt)?;
    }

    // Gate before opening the database: rejected attempts leave no trace.
    let gated = enforce_study_gate(request)?;
    let id = database()?.record_session(&gated)?;
    println!("Attempt saved as session {id}. AI feedback is not available yet.");
    Ok(())
}

fn card(command: CardCommands) -> Result<(), Box<dyn Error>> {
    match command {
        CardCommands::Add {
            course,
            front,
            back,
        } => {
            let id = database()?.add_card_draft(&course, &front, &back)?;
            println!("Staged card {id}");
        }
        CardCommands::List => {
            for c in database()?.pending_cards()? {
                println!(
                    "{}\t{}\t{}\t{}",
                    c.id,
                    c.course_code,
                    one_line(&c.front),
                    one_line(&c.back)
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

    // Syncing is the only asynchronous work, so the runtime starts here.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let report = runtime.block_on(sync_pending(&db, &client))?;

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
