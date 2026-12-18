use std::time::Duration;

use anyhow::{Result, anyhow};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tracing::info;

pub async fn connect_with_retry(database_url: &str) -> Result<PgPool> {
    const MAX_RETRIES: u32 = 30;
    const DELAY: Duration = Duration::from_secs(2);

    for attempt in 1..=MAX_RETRIES {
        let result = async {
            let pool = PgPoolOptions::new()
                .max_connections(10)
                .connect(database_url)
                .await?;
            sqlx::query("SELECT 1").execute(&pool).await?;
            Ok::<PgPool, sqlx::Error>(pool)
        }
        .await;

        match result {
            Ok(pool) => {
                info!("Database is ready!");
                return Ok(pool);
            }
            Err(err) => {
                tracing::warn!("Database not ready (attempt {attempt}/{MAX_RETRIES}): {err}");
                if attempt < MAX_RETRIES {
                    tokio::time::sleep(DELAY).await;
                }
            }
        }
    }

    Err(anyhow!("Database connection failed after maximum retries"))
}

pub async fn apply_schema(pool: &PgPool) -> Result<()> {
    sqlx::raw_sql(
        r#"
        CREATE TABLE IF NOT EXISTS messages (
            id SERIAL PRIMARY KEY,
            body TEXT NOT NULL,
            source int NOT NULL CHECK (source IN (0, 1)),
            message_id VARCHAR(255) NOT NULL,
            author_id VARCHAR(255) NOT NULL,
            stream_id VARCHAR(255) NOT NULL,
            channel_id VARCHAR(255) NOT NULL,
            created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP
        );

        ALTER TABLE messages
            ADD COLUMN IF NOT EXISTS author VARCHAR(255) NOT NULL DEFAULT '';

        CREATE UNIQUE INDEX IF NOT EXISTS uq_messages_source_message_id
            ON messages (source, message_id);
        "#,
    )
    .execute(pool)
    .await?;
    Ok(())
}
