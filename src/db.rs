use std::str::FromStr;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlPool, MySqlPoolOptions, MySqlRow};
use sqlx::postgres::{PgConnectOptions, PgConnection, PgPool, PgPoolOptions, PgRow};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions, SqliteRow};
use sqlx::{Column, Connection, Either, Executor, Row, TypeInfo, ValueRef};
use sqlx::MySql;
use sqlx::Postgres;
use sqlx::sqlite::Sqlite;
use futures_util::TryStreamExt;

/// Maximum number of rows fetched from the server for one query.
pub const DEFAULT_MAX_ROWS: usize = 5_000;

/// A single cell, normalised across engines.
#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Int(i64),
    UInt(u64),
    Float(f64),
    Decimal(String),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
    Timestamp(String),
    Json(String),
    Unsupported(String),
}

impl Value {
    pub fn display(&self) -> String {
        match self {
            Value::Null => "NULL".to_string(),
            Value::Int(v) => v.to_string(),
            Value::UInt(v) => v.to_string(),
            Value::Float(v) => {
                if v.fract() == 0.0 && v.abs() < 1e15 {
                    format!("{v:.0}")
                } else {
                    format!("{v}")
                }
            }
            Value::Decimal(s) => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Text(s) => s.clone(),
            Value::Bytes(b) => {
                if b.is_empty() {
                    "0x".to_string()
                } else {
                    let take = b.len().min(64);
                    let mut s = String::with_capacity(2 + take * 2 + 3);
                    s.push_str("0x");
                    for byte in &b[..take] {
                        s.push_str(&format!("{byte:02x}"));
                    }
                    if b.len() > take {
                        s.push('…');
                    }
                    s
                }
            }
            Value::Timestamp(s) => s.clone(),
            Value::Json(s) => s.clone(),
            Value::Unsupported(t) => format!("<{t}>"),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            Value::Int(_) | Value::UInt(_) | Value::Float(_) | Value::Decimal(_)
        )
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Int(v) => serde_json::json!(v),
            Value::UInt(v) => serde_json::json!(v),
            Value::Float(v) => serde_json::json!(v),
            Value::Decimal(s) => serde_json::from_str::<serde_json::Value>(s)
                .unwrap_or_else(|_| serde_json::Value::String(s.clone())),
            Value::Bool(b) => serde_json::json!(b),
            Value::Text(s) => serde_json::json!(s),
            Value::Bytes(_) | Value::Timestamp(_) | Value::Json(_) | Value::Unsupported(_) => {
                serde_json::json!(self.display())
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub elapsed: Duration,
    pub affected: Option<u64>,
    pub truncated: bool,
}

impl QueryResult {
    /// Rows as plain strings, ready for the table view.
    pub fn cells(&self) -> Vec<Vec<String>> {
        self.rows
            .iter()
            .map(|row| row.iter().map(Value::display).collect())
            .collect()
    }
}

/// A table or view discovered in the database.
#[derive(Clone, Debug)]
pub struct TableInfo {
    pub schema: Option<String>,
    pub name: String,
    pub view: bool,
}

impl TableInfo {
    /// Stable key used to match columns with their table.
    pub fn key(&self) -> String {
        match &self.schema {
            Some(s) if s != "public" && s != "main" => format!("{s}.{}", self.name),
            _ => self.name.clone(),
        }
    }

    /// Human label: hides the default schema, shows others.
    pub fn label(&self) -> String {
        match &self.schema {
            Some(s) if s != "public" && s != "main" => format!("{s}.{}", self.name),
            _ => self.name.clone(),
        }
    }
}

/// A column belonging to a table or view.
#[derive(Clone, Debug)]
pub struct ColumnInfo {
    pub table: String,
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub primary_key: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Schema {
    pub tables: Vec<TableInfo>,
    pub columns: Vec<ColumnInfo>,
}

impl Schema {
    pub fn columns_of(&self, table: &str) -> impl Iterator<Item = &ColumnInfo> {
        let key = table.to_string();
        self.columns.iter().filter(move |c| c.table == key)
    }
}

/// A live database connection.
#[derive(Clone)]
pub enum Db {
    Sqlite(SqlitePool),
    Postgres(PgPool),
    MySql(MySqlPool),
}

impl Db {
    pub async fn connect(url: &str) -> Result<Self> {
        let url = url.trim();
        if url.is_empty() {
            return Err(anyhow!("la URL de conexión está vacía"));
        }
        let scheme = url
            .split_once(':')
            .map(|(s, _)| s.to_ascii_lowercase())
            .unwrap_or_default();

        match scheme.as_str() {
            "sqlite" | "sqlite3" => {
                let opts = SqliteConnectOptions::from_str(url)
                    .with_context(|| format!("URL SQLite inválida: {url}"))?
                    .create_if_missing(true);
                let pool = SqlitePoolOptions::new()
                    .max_connections(4)
                    .acquire_timeout(Duration::from_secs(10))
                    .connect_with(opts)
                    .await
                    .context("no se pudo abrir la base de datos SQLite")?;
                // Validate immediately so a bad path fails here and not on first query.
                sqlx::query("SELECT 1").execute(&pool).await?;
                Ok(Db::Sqlite(pool))
            }
            "postgres" | "postgresql" => {
                let opts = PgConnectOptions::from_str(url)
                    .with_context(|| format!("URL PostgreSQL inválida: {url}"))?
                    .application_name("basalt");
                // Try a single connection first: pool errors are opaque ("pool timed out").
                let probe = tokio::time::timeout(
                    Duration::from_secs(6),
                    PgConnection::connect_with(&opts),
                )
                .await
                .map_err(|_| anyhow!("tiempo de espera agotado conectando a PostgreSQL"))?
                .context("no se pudo conectar a PostgreSQL")?;
                probe.close().await.ok();
                let pool = PgPoolOptions::new()
                    .max_connections(2)
                    .acquire_timeout(Duration::from_secs(5))
                    .connect_with(opts)
                    .await
                    .context("no se pudo crear el pool de PostgreSQL")?;
                Ok(Db::Postgres(pool))
            }
            "mysql" | "mariadb" => {
                let opts = MySqlConnectOptions::from_str(url)
                    .with_context(|| format!("URL MySQL inválida: {url}"))?;
                let probe = tokio::time::timeout(
                    Duration::from_secs(6),
                    MySqlConnection::connect_with(&opts),
                )
                .await
                .map_err(|_| anyhow!("tiempo de espera agotado conectando a MySQL/MariaDB"))?
                .context("no se pudo conectar a MySQL/MariaDB")?;
                probe.close().await.ok();
                let pool = MySqlPoolOptions::new()
                    .max_connections(2)
                    .acquire_timeout(Duration::from_secs(5))
                    .connect_with(opts)
                    .await
                    .context("no se pudo crear el pool de MySQL/MariaDB")?;
                Ok(Db::MySql(pool))
            }
            other => Err(anyhow!(
                "esquema «{other}» no soportado (usa sqlite:, postgres: o mysql:)"
            )),
        }
    }

    pub fn engine(&self) -> &'static str {
        match self {
            Db::Sqlite(_) => "SQLite",
            Db::Postgres(_) => "PostgreSQL",
            Db::MySql(_) => "MySQL/MariaDB",
        }
    }

    pub async fn run(&self, sql: &str, max_rows: usize) -> Result<QueryResult> {
        let started = Instant::now();
        let mut result = match self {
            Db::Sqlite(pool) => run_sqlite(pool, sql, max_rows).await?,
            Db::Postgres(pool) => run_pg(pool, sql, max_rows).await?,
            Db::MySql(pool) => run_mysql(pool, sql, max_rows).await?,
        };
        result.elapsed = started.elapsed();
        Ok(result)
    }

    /// Quote an identifier for this engine.
    pub fn quote_ident(&self, ident: &str) -> String {
        match self {
            Db::MySql(_) => format!("`{}`", ident.replace('`', "``")),
            _ => format!("\"{}\"", ident.replace('"', "\"\"")),
        }
    }

    /// Fully-qualified, safely quoted name for a table.
    pub fn qualified(&self, table: &TableInfo) -> String {
        match &table.schema {
            Some(schema) => format!(
                "{}.{}",
                self.quote_ident(schema),
                self.quote_ident(&table.name)
            ),
            None => self.quote_ident(&table.name),
        }
    }

    /// SQL used when the user opens a table from the explorer.
    pub fn preview_sql(&self, table: &TableInfo, max_rows: usize) -> String {
        format!("SELECT * FROM {} LIMIT {}", self.qualified(table), max_rows)
    }

    /// Read tables, views and columns for the schema explorer.
    pub async fn introspect(&self) -> Result<Schema> {
        match self {
            Db::Sqlite(pool) => introspect_sqlite(pool).await,
            Db::Postgres(pool) => introspect_pg(pool).await,
            Db::MySql(pool) => introspect_mysql(pool).await,
        }
    }
}

async fn introspect_sqlite(pool: &SqlitePool) -> Result<Schema> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, type FROM sqlite_master \
         WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
         ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .context("no se pudo leer el esquema de SQLite")?;

    let tables: Vec<TableInfo> = rows
        .into_iter()
        .map(|(name, kind)| TableInfo {
            schema: None,
            name,
            view: kind == "view",
        })
        .collect();

    let mut columns = Vec::new();
    for table in &tables {
        let sql = format!("PRAGMA table_info({})", quote_double(&table.name));
        let cols: Vec<(i64, String, String, i64, Option<String>, i64)> =
            sqlx::query_as(&sql).fetch_all(pool).await.unwrap_or_default();
        for (_cid, name, type_name, notnull, _default, pk) in cols {
            columns.push(ColumnInfo {
                table: table.key(),
                name,
                type_name,
                nullable: notnull == 0,
                primary_key: pk > 0,
            });
        }
    }

    Ok(Schema { tables, columns })
}

async fn introspect_pg(pool: &PgPool) -> Result<Schema> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT table_schema, table_name, table_type \
         FROM information_schema.tables \
         WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
           AND table_type IN ('BASE TABLE', 'VIEW') \
         ORDER BY table_schema, table_name",
    )
    .fetch_all(pool)
    .await
    .context("no se pudo leer el esquema de PostgreSQL")?;

    let tables: Vec<TableInfo> = rows
        .into_iter()
        .map(|(schema, name, kind)| TableInfo {
            schema: Some(schema),
            name,
            view: kind == "VIEW",
        })
        .collect();

    let rows: Vec<(String, String, String, String, String, bool)> = sqlx::query_as(
        "SELECT c.table_schema, c.table_name, c.column_name, c.data_type, c.is_nullable, \
                COALESCE(pk.is_pk, false) \
         FROM information_schema.columns c \
         LEFT JOIN LATERAL ( \
             SELECT true AS is_pk \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON kcu.constraint_name = tc.constraint_name \
              AND kcu.constraint_schema = tc.constraint_schema \
              AND kcu.table_schema = tc.table_schema \
              AND kcu.table_name = tc.table_name \
             WHERE tc.constraint_type = 'PRIMARY KEY' \
               AND tc.table_schema = c.table_schema \
               AND tc.table_name = c.table_name \
               AND kcu.column_name = c.column_name \
             LIMIT 1 \
         ) pk ON true \
         WHERE c.table_schema NOT IN ('pg_catalog', 'information_schema') \
         ORDER BY c.table_schema, c.table_name, c.ordinal_position",
    )
    .fetch_all(pool)
    .await
    .context("no se pudieron leer las columnas de PostgreSQL")?;

    let columns = rows
        .into_iter()
        .map(|(schema, table, name, type_name, nullable, pk)| ColumnInfo {
            table: TableInfo {
                schema: Some(schema),
                name: table,
                view: false,
            }
            .key(),
            name,
            type_name,
            nullable: nullable == "YES",
            primary_key: pk,
        })
        .collect();

    Ok(Schema { tables, columns })
}

