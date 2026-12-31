use anyhow::Result;
use tracing_subscriber::EnvFilter;
use tuuwa::models::ModelStore;

fn main() -> Result<()> {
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
