//! MySQL/MariaDB side of the SQL client. Every query runs through the **text**
//! protocol (`query_iter`), where the server renders each cell as bytes — so
//! `value_to_cell` never has to decode column types, whatever the schema.
//! DDL/DML statements go through the same call and surface `affected_rows`.

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, OptsBuilder, Value};

use super::{
    escape_mysql_literal, quote_mysql_ident, ColumnBrief, Outcome, SqlConnection, TableBrief,
    ROW_LIMIT,
};

/// Opens a connection, returning it alongside the server's version string.
/// `prefer_socket(false)` forces TCP: the default would try a local unix socket
/// for `localhost` hosts, which is never what a remote-client user means.
/// Connect timeout is applied by the command layer's `connect_bounded`.
pub async fn connect(conn: &SqlConnection) -> Result<(Conn, String), String> {
    let mut builder = OptsBuilder::default()
        .ip_or_hostname(conn.host.clone())
        .tcp_port(conn.port)
        .user(Some(conn.username.clone()))
        .pass(Some(conn.password.clone()))
        .prefer_socket(false);
    if let Some(db) = &conn.default_db {
        builder = builder.db_name(Some(db.clone()));
    }
    let mut handle = Conn::new(builder)
        .await
        .map_err(|e| format!("connect {}:{} failed: {e}", conn.host, conn.port))?;
    let version = version(&mut handle).await?;
    Ok((handle, version))
}

/// The server's `VERSION()` — shown next to the connection once it is live.
pub async fn version(conn: &mut Conn) -> Result<String, String> {
    let row: Option<String> = conn
        .query_first("SELECT VERSION()")
        .await
        .map_err(|e| format!("reading version failed: {e}"))?;
    Ok(row.unwrap_or_default())
}

/// Every schema the server shows (`information_schema.SCHEMATA`).
pub async fn databases(conn: &mut Conn) -> Result<Vec<String>, String> {
    let sql = "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME";
    let rows: Vec<String> = conn
        .query(sql)
        .await
        .map_err(|e| format!("listing databases failed: {e}"))?;
    Ok(rows)
}

/// Switches the session's default schema (`USE`). Persists on the connection,
/// so later statements resolve unqualified names against it.
pub async fn use_database(conn: &mut Conn, database: &str) -> Result<(), String> {
    conn.query_drop(format!("USE {}", quote_mysql_ident(database)))
        .await
        .map_err(|e| format!("USE `{database}` failed: {e}"))
}

/// Tables and views of one schema, views flagged for the tree's icon.
pub async fn tables(conn: &mut Conn, database: &str) -> Result<Vec<TableBrief>, String> {
    let sql = format!(
        "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = '{}' ORDER BY TABLE_NAME",
        escape_mysql_literal(database)
    );
    let mut result = conn
        .query_iter(sql)
        .await
        .map_err(|e| format!("listing tables failed: {e}"))?;
    let mut out = Vec::new();
    while let Some(row) = result
        .next()
        .await
        .map_err(|e| format!("listing tables failed: {e}"))?
    {
        let values = row.unwrap();
        if values.len() < 2 {
            continue;
        }
        out.push(TableBrief {
            name: value_to_cell(values[0].clone()).unwrap_or_default(),
            is_view: value_to_cell(values[1].clone())
                .is_some_and(|t| t.eq_ignore_ascii_case("VIEW")),
        });
    }
    let _ = result.drop_result().await;
    Ok(out)
}

