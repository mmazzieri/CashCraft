//! CashCraft format 15 as logical records. Only the local schema supplies SQL identifiers.
use anyhow::{Context, Result, bail, ensure};
use cashcraft_engine::db::Db;
use cashcraft_engine::i18n::tr;
use rusqlite::{Connection, config::DbConfig, params_from_iter, types::Value as Sql};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

type Row = BTreeMap<String, Value>;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Item {
    table: String,
    row: Row,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    postings: Vec<Row>,
}
pub(super) type Book = BTreeMap<String, Item>;

fn tables(c: &Connection) -> Result<Vec<String>> {
    Ok(c.prepare(
        "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT IN
        ('repository_outbox','repository_state','ledger_turnover') ORDER BY name",
    )?
    .query_map([], |r| r.get(0))?
    .collect::<rusqlite::Result<_>>()?)
}
fn columns(c: &Connection, table: &str) -> Result<Vec<String>> {
    Ok(c.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY name")?
        .query_map([table], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn names(cols: &[String]) -> String {
    cols.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(",")
}
fn key(table: &str, row: &Row) -> Result<String> {
    let id = match table {
        "meta" => "key",
        "category_budgets" => "category_id",
        "valuations" => "entry_id",
        "sqlite_sequence" => "name",
        "rule_changes" => "run_id",
        _ => "id",
    };
    let value = row.get(id).ok_or_else(|| anyhow::anyhow!("missing key in {table}"))?;
    let suffix = if table == "rule_changes" {
        format!("/{}", row.get("posting_id").context("missing posting")?)
    } else {
        String::new()
    };
    Ok(format!("{table}/{value}{suffix}"))
}

pub(super) fn read(db: &Db) -> Result<Book> {
    let schema = Db::open_in_memory()?;
    let expected = tables(&schema.conn)?;
    ensure!(tables(&db.conn)? == expected, tr("unsupported CashCraft tables"));
    let mut book = Book::new();
    for t in expected {
        let cols = columns(&schema.conn, &t)?;
        ensure!(columns(&db.conn, &t)? == cols, "unsupported columns in {t}");
        let mut st = db.conn.prepare(&format!("SELECT {} FROM {t} ORDER BY rowid", names(&cols)))?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let mut row = Row::new();
            for (i, col) in cols.iter().enumerate() {
                let v = match r.get::<_, Sql>(i)? {
                    Sql::Null => Value::Null,
                    Sql::Integer(n) => Value::from(n),
                    Sql::Text(s) => Value::String(s),
                    _ => bail!("unsupported SQLite value in {t}"),
                };
                row.insert(col.clone(), v);
            }
            if t == "journal_postings" {
                let k = format!("entries/{}", row.get("entry_id").context("missing entry")?);
                book.get_mut(&k).ok_or_else(|| anyhow::anyhow!("orphan posting"))?.postings.push(row);
            } else if t != "meta" || row.get("key").and_then(Value::as_str) != Some("repository_tracking") {
                let k = key(&t, &row)?;
                ensure!(
                    book.insert(k, Item { table: t.clone(), row, postings: vec![] }).is_none(),
                    "duplicate CashCraft key"
                );
            }
        }
    }
    Ok(book)
}

fn insert(c: &Connection, table: &str, cols: &[String], row: &Row) -> Result<()> {
    ensure!(cols.iter().eq(row.keys()), "invalid columns in {table}");
    let values = row
        .values()
        .map(|v| match v {
            Value::Null => Ok(Sql::Null),
            Value::String(s) => Ok(Sql::Text(s.clone())),
            _ => v.as_i64().map(Sql::Integer).ok_or_else(|| anyhow::anyhow!("invalid field in {table}")),
        })
        .collect::<Result<Vec<_>>>()?;
    let marks = vec!["?"; cols.len()].join(",");
    c.prepare_cached(&format!("INSERT INTO {table}({}) VALUES({marks})", names(cols)))?
        .execute(params_from_iter(values))?;
    Ok(())
}

// The caller owns a dedicated connection. Keep the data and sync cursor in one SQLite commit.
// Restore an already balanced ledger as a unit, as for a backup. Never run SQL from the wire.
pub(super) fn transaction<T>(db: &Db, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let c = &db.conn;
    let triggers = DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER;
    let foreign = DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY;
    c.set_db_config(foreign, false)?;
    c.set_db_config(triggers, false)?;
    let result = db.atomically(f);
    c.set_db_config(triggers, true)?;
    c.set_db_config(foreign, true)?;
    result
}

pub(super) fn replace(db: &Db, book: &Book) -> Result<()> {
    let c = &db.conn;
    let schema = Db::open_in_memory()?;
    let mut layout = BTreeMap::new();
    for table in tables(&schema.conn)? {
        layout.insert(table.clone(), columns(&schema.conn, &table)?);
        c.execute(&format!("DELETE FROM {table}"), [])?;
    }
    let mut sequences = false;
    for (id, item) in book {
        let (table, cols) = layout.get_key_value(&item.table).ok_or_else(|| anyhow::anyhow!("unknown table"))?;
        ensure!(table != "journal_postings" && key(table, &item.row)? == *id, "invalid record key");
        if table == "sqlite_sequence" && !sequences {
            c.execute("DELETE FROM sqlite_sequence", [])?;
            sequences = true;
        }
        insert(c, table, cols, &item.row)?;
        for p in &item.postings {
            ensure!(table == "entries" && p.get("entry_id") == item.row.get("id"), "wrong posting owner");
            insert(c, "journal_postings", layout.get("journal_postings").context("missing postings")?, p)?;
        }
    }
    c.execute("UPDATE ledger_turnover SET total=(SELECT COALESCE(SUM(abs(amount)),0) FROM journal_postings)", [])?;
    ensure!(!c.prepare("PRAGMA foreign_key_check")?.exists([])?, tr("broken references"));
    ensure!(
        !c.prepare(
            "SELECT 1 FROM reconciled_postings rp JOIN reconciliations rc ON rc.id=rp.reconciliation_id
        WHERE rc.state='finished' AND rp.released=0 AND NOT EXISTS (
          SELECT 1 FROM journal_postings p JOIN entries e ON e.id=p.entry_id
          WHERE p.id=rp.posting_id AND rp.amount=p.amount AND rp.ledger_account_id=p.ledger_account_id
          AND rp.date=COALESCE(p.date,e.date) AND p.cleared=1)"
        )?
        .exists([])?,
        tr("reconciled posting changed")
    );
    ensure!(
        c.prepare("SELECT 1 FROM posting_ids WHERE id=1 AND last>=COALESCE((SELECT MAX(id) FROM journal_postings),0)")?
            .exists([])?,
        tr("invalid posting counter")
    );
    ensure!(db.verify_ledger()?.problems.is_empty() && db.trial_balance(None)?.is_zero(), tr("invalid ledger"));
    ensure!(read(db)? == *book, tr("CashCraft round trip changed the data"));
    db.check_repository_bounds()?;
    db.check_repository_credit()?;
    ensure!(
        !c.prepare(
            "SELECT quote_id FROM sale_documents WHERE quote_id IS NOT NULL GROUP BY quote_id HAVING COUNT(*)>1"
        )?
        .exists([])?,
        tr("multiple invoices for one quote")
    );
    ensure!(!c.prepare("SELECT v.account_id FROM valuations v JOIN entries e ON v.entry_id=e.id GROUP BY v.account_id,e.date HAVING COUNT(*)>1")?.exists([])?,tr("multiple valuations for one account on the same day"));
    Ok(())
}

// Choose a whole document, including lines recreated under new IDs. Two drafts made
// from one quote, or values for one account/day, represent the same logical change.
fn groups(book: &Book) -> Result<BTreeMap<String, BTreeMap<&str, &Item>>> {
    let mut owners = BTreeMap::new();
    for (id, item) in book {
        if item.table == "sale_documents" {
            let group = item
                .row
                .get("quote_id")
                .and_then(Value::as_i64)
                .map_or_else(|| id.clone(), |quote| format!("invoice_for/{quote}"));
            owners.insert(id.clone(), group);
        } else if item.table == "valuations" {
            let entry = format!("entries/{}", item.row.get("entry_id").context("missing valuation entry")?);
            let date = book.get(&entry).and_then(|v| v.row.get("date")).context("missing valuation date")?;
            let group =
                format!("valuation/{}/{date}", item.row.get("account_id").context("missing investment account")?);
            owners.insert(entry, group.clone());
            owners.insert(id.clone(), group);
        }
    }
    let mut result = BTreeMap::new();
    for (id, item) in book {
        let group = if item.table == "sale_lines" {
            let owner = format!("sale_documents/{}", item.row.get("document_id").context("missing document id")?);
            owners.get(&owner).context("orphan sale line")?
        } else {
            owners.get(id).unwrap_or(id)
        };
        result.entry(group.clone()).or_insert_with(BTreeMap::new).insert(id.as_str(), item);
    }
    Ok(result)
}

pub(super) fn merge(
    base: &Book,
    local: &Book,
    remote: &Book,
    choice: Option<super::Choice>,
) -> Result<(Book, Vec<String>)> {
    let mut merged = Book::new();
    let mut conflicts = vec![];
    let (old, here, there) = (groups(base)?, groups(local)?, groups(remote)?);
    for k in here.keys().chain(there.keys()).collect::<BTreeSet<_>>() {
        let (b, l, r) = (old.get(k), here.get(k), there.get(k));
        let take = if l == b || l == r {
            r
        } else if r == b {
            l
        } else if let (Some(left), Some(right)) = (local.get(k), remote.get(k))
            && matches!(left.table.as_str(), "posting_ids" | "sqlite_sequence")
        {
            let field = if left.table == "posting_ids" { "last" } else { "seq" };
            if left.row.get(field).and_then(Value::as_i64) > right.row.get(field).and_then(Value::as_i64) {
                l
            } else {
                r
            }
        } else {
            conflicts.push(k.clone());
            match choice {
                Some(super::Choice::Local) => l,
                _ => r,
            }
        };
        if let Some(group) = take {
            for (&key, &item) in group {
                ensure!(merged.insert(key.to_owned(), item.clone()).is_none(), tr("duplicate CashCraft record"));
            }
        }
    }
    if choice.is_none() && !conflicts.is_empty() {
        return Ok((merged, conflicts));
    }
    for version in [local, remote] {
        protect_issued(version, &merged)?;
    }
    Ok((merged, conflicts))
}

// An issued invoice can only be corrected by a credit note. A concurrent edit of the
// draft on another device must never be merged into the issued document.
fn protect_issued(source: &Book, merged: &Book) -> Result<()> {
    let mut issued = BTreeSet::new();
    for (key, item) in source {
        if item.table == "sale_documents" && item.row.get("status").and_then(Value::as_str) == Some("issued") {
            ensure!(merged.get(key) == Some(item), tr("issued invoice changed"));
            issued.insert(item.row.get("id").and_then(Value::as_i64).context("invalid invoice")?);
        }
    }
    for (key, line) in source.iter().chain(merged) {
        if line.table == "sale_lines"
            && line.row.get("document_id").and_then(Value::as_i64).is_some_and(|id| issued.contains(&id))
        {
            if let (Some(old), Some(new)) = (source.get(key), merged.get(key))
                && let Some(id) = old.row.get("category_id").and_then(Value::as_i64)
                && !merged.contains_key(&format!("categories/{id}"))
            {
                let mut cleared = old.clone();
                cleared.row.insert("category_id".into(), Value::Null);
                if &cleared == new {
                    continue;
                }
            }
            ensure!(source.get(key) == merged.get(key), tr("issued invoice lines changed"));
        }
    }
    Ok(())
}
