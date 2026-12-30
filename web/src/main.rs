//! `course-forge-web`: the local web UI.
//!
//! The port comes from `config.json`. Edit the file and restart to change it.

use std::process::ExitCode;

use course_forge_core::config::AppPaths;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let paths = AppPaths::from_env()?;
    let settings = paths.load_settings()?;
    let port = settings.web.port;

    // Loopback only: there is no login, so other machines must not reach this.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| {
            format!(
                "could not use port {port}: {e}. Change web.port in {}",
                paths.config_file().display()
            )
        })?;

    println!("course-forge is running at http://127.0.0.1:{port}");
    println!("Settings: {}", paths.config_file().display());
    course_forge_web::serve(listener, paths).await?;
    Ok(())
}