/// Columns of one table, in declaration order, with type/nullability/key.
pub async fn columns(
    conn: &mut Conn,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnBrief>, String> {
    let sql = format!(
        "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY \
         FROM information_schema.COLUMNS \
         WHERE TABLE_SCHEMA = '{}' AND TABLE_NAME = '{}' \
         ORDER BY ORDINAL_POSITION",
        escape_mysql_literal(database),
        escape_mysql_literal(table)
    );
    let mut result = conn
        .query_iter(sql)
        .await
        .map_err(|e| format!("listing columns failed: {e}"))?;
    let mut out = Vec::new();
    while let Some(row) = result
        .next()
        .await
        .map_err(|e| format!("listing columns failed: {e}"))?
    {
        let values = row.unwrap();
        if values.len() < 4 {
            continue;
        }
        out.push(ColumnBrief {
            name: value_to_cell(values[0].clone()).unwrap_or_default(),
            data_type: value_to_cell(values[1].clone()).unwrap_or_default(),
            nullable: value_to_cell(values[2].clone())
                .is_some_and(|n| n.eq_ignore_ascii_case("YES")),
            key: value_to_cell(values[3].clone()).filter(|k| !k.is_empty()),
        });
    }
    let _ = result.drop_result().await;
    Ok(out)
}

/// Runs one statement. A non-empty column set means a result set was returned;
/// otherwise the statement was DDL/DML and `rows_affected` carries the count.
/// Rows past [`ROW_LIMIT`] are dropped (with `truncated` set) rather than
/// streamed — the query tool's contract is a bounded grid, not an export.
pub async fn execute(conn: &mut Conn, sql: &str) -> Result<Outcome, String> {
    let mut result = conn.query_iter(sql).await.map_err(|e| format!("{e}"))?;
    let mut outcome = Outcome {
        columns: result
            .columns_ref()
            .iter()
            .map(|c| c.name_str().into_owned())
            .collect(),
        ..Outcome::default()
    };
    let has_result_set = !outcome.columns.is_empty();
    while let Some(row) = result.next().await.map_err(|e| format!("{e}"))? {
        if outcome.rows.len() >= ROW_LIMIT {
            outcome.truncated = true;
            break;
        }
        outcome
            .rows
            .push(row.unwrap().into_iter().map(value_to_cell).collect());
    }
    if !has_result_set {
        outcome.rows_affected = Some(result.affected_rows());
    }
    // Drain any leftover packets (e.g. a trailing second result set) so the
    // connection is clean for the next statement.
    let _ = result.drop_result().await;
    Ok(outcome)
}

/// Renders one text-protocol cell. Text rows are `Bytes`/`NULL` in practice;
/// the numeric/date arms exist because the enum is shared with the binary
/// protocol the driver uses internally. Binary columns (BLOBs, bit strings)
/// are shown lossily as UTF-8 — a query grid has no better representation.
pub(crate) fn value_to_cell(value: Value) -> Option<String> {
    match value {
        Value::NULL => None,
        Value::Bytes(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Value::Int(i) => Some(i.to_string()),
        Value::UInt(u) => Some(u.to_string()),
        Value::Float(f) => Some(f.to_string()),
        Value::Double(d) => Some(d.to_string()),
        Value::Date(year, month, day, hour, minute, second, micros) => Some(format!(
            "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{micros:06}"
        )),
        Value::Time(negative, days, hour, minute, second, micros) => {
            let sign = if negative { "-" } else { "" };
            Some(format!(
                "{sign}{days}d {hour:02}:{minute:02}:{second:02}.{micros:06}"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_protocol_cells_render_as_strings() {
        assert_eq!(value_to_cell(Value::NULL), None);
        assert_eq!(
            value_to_cell(Value::Bytes(b"hello".to_vec())),
            Some("hello".to_string())
        );
        // Invalid UTF-8 is shown lossily, never an error — the grid must render.
        assert_eq!(
            value_to_cell(Value::Bytes(vec![0xff, 0xfe])),
            Some("\u{fffd}\u{fffd}".to_string())
        );
        assert_eq!(value_to_cell(Value::Int(-42)), Some("-42".to_string()));
        assert_eq!(value_to_cell(Value::UInt(42)), Some("42".to_string()));
    }

    #[test]
    fn date_and_time_cells_have_stable_formats() {
        assert_eq!(
            value_to_cell(Value::Date(2025, 3, 1, 4, 5, 6, 7)),
            Some("2025-03-01 04:05:06.000007".to_string())
        );
        assert_eq!(
            value_to_cell(Value::Time(true, 1, 2, 3, 4, 5)),
            Some("-1d 02:03:04.000005".to_string())
        );
    }
}
