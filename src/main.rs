// Keeps a console window from opening next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::Result;
use tracing_subscriber::EnvFilter;
use tuuwa::models::ModelStore;
use tuuwa::update::CURRENT_VERSION;

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("tuuwa {CURRENT_VERSION}");
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,tuuwa=info,whisper_rs=error")),
        )
        .init();
    whisper_rs::install_logging_hooks();

    tuuwa::ui::run(ModelStore::open_default()?);
    Ok(())
}