async fn introspect_mysql(pool: &MySqlPool) -> Result<Schema> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT table_schema, table_name, table_type \
         FROM information_schema.tables \
         WHERE table_schema = DATABASE() AND table_type IN ('BASE TABLE', 'VIEW') \
         ORDER BY table_name",
    )
    .fetch_all(pool)
    .await
    .context("no se pudo leer el esquema de MySQL")?;

    let tables: Vec<TableInfo> = rows
        .into_iter()
        .map(|(schema, name, kind)| TableInfo {
            schema: Some(schema),
            name,
            view: kind == "VIEW",
        })
        .collect();

    let rows: Vec<(String, String, String, String, String, String)> = sqlx::query_as(
        "SELECT table_schema, table_name, column_name, column_type, is_nullable, column_key \
         FROM information_schema.columns \
         WHERE table_schema = DATABASE() \
         ORDER BY table_name, ordinal_position",
    )
    .fetch_all(pool)
    .await
    .context("no se pudieron leer las columnas de MySQL")?;

    let columns = rows
        .into_iter()
        .map(|(schema, table, name, type_name, nullable, key)| ColumnInfo {
            table: TableInfo {
                schema: Some(schema),
                name: table,
                view: false,
            }
            .key(),
            name,
            type_name,
            nullable: nullable == "YES",
            primary_key: key == "PRI",
        })
        .collect();

    Ok(Schema { tables, columns })
}

