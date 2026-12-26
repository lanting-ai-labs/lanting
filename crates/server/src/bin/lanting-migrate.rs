//! Applies the SQL migrations using a dedicated owner connection.

use std::process::ExitCode;

use lanting_store::Store;

#[tokio::main]
async fn main() -> ExitCode {
    let database_url = std::env::var("LANTING_MIGRATION_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("LANTING_DATABASE_URL")
                .ok()
                .filter(|value| !value.trim().is_empty())
        });
    let Some(database_url) = database_url else {
        eprintln!(
            "lanting-migrate: set LANTING_MIGRATION_DATABASE_URL (preferred) or LANTING_DATABASE_URL"
        );
        return ExitCode::from(2);
    };
    let store = match Store::connect(&database_url).await {
        Ok(store) => store,
        Err(err) => {
            eprintln!("lanting-migrate: could not connect to PostgreSQL: {err}");
            return ExitCode::from(1);
        }
    };
    if let Err(err) = store.migrate().await {
        eprintln!("lanting-migrate: migration failed: {err}");
        return ExitCode::from(1);
    }
    println!("lanting migrations applied");
    ExitCode::SUCCESS
}
