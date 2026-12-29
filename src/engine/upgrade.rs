//! Opening the node's database when an earlier version of the wallet wrote it.
//!
//! Cassis changed the layout of some tables without a migration, and drops the rows they had: the
//! payments the wallet funded and has yet to see claimed or refund, whose money would be lost with
//! them. So the file is copied before it is opened, and those rows are read from the copy, whose
//! bytes the new types still read. The copy is kept.

use std::path::Path;

use cassis_node::db::{
    Db, Invoice, InvoiceHash, PendingPayment, PendingPaymentHash, TransactionHash,
};
use redb::{Database, Key, ReadableDatabase, ReadableTable, TableDefinition, TableHandle};
use serde::de::DeserializeOwned;

/// A table only the new layout has.
const NEW_TABLE: &str = "UpfrontLedger@";

const CARRYING: &str = "wallet-v1.redb.carrying";
const COPY: &str = "wallet-v1.redb";

fn failed(dir: &Path, error: impl std::fmt::Display) -> String {
    format!("upgrade the payments in {}: {error}", dir.display())
}

/// Copy the node's database in `dir` if an earlier version wrote it. To call before opening it.
pub(crate) fn prepare(dir: &Path) -> Result<(), String> {
    let (path, carrying) = (dir.join("wallet.redb"), dir.join(CARRYING));
    if !path.exists() || carrying.exists() || dir.join(COPY).exists() || !is_old(&path)? {
        return Ok(());
    }
    let partial = dir.join("wallet-v1.redb.partial");
    std::fs::copy(&path, &partial).map_err(|e| failed(dir, e))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&partial)
        .and_then(|file| file.sync_all())
        .map_err(|e| failed(dir, e))?;
    std::fs::rename(&partial, &carrying).map_err(|e| failed(dir, e))
}

/// Bring what the copy made by [`prepare`] had pending to `db`, the database in `dir` once open.
pub(crate) fn finish(dir: &Path, db: &Db) -> Result<(), String> {
    let carrying = dir.join(CARRYING);
    if !carrying.exists() {
        return Ok(());
    }
    carry(&carrying, db).map_err(|e| failed(dir, e))?;
    std::fs::rename(&carrying, dir.join(COPY)).map_err(|e| failed(dir, e))
}

fn tables(path: &Path) -> Result<Vec<String>, String> {
    let failed = |e: &dyn std::fmt::Display| format!("read {}: {e}", path.display());
    let db = Database::open(path).map_err(|e| failed(&e))?;
    let tx = db.begin_read().map_err(|e| failed(&e))?;
    let tables = tx.list_tables().map_err(|e| failed(&e))?;
    Ok(tables.map(|table| table.name().to_owned()).collect())
}

fn is_old(path: &Path) -> Result<bool, String> {
    let tables = tables(path)?;
    Ok(!tables.is_empty() && !tables.iter().any(|name| name.starts_with(NEW_TABLE)))
}

fn rows<K: Key + 'static, T: DeserializeOwned>(
    path: &Path,
    entity: &str,
) -> Result<Vec<T>, String> {
    let Some(name) = tables(path)?.into_iter().find(|name| {
        let layout = name.strip_prefix(entity).and_then(|n| n.strip_prefix('@'));
        layout.is_some_and(|layout| !layout.contains('.'))
    }) else {
        return Ok(Vec::new());
    };
    let db = Database::open(path).map_err(|e| e.to_string())?;
    let tx = db.begin_read().map_err(|e| e.to_string())?;
    let table = tx
        .open_table(TableDefinition::<K, &[u8]>::new(&name))
        .map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for entry in table.iter().map_err(|e| e.to_string())? {
        let (_, bytes) = entry.map_err(|e| e.to_string())?;
        rows.push(postcard::from_bytes(bytes.value()).map_err(|e| format!("{entity} row: {e}"))?);
    }
    Ok(rows)
}

fn carry(from: &Path, db: &Db) -> Result<(), String> {
    for payment in rows::<PendingPaymentHash, PendingPayment>(from, "PendingPayment")? {
        let settled = db
            .transactions()
            .contains(TransactionHash(payment.payment_hash.0));
        if !settled.map_err(|e| e.to_string())? {
            db.pending_payments()
                .upsert(&payment)
                .map_err(|e| e.to_string())?;
        }
    }
    // Only an invoice through a gateway is laid out differently, and no wallet made those.
    match rows::<InvoiceHash, Invoice>(from, "Invoice") {
        Ok(invoices) => {
            for invoice in invoices {
                db.invoices().upsert(&invoice).map_err(|e| e.to_string())?;
            }
        }
        Err(error) => tracing::warn!("invoices of the previous version left out: {error}"),
    }
    Ok(())
}
