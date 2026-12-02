//! Ledger appends without replaying the whole ledger (ADE read latency work,
//! 2026-12-01).
//!
//! Every write used to load all events and replay them to learn three things:
//! whether its operation was recorded already, the current record of each
//! aggregate it reads or writes, and the record its new event makes. With the
//! development app's ledger (8,666 events, 46 MB) one replay took 0.2–0.6 s
//! and a run start made dozens, holding the engine's one loop while the
//! screen's reads waited.
//!
//! Replay is a fold in which an aggregate's record is its last event's payload
//! plus that event's sequence (its compaction baseline when every event of it
//! was compacted away). So one append needs only:
//! - the operation: the event with the same `operation_id`, looked up through
//!   that column's UNIQUE index;
//! - an aggregate's current record: derived from that aggregate's last live
//!   event (or its latest compaction seed), exactly as replay derives it, and
//!   checked against the stored projection row (a difference fails the write,
//!   it is never repaired here);
//! - the new record: the replay step of the new event alone
//!   (`ledger_record_after_v1`, which `replay_ledger_v1` itself folds, and
//!   `compacted_record_after`, which the compacted replay folds).
//!
//! What does not change: one IMMEDIATE transaction per write, the order
//! classify → insert (with its source index) → reducer step → projection write
//! → commit, rollback of everything on any error, and the full replay check
//! wherever it ran before (admission `verify_projection_replay`,
//! materialization, compaction, erasure). Events are append-only (triggers);
//! the only writers that rewrite or delete them (erasure, compaction) verify
//! the full replay themselves, so the stored projection equals the replay of
//! the ledger after each of them and, by this module, after each append.
//!
//! Tests can switch a transaction to the old full replay (`oracle`) to compare
//! both on the same calls (`storage/tests/ledger_append.rs`).
use super::*;
use elsecrew_protocol::storage_v1::ledger_record_after_v1;
use std::collections::HashMap;

/// How replay reads this database (the same split as `replay_storage_ledger`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// No compaction seeds: `replay_ledger_v1`.
    Plain,
    /// V9+ with compaction seeds; an aggregate's seed is looked up alone.
    Compacted,
    /// V8 with compaction seeds: its seeds come from the full prefix check,
    /// loaded once per transaction.
    CompactedV8,
}

pub(super) struct LedgerAppend<'t, 'c> {
    transaction: &'t Transaction<'c>,
    shape: Shape,
    v8_seeds: Option<BTreeMap<(String, String), VerifiedCompactionPrefix>>,
    /// Records of aggregates this transaction appended to (latest wins).
    appended: BTreeMap<(String, String), Map<String, Value>>,
    /// Events this transaction appended, by operation.
    operations: HashMap<String, LedgerEventV1>,
    #[cfg(test)]
    oracle: Option<Oracle>,
}

/// The old algorithm, kept for comparison tests only: every event loaded,
/// the whole ledger replayed after each insert.
#[cfg(test)]
struct Oracle {
    events: Vec<LedgerEventV1>,
    projection: ProjectionStateV1,
}

#[cfg(test)]
thread_local! {
    static ORACLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `action` with every append of this thread on the old full replay.
#[cfg(test)]
pub(crate) fn with_full_replay_oracle<T>(action: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            ORACLE.with(|cell| cell.set(self.0));
        }
    }
    let _reset = Reset(ORACLE.with(|cell| cell.replace(true)));
    action()
}

impl<'t, 'c> LedgerAppend<'t, 'c> {
    pub(super) fn new(transaction: &'t Transaction<'c>) -> Result<Self, SidecarError> {
        let version = storage_schema_version(transaction)?;
        let lifetime = matches!(
            version,
            Some(
                STORAGE_LIFETIME_SCHEMA_VERSION_V8
                    | STORAGE_LIFETIME_SCHEMA_VERSION_V9
                    | STORAGE_LIFETIME_SCHEMA_VERSION_V10
                    | STORAGE_LIFETIME_SCHEMA_VERSION_V11
                    | STORAGE_LIFETIME_SCHEMA_VERSION_V12
                    | STORAGE_LIFETIME_SCHEMA_VERSION_V13
            )
        );
        let shape = if !lifetime || !has_compaction_prefix(transaction)? {
            Shape::Plain
        } else if version == Some(STORAGE_LIFETIME_SCHEMA_VERSION_V8) {
            Shape::CompactedV8
        } else {
            Shape::Compacted
        };
        let mut append = Self {
            transaction,
            shape,
            v8_seeds: None,
            appended: BTreeMap::new(),
            operations: HashMap::new(),
            #[cfg(test)]
            oracle: None,
        };
        #[cfg(test)]
        if ORACLE.with(|cell| cell.get()) {
            let events = load_events(transaction)?;
            let projection = replay_storage_ledger(transaction, &events)?;
            append.oracle = Some(Oracle { events, projection });
        }
        if shape == Shape::CompactedV8 {
            append.v8_seeds = Some(load_verified_compaction_seeds(transaction)?);
        }
        Ok(append)
    }

