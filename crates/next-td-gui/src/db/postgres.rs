//! PostgreSQL side of the SQL client. Everything — metadata, `SET search_path`,
//! user statements — runs through the **simple** query protocol
//! (`simple_query`): one statement string, no parameters, and every cell
//! arrives as text, so no column-type decoding is ever needed. (The prepared
//! protocol would return binary cells that a generic grid cannot decode
//! without a per-type table — exactly what this client avoids everywhere.)
//! The stream carries `RowDescription` up front, so even a zero-row `SELECT`
//! knows its column names.
//!
//! The tree's first level is a **schema**, not a database: PostgreSQL cannot
//! cross database boundaries on one connection, so the connection form fixes
//! the database and the tree browses schemas inside it (`SET search_path`).

use tokio_postgres::Client;
use tokio_postgres::NoTls;
use tokio_postgres::SimpleQueryMessage;
use tokio_postgres::SimpleQueryRow;

use super::{
    escape_pg_literal, quote_pg_ident, ColumnBrief, Outcome, SqlConnection, TableBrief, ROW_LIMIT,
};

/// Opens a connection, returning it alongside the server's version string.
/// The `Config` builder takes host/user/password as separate fields, so no
/// escaping of a URL-style DSN is involved. `NoTls`: v1 speaks plaintext TCP,
/// like the MySQL side.
pub async fn connect(conn: &SqlConnection) -> Result<(Client, String), String> {
    let mut config = tokio_postgres::Config::new();
    config
        .host(&conn.host)
        .port(conn.port)
        .user(&conn.username)
        .password(&conn.password)
        .application_name("next-term");
    if let Some(db) = &conn.default_db {
        config.dbname(db);
    }
    let (client, connection) = config
        .connect(NoTls)
        .await
        .map_err(|e| format!("connect {}:{} failed: {e}", conn.host, conn.port))?;
    // The driver requires the connection driver task to be spawned and kept
    // alive for the client to work; it exits when the client is dropped —
    // which is exactly what disconnect does with the manager-held handle. An
    // error here means the backend died; the next statement on the client
    // surfaces that to the user, so nothing is logged (the GUI has no
    // tracing subscriber).
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let version = version(&client).await?;
    Ok((client, version))
}

/// Runs one statement and maps each returned row through `map`.
/// The single chokepoint for the simple protocol: every helper below goes
/// through it, so none can drift onto the typed prepared protocol.
async fn query_rows<T>(
    client: &Client,
    sql: &str,
    context: &str,
    map: impl Fn(&SimpleQueryRow) -> T,
) -> Result<Vec<T>, String> {
    let messages = client
        .simple_query(sql)
        .await
        .map_err(|e| format!("{context} failed: {e}"))?;
    Ok(messages
        .into_iter()
        .filter_map(|message| match message {
            SimpleQueryMessage::Row(row) => Some(map(&row)),
            _ => None,
        })
        .collect())
}

/// Reads cell `i` of a simple-protocol row as an owned string; `None` for a
/// SQL NULL. A cell is always text here, so this cannot fail on a type.
fn cell(row: &SimpleQueryRow, i: usize) -> Option<String> {
    // The simple row's `try_get` has no FromSql generic — the return type is
    // fixed at `Option<&str>`, so the index is its only parameter.
    row.try_get(i).ok().flatten().map(str::to_string)
}

/// The server's `server_version` — shown next to the connection once live.
pub async fn version(client: &Client) -> Result<String, String> {
    query_rows(client, "SHOW server_version", "reading version", |row| {
        cell(row, 0).unwrap_or_default()
    })
    .await
    .map(|mut rows| rows.pop().unwrap_or_default())
}

