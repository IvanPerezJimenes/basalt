use std::path::Path;

use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub conn: String,
    pub sql: String,
    pub ts: i64,
    pub elapsed_ms: i64,
    pub rows: i64,
    pub ok: bool,
}

/// Local SQLite store for query history.
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("no se pudo crear {}", dir.display()))?;
        }
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .busy_timeout(std::time::Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .with_context(|| format!("no se pudo abrir {}", path.display()))?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS history (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                conn        TEXT    NOT NULL,
                sql         TEXT    NOT NULL,
                ts          INTEGER NOT NULL,
                elapsed_ms  INTEGER NOT NULL,
                rows        INTEGER NOT NULL,
                ok          INTEGER NOT NULL
            );
            "#,
        )
        .execute(&pool)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS history_ts ON history(ts DESC)")
            .execute(&pool)
            .await?;

        Ok(Self { pool })
    }

    pub async fn add(
        &self,
        conn: &str,
        sql: &str,
        elapsed_ms: i64,
        rows: i64,
        ok: bool,
    ) -> Result<()> {
        let ts = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO history (conn, sql, ts, elapsed_ms, rows, ok) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(conn)
        .bind(sql)
        .bind(ts)
        .bind(elapsed_ms)
        .bind(rows)
        .bind(if ok { 1 } else { 0 })
        .execute(&self.pool)
        .await?;
        // Keep the local history bounded.
        sqlx::query(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT 500)",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn recent(&self, limit: i64) -> Result<Vec<HistoryEntry>> {
        let rows: Vec<(String, String, i64, i64, i64, i64)> = sqlx::query_as(
            "SELECT conn, sql, ts, elapsed_ms, rows, ok FROM history ORDER BY id DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|(conn, sql, ts, elapsed_ms, rows, ok)| HistoryEntry {
                conn,
                sql,
                ts,
                elapsed_ms,
                rows,
                ok: ok != 0,
            })
            .collect())
    }

}