    /// What replaying the ledger (with this transaction's appends) makes of
    /// one aggregate's record, `None` when the ledger has nothing of it.
    pub(super) fn record(
        &self,
        aggregate_type: &str,
        aggregate_id: &str,
    ) -> Result<Option<Map<String, Value>>, SidecarError> {
        #[cfg(test)]
        if let Some(oracle) = &self.oracle {
            return Ok(projection_table(&oracle.projection, aggregate_type)
                .and_then(|table| table.get(aggregate_id))
                .cloned());
        }
        if let Some(record) = self
            .appended
            .get(&(aggregate_type.to_string(), aggregate_id.to_string()))
        {
            return Ok(Some(record.clone()));
        }
        let derived = self.ledger_record(aggregate_type, aggregate_id)?;
        let stored = stored_record(self.transaction, aggregate_type, aggregate_id)?;
        if derived != stored {
            return Err(SidecarError::new(
                "projectionMismatch",
                "stored projection does not match deterministic ledger replay",
            ));
        }
        Ok(derived)
    }

    fn ledger_record(
        &self,
        aggregate_type: &str,
        aggregate_id: &str,
    ) -> Result<Option<Map<String, Value>>, SidecarError> {
        let last: Option<(u64, String)> = self
            .transaction
            .query_row(
                "SELECT aggregate_sequence, canonical_json_payload FROM events \
                 WHERE aggregate_type=?1 AND aggregate_id=?2 \
                 ORDER BY aggregate_sequence DESC LIMIT 1;",
                params![aggregate_type, aggregate_id],
                |row| Ok((row_u64(row, 0)?, row.get(1)?)),
            )
            .optional()
            .map_err(sqlite_error)?;
        if let Some((sequence, payload)) = last {
            let mut record: Map<String, Value> = serde_json::from_str(&payload).map_err(|error| {
                SidecarError::new(
                    "storageContractViolation",
                    format!("canonical_json_payload must be valid JSON: {error}"),
                )
            })?;
            record.insert("last_event_sequence".to_string(), Value::from(sequence));
            return Ok(Some(record));
        }
        let seed = match self.shape {
            Shape::Plain => None,
            Shape::Compacted => latest_compaction_seed(self.transaction, aggregate_type, aggregate_id)?,
            Shape::CompactedV8 => self
                .v8_seeds
                .as_ref()
                .and_then(|seeds| seeds.get(&(aggregate_type.to_string(), aggregate_id.to_string())))
                .map(|seed| (seed.deleted_through, seed.baseline_json.clone())),
        };
        seed.map(|(deleted_through, baseline)| {
            let mut record: Map<String, Value> =
                serde_json::from_str(&baseline).map_err(|_| storage_v8_compaction_state_error())?;
            record.insert("last_event_sequence".to_string(), Value::from(deleted_through));
            Ok(record)
        })
        .transpose()
    }

    /// `classify_storage_operation` against the one event that holds the
    /// incoming operation, if any.
    pub(super) fn classify(&self, incoming: &LedgerEventV1) -> Result<OperationDecisionV1, SidecarError> {
        #[cfg(test)]
        if let Some(oracle) = &self.oracle {
            return classify_storage_operation(self.transaction, &oracle.events, incoming);
        }
        let live = match self.operations.get(&incoming.operation_id) {
            Some(event) => Some(event.clone()),
            None => self
                .transaction
                .query_row(
                    "SELECT event_id, operation_id, request_id, aggregate_type, aggregate_id, \
                     aggregate_sequence, event_type, payload_schema_version, canonical_json_payload, timestamp \
                     FROM events WHERE operation_id=?1;",
                    [&incoming.operation_id],
                    ledger_event_row,
                )
                .optional()
                .map_err(sqlite_error)?,
        };
        classify_storage_operation_against(self.transaction, live.as_ref(), incoming)
    }

    /// Inserts `event` (classified `Append`) and takes the reducer step for
    /// it. Its projection row is written by `write`.
    pub(super) fn append(&mut self, event: &LedgerEventV1) -> Result<(), SidecarError> {
        self.append_then(event, || Ok(()))
    }