/// User-visible schemas of the connected database. System schemas
/// (`pg_catalog`, `information_schema`, `pg_toast`…) are hidden the way every
/// GUI client hides them — they are noise for a query tool.
pub async fn databases(client: &Client) -> Result<Vec<String>, String> {
    query_rows(
        client,
        "SELECT nspname FROM pg_namespace \
         WHERE nspname NOT IN ('pg_catalog', 'information_schema') \
         AND nspname NOT LIKE 'pg\\_%' \
         ORDER BY nspname",
        "listing schemas",
        |row| cell(row, 0).unwrap_or_default(),
    )
    .await
}

/// Points `search_path` at one schema, so unqualified names in later
/// statements resolve inside it (the PostgreSQL equivalent of MySQL's `USE`).
pub async fn use_database(client: &Client, schema: &str) -> Result<(), String> {
    let sql = format!("SET search_path TO {}", quote_pg_ident(schema));
    client
        .simple_query(&sql)
        .await
        .map_err(|e| format!("SET search_path TO `{schema}` failed: {e}"))?;
    Ok(())
}

/// Tables and views of one schema, views flagged for the tree's icon.
pub async fn tables(client: &Client, schema: &str) -> Result<Vec<TableBrief>, String> {
    let sql = format!(
        "SELECT table_name, table_type FROM information_schema.tables \
         WHERE table_schema = '{}' ORDER BY table_name",
        escape_pg_literal(schema)
    );
    query_rows(client, &sql, "listing tables", |row| TableBrief {
        name: cell(row, 0).unwrap_or_default(),
        is_view: cell(row, 1).is_some_and(|t| t.eq_ignore_ascii_case("VIEW")),
    })
    .await
}

/// Columns of one table, in declaration order, with type and nullability.
/// `key` stays `None`: primary-key detection needs a constraint join that v1
/// does not carry (the MySQL key badge has no PostgreSQL twin yet).
pub async fn columns(
    client: &Client,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnBrief>, String> {
    let sql = format!(
        "SELECT column_name, data_type, is_nullable FROM information_schema.columns \
         WHERE table_schema = '{}' AND table_name = '{}' ORDER BY ordinal_position",
        escape_pg_literal(schema),
        escape_pg_literal(table)
    );
    query_rows(client, &sql, "listing columns", |row| ColumnBrief {
        name: cell(row, 0).unwrap_or_default(),
        data_type: cell(row, 1).unwrap_or_default(),
        nullable: cell(row, 2).is_some_and(|n| n.eq_ignore_ascii_case("YES")),
        key: None,
    })
    .await
}

/// Runs one user statement. `RowDescription` names the columns (even for a
/// zero-row `SELECT`); `CommandComplete` carries the affected/selected count,
/// which only becomes `rows_affected` for statements without a result set —
/// a result set's count is shown by the grid itself. Rows past
/// [`ROW_LIMIT`] are dropped (with `truncated` set) rather than streamed —
/// the query tool's contract is a bounded grid, not an export.
pub async fn execute(client: &Client, sql: &str) -> Result<Outcome, String> {
    let messages = client.simple_query(sql).await.map_err(|e| format!("{e}"))?;
    let mut outcome = Outcome::default();
    for message in messages {
        match message {
            SimpleQueryMessage::RowDescription(columns) => {
                if outcome.columns.is_empty() {
                    outcome.columns = columns.iter().map(|c| c.name().to_string()).collect();
                }
            }
            SimpleQueryMessage::Row(row) => {
                if outcome.rows.len() >= ROW_LIMIT {
                    outcome.truncated = true;
                    continue;
                }
                let cells = (0..row.columns().len()).map(|i| cell(&row, i)).collect();
                outcome.rows.push(cells);
            }
            // Empty columns = no `RowDescription` seen = not a result-set
            // statement, so the count `CommandComplete` carries is affected
            // rows. With columns present the `_` arm takes it: the grid
            // shows the count itself.
            SimpleQueryMessage::CommandComplete(rows) if outcome.columns.is_empty() => {
                outcome.rows_affected = Some(rows);
            }
            _ => {}
        }
    }
    Ok(outcome)
}