fn quote_double(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn normalize_columns<C: Column>(cols: &[C]) -> Vec<String> {
    cols.iter().map(|c| c.name().to_string()).collect()
}

/// Fetch column names for statements that return no rows (e.g. `SELECT ... WHERE false`).
#[allow(deprecated)]
async fn describe_columns<DB>(pool: &sqlx::Pool<DB>, sql: &str) -> Vec<String>
where
    DB: sqlx::Database,
    for<'c> &'c sqlx::Pool<DB>: Executor<'c, Database = DB>,
{
    match pool.describe(sql).await {
        Ok(desc) => normalize_columns(desc.columns()),
        Err(_) => Vec::new(),
    }
}

#[allow(deprecated)]
async fn run_sqlite(pool: &SqlitePool, sql: &str, max_rows: usize) -> Result<QueryResult> {
    let mut columns = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut affected = None;
    let mut truncated = false;

    let mut stream = sqlx::query::<Sqlite>(sql).fetch_many(pool);
    while let Some(step) = stream.try_next().await.context("error de SQLite")? {
        match step {
            // One statement per run: stop at the end of the first result set so a
            // multi-statement script never mixes rows from different queries.
            Either::Left(res) => {
                affected = Some(res.rows_affected());
                break;
            }
            Either::Right(row) => {
                if columns.is_empty() {
                    columns = normalize_columns(row.columns());
                }
                if rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                rows.push((0..row.len()).map(|i| decode_sqlite(&row, i)).collect());
            }
        }
    }
    drop(stream);

    if columns.is_empty() {
        columns = describe_columns(pool, sql).await;
    }

    Ok(QueryResult {
        columns,
        rows,
        elapsed: Duration::ZERO,
        affected,
        truncated,
    })
}

#[allow(deprecated)]
async fn run_pg(pool: &PgPool, sql: &str, max_rows: usize) -> Result<QueryResult> {
    let mut columns = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut affected = None;
    let mut truncated = false;

    let mut stream = sqlx::query::<Postgres>(sql).fetch_many(pool);
    while let Some(step) = stream.try_next().await.context("error de PostgreSQL")? {
        match step {
            // One statement per run: stop at the end of the first result set so a
            // multi-statement script never mixes rows from different queries.
            Either::Left(res) => {
                affected = Some(res.rows_affected());
                break;
            }
            Either::Right(row) => {
                if columns.is_empty() {
                    columns = normalize_columns(row.columns());
                }
                if rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                rows.push((0..row.len()).map(|i| decode_pg(&row, i)).collect());
            }
        }
    }
    drop(stream);

    if columns.is_empty() {
        columns = describe_columns(pool, sql).await;
    }

    Ok(QueryResult {
        columns,
        rows,
        elapsed: Duration::ZERO,
        affected,
        truncated,
    })
}

#[allow(deprecated)]
async fn run_mysql(pool: &MySqlPool, sql: &str, max_rows: usize) -> Result<QueryResult> {
    let mut columns = Vec::new();
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut affected = None;
    let mut truncated = false;

    let mut stream = sqlx::query::<MySql>(sql).fetch_many(pool);
    while let Some(step) = stream.try_next().await.context("error de MySQL")? {
        match step {
            // One statement per run: stop at the end of the first result set so a
            // multi-statement script never mixes rows from different queries.
            Either::Left(res) => {
                affected = Some(res.rows_affected());
                break;
            }
            Either::Right(row) => {
                if columns.is_empty() {
                    columns = normalize_columns(row.columns());
                }
                if rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                rows.push((0..row.len()).map(|i| decode_mysql(&row, i)).collect());
            }
        }
    }
    drop(stream);

    if columns.is_empty() {
        columns = describe_columns(pool, sql).await;
    }

    Ok(QueryResult {
        columns,
        rows,
        elapsed: Duration::ZERO,
        affected,
        truncated,
    })
}

fn fmt_dt(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()
}

fn fmt_utc(dt: DateTime<Utc>) -> String {
    format!("{} UTC", dt.format("%Y-%m-%d %H:%M:%S%.f"))
}

fn decode_sqlite(row: &SqliteRow, i: usize) -> Value {
    let raw = match row.try_get_raw(i) {
        Ok(r) => r,
        Err(_) => return Value::Unsupported("?".to_string()),
    };
    if raw.is_null() {
        return Value::Null;
    }
    let name = raw.type_info().name().to_uppercase();
    macro_rules! opt {
        ($t:ty) => {
            row.try_get::<Option<$t>, _>(i).ok().flatten()
        };
    }
    match name.as_str() {
        "INTEGER" => opt!(i64).map(Value::Int),
        "REAL" => opt!(f64).map(Value::Float),
        "BLOB" => opt!(Vec<u8>).map(Value::Bytes),
        "BOOLEAN" => opt!(bool).map(Value::Bool),
        "NUMERIC" => opt!(f64)
            .map(Value::Float)
            .or_else(|| opt!(String).map(Value::Decimal)),
        "DATE" | "TIME" | "DATETIME" | "TEXT" => opt!(String).map(Value::Text),
        _ => opt!(String).map(Value::Text),
    }
    .unwrap_or_else(|| {
        opt!(i64)
            .map(Value::Int)
            .or_else(|| opt!(f64).map(Value::Float))
            .or_else(|| opt!(Vec<u8>).map(Value::Bytes))
            .unwrap_or_else(|| Value::Unsupported(name))
    })
}

fn decode_pg(row: &PgRow, i: usize) -> Value {
    let raw = match row.try_get_raw(i) {
        Ok(r) => r,
        Err(_) => return Value::Unsupported("?".to_string()),
    };
    if raw.is_null() {
        return Value::Null;
    }
    let name = row.columns()[i].type_info().name().to_uppercase();
    macro_rules! opt {
        ($t:ty) => {
            row.try_get::<Option<$t>, _>(i).ok().flatten()
        };
    }
    let value = match name.as_str() {
        "BOOL" => opt!(bool).map(Value::Bool),
        "INT2" => opt!(i16).map(|v| Value::Int(v as i64)),
        "INT4" => opt!(i32).map(|v| Value::Int(v as i64)),
        "INT8" => opt!(i64).map(Value::Int),
        "OID" => opt!(i32).map(|v| Value::Int(v as i64)),
        "FLOAT4" | "FLOAT8" => opt!(f64).map(Value::Float),
        "NUMERIC" => opt!(rust_decimal::Decimal).map(|d| Value::Decimal(d.to_string())),
        "TEXT" | "VARCHAR" | "BPCHAR" | "CHAR" | "NAME" | "CITEXT" | "XML" => {
            opt!(String).map(Value::Text)
        }
        "BYTEA" => opt!(Vec<u8>).map(Value::Bytes),
        "TIMESTAMP" => opt!(NaiveDateTime).map(|d| Value::Timestamp(fmt_dt(d))),
        "TIMESTAMPTZ" => opt!(DateTime<Utc>).map(|d| Value::Timestamp(fmt_utc(d))),
        "DATE" => opt!(NaiveDate).map(|d| Value::Timestamp(d.format("%Y-%m-%d").to_string())),
        "TIME" => opt!(NaiveTime).map(|d| Value::Timestamp(d.format("%H:%M:%S%.f").to_string())),
        "JSON" | "JSONB" => opt!(serde_json::Value).map(|v| Value::Json(v.to_string())),
        "UUID" => opt!(uuid::Uuid).map(|u| Value::Text(u.to_string())),
        _ => None,
    };
    value.unwrap_or_else(|| {
        opt!(String)
            .map(Value::Text)
            .or_else(|| opt!(i64).map(Value::Int))
            .or_else(|| opt!(f64).map(Value::Float))
            .unwrap_or_else(|| Value::Unsupported(name))
    })
}

fn decode_mysql(row: &MySqlRow, i: usize) -> Value {
    let raw = match row.try_get_raw(i) {
        Ok(r) => r,
        Err(_) => return Value::Unsupported("?".to_string()),
    };
    if raw.is_null() {
        return Value::Null;
    }
    let name = row.columns()[i].type_info().name().to_uppercase();
    macro_rules! opt {
        ($t:ty) => {
            row.try_get::<Option<$t>, _>(i).ok().flatten()
        };
    }
    let unsigned = name.contains("UNSIGNED");
    let value = if unsigned {
        match name.trim_end_matches(" UNSIGNED") {
            "TINYINT" | "SMALLINT" | "INT" | "MEDIUMINT" | "BIGINT" => {
                opt!(u64).map(Value::UInt).or_else(|| opt!(i64).map(Value::Int))
            }
            "DECIMAL" => opt!(rust_decimal::Decimal).map(|d| Value::Decimal(d.to_string())),
            "DOUBLE" | "FLOAT" => opt!(f64).map(Value::Float),
            _ => None,
        }
    } else {
        match name.as_str() {
            "BOOLEAN" => opt!(bool)
                .map(Value::Bool)
                .or_else(|| opt!(i64).map(|v| Value::Bool(v != 0))),
            "TINYINT" | "SMALLINT" | "INT" | "MEDIUMINT" | "BIGINT" | "YEAR" => {
                opt!(i64).map(Value::Int)
            }
            "FLOAT" | "DOUBLE" => opt!(f64).map(Value::Float),
            "DECIMAL" => opt!(rust_decimal::Decimal).map(|d| Value::Decimal(d.to_string())),
            "DATE" => opt!(NaiveDate).map(|d| Value::Timestamp(d.format("%Y-%m-%d").to_string())),
            "DATETIME" | "TIMESTAMP" => opt!(NaiveDateTime).map(|d| Value::Timestamp(fmt_dt(d))),
            "TIME" => {
                opt!(NaiveTime).map(|d| Value::Timestamp(d.format("%H:%M:%S%.f").to_string()))
            }
            "JSON" => opt!(serde_json::Value).map(|v| Value::Json(v.to_string())),
            "BLOB" | "TINYBLOB" | "MEDIUMBLOB" | "LONGBLOB" | "BINARY" | "VARBINARY" | "BIT"
            | "GEOMETRY" => opt!(Vec<u8>).map(Value::Bytes),
            _ => opt!(String).map(Value::Text),
        }
    };
    value.unwrap_or_else(|| {
        opt!(String)
            .map(Value::Text)
            .or_else(|| opt!(i64).map(Value::Int))
            .or_else(|| opt!(f64).map(Value::Float))
            .unwrap_or_else(|| Value::Unsupported(name))
    })
}

#[cfg(test)]
mod tests {
    use super::Value;

    #[test]
    fn formats_binary_values_with_a_cap() {
        assert_eq!(Value::Bytes(vec![0xde, 0xad]).display(), "0xdead");
        let big = vec![0xff; 100];
        let text = Value::Bytes(big).display();
        assert!(text.starts_with("0xff"));
        assert!(text.ends_with('…'));
    }

    #[test]
    fn formats_floats_without_noise() {
        assert_eq!(Value::Float(0.0).display(), "0");
        assert_eq!(Value::Float(42.5).display(), "42.5");
    }
}