    /// `append` with `after_insert` run between the insert and the reducer
    /// step, where the full replay used to start (failure injection).
    pub(super) fn append_then(
        &mut self,
        event: &LedgerEventV1,
        after_insert: impl FnOnce() -> Result<(), SidecarError>,
    ) -> Result<(), SidecarError> {
        #[cfg(test)]
        if let Some(oracle) = &mut self.oracle {
            insert_event(self.transaction, event)?;
            after_insert()?;
            oracle.events.push(event.clone());
            oracle.projection = replay_storage_ledger(self.transaction, &oracle.events)?;
            return Ok(());
        }
        let previous = self
            .record(&event.aggregate_type, &event.aggregate_id)?
            .map(|record| required_u64(&record, "last_event_sequence"))
            .transpose()?
            .unwrap_or(0);
        insert_event(self.transaction, event)?;
        after_insert()?;
        let record = match self.shape {
            Shape::Plain => ledger_record_after_v1(previous, event).map_err(storage_contract_error)?,
            Shape::Compacted | Shape::CompactedV8 => {
                // The compacted replay's own event checks, in its order.
                classify_operation_v1(&[], event).map_err(storage_contract_error)?;
                compacted_record_after(previous, event)?
            }
        };
        self.appended
            .insert((event.aggregate_type.clone(), event.aggregate_id.clone()), record);
        self.operations.insert(event.operation_id.clone(), event.clone());
        Ok(())
    }

    /// Writes the projection row of an appended event's aggregate (its record
    /// after every append of this transaction).
    pub(super) fn write(&self, event: &LedgerEventV1) -> Result<(), SidecarError> {
        #[cfg(test)]
        if let Some(oracle) = &self.oracle {
            return write_projection(self.transaction, event, &oracle.projection);
        }
        let record = self
            .appended
            .get(&(event.aggregate_type.clone(), event.aggregate_id.clone()))
            .ok_or_else(|| SidecarError::new("projectionMissing", "reducer omitted event aggregate"))?;
        write_projection_record(self.transaction, event, record)
    }
}

fn has_compaction_prefix(connection: &Connection) -> Result<bool, SidecarError> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM ledger_compaction_prefixes WHERE rowid>0 ORDER BY rowid LIMIT 1;",
            [],
            |row| row.get::<_, u32>(0),
        )
        .optional()
        .map_err(|_| storage_v8_compaction_state_error())?
        .is_some())
}

/// The seed `load_verified_compaction_seeds` (V9+) keeps for one aggregate:
/// its prefix with the highest deleted-through sequence, with its baseline.
fn latest_compaction_seed(
    connection: &Connection,
    aggregate_type: &str,
    aggregate_id: &str,
) -> Result<Option<(u64, String)>, SidecarError> {
    connection
        .query_row(
            "SELECT p.deleted_through_sequence, b.canonical_projection_json \
             FROM ledger_compaction_prefixes p \
             JOIN ledger_baselines b ON b.baseline_id=p.baseline_id \
             WHERE p.aggregate_type=?1 AND p.aggregate_id=?2 \
             ORDER BY p.deleted_through_sequence DESC LIMIT 1;",
            params![aggregate_type, aggregate_id],
            |row| Ok((row_u64(row, 0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| storage_v8_compaction_state_error())
}

/// One aggregate's stored projection row, as `load_projection` reads it.
fn stored_record(
    connection: &Connection,
    aggregate_type: &str,
    aggregate_id: &str,
) -> Result<Option<Map<String, Value>>, SidecarError> {
    if aggregate_type == "app_instance" {
        return connection
            .query_row(
                "SELECT sidecar_instance_id, pid, platform, started_at, heartbeat_at, clean_shutdown_at, last_event_sequence \
                 FROM app_instances WHERE sidecar_instance_id=?1;",
                [aggregate_id],
                |row| {
                    Ok(app_instance_record(
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row_u64(row, 6)?,
                    ))
                },
            )
            .optional()
            .map_err(sqlite_error);
    }
    let (table, column) = match aggregate_type {
        "project" => ("projects", "project_id"),
        "chat" => ("chats", "chat_id"),
        "run" => ("runs", "run_id"),
        "lock" => ("locks", "lock_id"),
        _ => {
            return Err(SidecarError::new(
                "aggregateUnsupported",
                "unknown aggregate type",
            ))
        }
    };
    let row: Option<(String, u64)> = connection
        .query_row(
            &format!("SELECT projection_json, last_event_sequence FROM {table} WHERE {column}=?1;"),
            [aggregate_id],
            |row| Ok((row.get(0)?, row_u64(row, 1)?)),
        )
        .optional()
        .map_err(sqlite_error)?;
    row.map(|(source, sequence)| {
        let mut value: Map<String, Value> = serde_json::from_str(&source).map_err(|error| {
            SidecarError::new(
                "projectionInvalid",
                format!("{table}.{aggregate_id} projection_json is invalid: {error}"),
            )
        })?;
        value.insert("last_event_sequence".to_string(), Value::from(sequence));
        Ok(value)
    })
    .transpose()
}
