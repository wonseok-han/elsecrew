//! Appends that look the ledger up (`storage::ledger_append`) against the old
//! full replay on every call (ADE read latency work, 2026-12-01).
//!
//! The same random scripts run on two databases: one with the lookups, one
//! with every append of its transaction on the old algorithm (all events
//! loaded, the whole ledger replayed after each insert). Each step must give
//! the same outcome (the same error kind and detail too), the same ledger and
//! the same projection, and the lookup database must pass the admission check
//! `verify_projection_replay` (stored projection = deterministic replay of the
//! ledger) after every step. Steps include duplicate and conflicting
//! operations, wrong sequences, mismatched and non-canonical payloads, reused
//! event IDs, guarded batches whose guard fails, injected failures after the
//! insert, follow-ups against stale records, compaction (so the lookup reads
//! compaction seeds) and reopening the database.
use super::*;
use crate::storage::ledger_append::with_full_replay_oracle;
use crate::storage_lifetime::scheduler::CooperativeScheduler;
use std::sync::atomic::AtomicBool;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    /// `Storage::open`: exact V8, no compaction.
    LegacyV8,
    /// `Storage::open_for_admission`: V10, compaction by the scheduler.
    AdmissionV10,
    /// The product's macOS storage: V13 with durable output, compaction.
    DurableV13,
}

fn open(shape: Shape, path: &Path) -> Storage {
    let never = AtomicBool::new(false);
    match shape {
        Shape::LegacyV8 => Storage::open(path).unwrap(),
        Shape::AdmissionV10 => Storage::open_for_admission(path, &never).unwrap(),
        Shape::DurableV13 => Storage::open_durable_output_for_test(path).unwrap(),
    }
}

const PROJECTS: [&str; 3] = ["project_la_1", "project_la_2", "project_la_3"];
const CHATS: [&str; 4] = ["chat_la_1", "chat_la_2", "chat_la_3", "chat_la_4"];
const RUNS: [&str; 3] = ["run_la_1", "run_la_2", "run_la_3"];
const LOCKS: [&str; 2] = ["lock_la_1", "lock_la_2"];
const APPS: [&str; 2] = ["sidecar_la_1", "sidecar_la_2"];

fn payload(kind: &str, id: &str, note: u64) -> Map<String, Value> {
    let value = match kind {
        "project" => {
            let index = PROJECTS.iter().position(|p| *p == id).unwrap();
            json!({"project_id":id,"canonical_path":format!("/fixture/ledger-append-{index}"),"note":note})
        }
        "chat" => {
            let index = CHATS.iter().position(|c| *c == id).unwrap();
            json!({
                "chat_id":id,"project_id":PROJECTS[index % 2],
                "worktree_id":format!("worktree_{id}"),"workspace_identity":format!("workspace_{id}"),
                "state":"draft","record":{"chatId":id,"taskId":format!("task_{id}"),"worktreeId":format!("worktree_{id}")},
                "last_message":null,"durable_event_sequence":0,"note":note,
            })
        }
        "run" => {
            let index = RUNS.iter().position(|r| *r == id).unwrap();
            json!({"run_id":id,"chat_id":if index == 0 { Value::Null } else { json!(CHATS[index]) },"state":"succeeded","worktree_path":null,"note":note})
        }
        "app_instance" => json!({
            "sidecar_instance_id":id,"pid":4000 + note % 1000,"platform":"darwin",
            "started_at":"2026-12-01T00:00:00Z","heartbeat_at":"2026-12-01T00:00:01Z",
            "clean_shutdown_at":if note % 2 == 0 { json!("2026-12-01T00:00:02Z") } else { Value::Null },
        }),
        "lock" => json!({
            "lock_id":id,"project_id":PROJECTS[0],"writer_run_id":null,"worktree_path":"/fixture/ledger-append-worktree",
            "poisoned":false,"recovery_required":false,"evidence":{"note":note},
        }),
        _ => unreachable!(),
    };
    value.as_object().unwrap().clone()
}

fn upsert(kind: &'static str, id: &str, operation: String, note: u64) -> ProjectionUpsert {
    ProjectionUpsert {
        aggregate_type: kind,
        aggregate_id: id.to_string(),
        operation_id: operation,
        request_id: Some(format!("req_{note}")),
        payload: payload(kind, id, note),
    }
}

/// One step's outcome as both databases must report it.
type Outcome = Result<String, (String, String)>;

fn outcome<T: std::fmt::Debug>(result: Result<T, SidecarError>) -> Outcome {
    result
        .map(|value| format!("{value:?}"))
        .map_err(|error| (error.kind().to_string(), error.detail().to_string()))
}

/// The ledger without what each append makes up itself (event IDs and
/// timestamps of upserts).
fn ledger_facts(storage: &Storage) -> Vec<(String, String, String, u64, String)> {
    load_events(&storage.connection)
        .unwrap()
        .into_iter()
        .map(|e| (e.operation_id, e.aggregate_type, e.aggregate_id, e.aggregate_sequence, e.canonical_json_payload))
        .collect()
}

fn current_sequence(storage: &Storage, kind: &str, id: &str) -> u64 {
    let projection = load_projection(&storage.connection).unwrap();
    projection_table(&projection, kind)
        .and_then(|table| table.get(id))
        .and_then(|record| record.get("last_event_sequence").and_then(Value::as_u64))
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
enum Step {
    Batch(Vec<(&'static str, &'static str, Option<usize>)>, Vec<(&'static str, &'static str, i64)>),
    Single(&'static str, &'static str, Option<usize>),
    Event(EventCase),
    Failure(&'static str, &'static str),
    Followup(&'static str, bool),
    Compact(u32),
    /// Compaction needs more than a thousand events of one aggregate.
    Pad(&'static str, &'static str),
    Reopen,
}

#[derive(Debug, Clone)]
enum EventCase {
    Next(&'static str, &'static str),
    Gap(&'static str, &'static str),
    Stale(&'static str, &'static str),
    Repeat(usize),
    ReuseOperation(usize),
    ReuseEventId(usize),
    WrongId(&'static str, &'static str),
    NonCanonical(&'static str, &'static str),
}

fn aggregate(rng: &mut Rng) -> (&'static str, &'static str) {
    match rng.below(5) {
        4 => ("app_instance", *rng.pick(&APPS)),
        0 => ("project", *rng.pick(&PROJECTS)),
        1 => ("chat", *rng.pick(&CHATS)),
        2 => ("run", *rng.pick(&RUNS)),
        _ => ("lock", *rng.pick(&LOCKS)),
    }
}

fn script(rng: &mut Rng, steps: usize, compaction: bool) -> Vec<Step> {
    let mut script = Vec::new();
    // Everything another record refers to exists first.
    script.push(Step::Batch(PROJECTS.iter().map(|p| ("project", *p, None)).collect(), Vec::new()));
    script.push(Step::Batch(CHATS.iter().map(|c| ("chat", *c, None)).collect(), Vec::new()));
    let pad_at = if compaction { rng.below(steps as u64 / 3) as usize } else { usize::MAX };
    for index in 0..steps {
        if index == pad_at {
            let (kind, id) = *rng.pick(&[("project", PROJECTS[0]), ("chat", CHATS[1])]);
            script.push(Step::Pad(kind, id));
            script.push(Step::Compact(400));
        }
        let reuse = |rng: &mut Rng| (rng.below(5) == 0).then(|| rng.below(1_000) as usize);
        script.push(match rng.below(if compaction { 20 } else { 18 }) {
            0..=5 => {
                let batch = (0..1 + rng.below(3)).map(|_| {
                    let (kind, id) = aggregate(rng);
                    (kind, id, reuse(rng))
                }).collect();
                let guards = (0..rng.below(3)).map(|_| {
                    let kind = *rng.pick(&["project", "chat", "lock"]);
                    let id = match kind { "project" => *rng.pick(&PROJECTS), "chat" => *rng.pick(&CHATS), _ => *rng.pick(&LOCKS) };
                    (kind, id, *rng.pick(&[0, 0, 0, -1, 1]))
                }).collect();
                Step::Batch(batch, guards)
            }
            6..=7 => {
                let (kind, id) = aggregate(rng);
                Step::Single(kind, id, reuse(rng))
            }
            8..=13 => {
                let (kind, id) = aggregate(rng);
                Step::Event(match rng.below(8) {
                    0 | 1 => EventCase::Next(kind, id),
                    2 => EventCase::Gap(kind, id),
                    3 => EventCase::Stale(kind, id),
                    4 => EventCase::Repeat(rng.below(1_000) as usize),
                    5 => EventCase::ReuseOperation(rng.below(1_000) as usize),
                    6 => if rng.below(2) == 0 { EventCase::ReuseEventId(rng.below(1_000) as usize) } else { EventCase::WrongId(kind, id) },
                    // A non-canonical payload passes the compacted replay
                    // (old and new alike) and is refused only at the next
                    // reopen; product writers never make one. Plain only.
                    _ if !compaction => EventCase::NonCanonical(kind, id),
                    _ => EventCase::Next(kind, id),
                })
            }
            14..=15 => {
                let (kind, id) = aggregate(rng);
                Step::Failure(kind, id)
            }
            16 => Step::Followup(*rng.pick(&CHATS), rng.below(3) == 0),
            17 => Step::Reopen,
            _ => Step::Compact(1 + rng.below(40) as u32),
        });
    }
    script
}

struct Run {
    storage: Option<Storage>,
    _root: TempDir,
    path: PathBuf,
    shape: Shape,
    oracle: bool,
    operations: Vec<String>,
    events: Vec<LedgerEventV1>,
    counter: u64,
    scheduler: CooperativeScheduler,
}

impl Run {
    fn storage(&self) -> &Storage {
        self.storage.as_ref().unwrap()
    }

    fn exec<T>(&mut self, action: impl FnOnce(&mut Storage) -> T) -> T {
        let storage = self.storage.as_mut().unwrap();
        if self.oracle {
            with_full_replay_oracle(|| action(storage))
        } else {
            action(storage)
        }
    }

    fn operation(&mut self, reuse: Option<usize>) -> String {
        match reuse.filter(|_| !self.operations.is_empty()) {
            Some(index) => self.operations[index % self.operations.len()].clone(),
            None => {
                self.counter += 1;
                let operation = format!("op_la_{}", self.counter);
                self.operations.push(operation.clone());
                operation
            }
        }
    }

    fn explicit(&mut self, kind: &str, id: &str, sequence: u64, note: u64) -> LedgerEventV1 {
        self.counter += 1;
        let operation = format!("op_la_event_{}", self.counter);
        self.operations.push(operation.clone());
        event(
            &format!("evt_la_{}", self.counter),
            &operation,
            kind,
            id,
            sequence,
            Value::Object(payload(kind, id, note)),
            "2026-12-01T00:00:00Z",
        )
    }

    fn apply(&mut self, step: &Step) -> Outcome {
        self.counter += 1;
        let note = self.counter;
        match step {
            Step::Batch(items, guards) => {
                let upserts: Vec<_> = items
                    .iter()
                    .map(|(kind, id, reuse)| {
                        let operation = self.operation(*reuse);
                        upsert(kind, id, operation, note)
                    })
                    .collect();
                let expected: Vec<(&str, &str, u64)> = guards
                    .iter()
                    .map(|(kind, id, delta)| (*kind, *id, current_sequence(self.storage(), kind, id).saturating_add_signed(*delta)))
                    .collect();
                outcome(self.exec(|storage| storage.upsert_projection_records_atomic_checked(upserts, &expected)))
            }
            Step::Single(kind, id, reuse) => {
                let operation = self.operation(*reuse);
                let payload = payload(kind, id, note);
                outcome(self.exec(|storage| storage.upsert_projection_record(kind, id, &operation, None, payload)))
            }
            Step::Failure(kind, id) => {
                let sequence = current_sequence(self.storage(), kind, id) + 1;
                let event = self.explicit(kind, id, sequence, note);
                outcome(self.exec(|storage| storage.append_event_with_failure(&event, Some(AppendFailurePoint::AfterEventInsertBeforeProjection))))
            }
            Step::Followup(chat, stale) => {
                let Some(mut expected) = self.storage().projection_record("chat", chat).unwrap() else {
                    return Ok("no chat".into());
                };
                if *stale {
                    expected.insert("note".into(), json!("stale"));
                }
                let operation = self.operation(None);
                let payload = payload("chat", chat, note);
                outcome(self.exec(|storage| storage.append_followup_checked(chat, &operation, &expected, payload)))
            }
            Step::Event(case) => {
                let event = match case {
                    EventCase::Next(kind, id) => {
                        let sequence = current_sequence(self.storage(), kind, id) + 1;
                        self.explicit(kind, id, sequence, note)
                    }
                    EventCase::Gap(kind, id) => {
                        let sequence = current_sequence(self.storage(), kind, id) + 2;
                        self.explicit(kind, id, sequence, note)
                    }
                    EventCase::Stale(kind, id) => {
                        let sequence = current_sequence(self.storage(), kind, id).max(1);
                        self.explicit(kind, id, sequence, note)
                    }
                    EventCase::Repeat(index) => match self.events.len() {
                        0 => return Ok("nothing to repeat".into()),
                        n => self.events[index % n].clone(),
                    },
                    EventCase::ReuseOperation(index) => match self.events.len() {
                        0 => return Ok("nothing to reuse".into()),
                        n => {
                            let mut event = self.events[index % n].clone();
                            event.event_id = format!("evt_la_other_{note}");
                            event
                        }
                    },
                    EventCase::ReuseEventId(index) => match self.events.len() {
                        0 => return Ok("nothing to reuse".into()),
                        n => {
                            let earlier = self.events[index % n].event_id.clone();
                            let (kind, id) = ("project", PROJECTS[0]);
                            let sequence = current_sequence(self.storage(), kind, id) + 1;
                            let mut event = self.explicit(kind, id, sequence, note);
                            event.event_id = earlier;
                            event
                        }
                    },
                    EventCase::WrongId(kind, id) => {
                        let sequence = current_sequence(self.storage(), kind, id) + 1;
                        let mut event = self.explicit(kind, id, sequence, note);
                        let mut value: Map<String, Value> = serde_json::from_str(&event.canonical_json_payload).unwrap();
                        let field = match *kind { "project" => "project_id", "chat" => "chat_id", "run" => "run_id", "app_instance" => "sidecar_instance_id", _ => "lock_id" };
                        value.insert(field.into(), json!("someone_else"));
                        event.canonical_json_payload = canonical_json_v1(Value::Object(value)).unwrap();
                        event
                    }
                    EventCase::NonCanonical(kind, id) => {
                        let sequence = current_sequence(self.storage(), kind, id) + 1;
                        let mut event = self.explicit(kind, id, sequence, note);
                        event.canonical_json_payload = event.canonical_json_payload.replacen('{', "{ ", 1);
                        event
                    }
                };
                let result = self.exec(|storage| storage.append_event(&event));
                if result.is_ok() {
                    self.events.push(event);
                }
                outcome(result)
            }
            Step::Compact(ticks) => {
                let mut results = Vec::new();
                for _ in 0..*ticks {
                    results.push(format!("{:?}", self.scheduler.tick(self.storage.as_mut().unwrap())));
                }
                Ok(results.join(","))
            }
            Step::Pad(kind, id) => outcome(self.storage.as_mut().unwrap().pad_ledger_for_test(kind, id, 1_010)),
            Step::Reopen => {
                self.storage().checkpoint().unwrap();
                // Closed first: admission takes the file for itself.
                drop(self.storage.take());
                self.storage = Some(open(self.shape, &self.path));
                self.scheduler = CooperativeScheduler::default();
                Ok("reopened".into())
            }
        }
    }
}

fn compare(shape: Shape, seed: u64, steps: usize) {
    let compaction = shape != Shape::LegacyV8;
    let script = script(&mut Rng(seed), steps, compaction);
    let make = |oracle: bool| {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("ledger.sqlite3");
        Run {
            storage: Some(open(shape, &path)),
            _root: root,
            path,
            shape,
            oracle,
            operations: Vec::new(),
            events: Vec::new(),
            counter: 0,
            scheduler: CooperativeScheduler::default(),
        }
    };
    let (mut lookup, mut oracle) = (make(false), make(true));
    let mut compacted = false;
    for (index, step) in script.iter().enumerate() {
        let a = lookup.apply(step);
        let b = oracle.apply(step);
        let at = format!("{shape:?} seed {seed} step {index} {step:?}");
        assert_eq!(a, b, "{at}: outcomes differ");
        assert_eq!(ledger_facts(lookup.storage()), ledger_facts(oracle.storage()), "{at}: ledgers differ");
        assert_eq!(load_projection(&lookup.storage().connection).unwrap(), load_projection(&oracle.storage().connection).unwrap(), "{at}: projections differ");
        verify_projection_replay(&lookup.storage().connection).unwrap_or_else(|error| panic!("{at}: stored projection is not the replay: {error}"));
        compacted |= lookup
            .storage()
            .connection
            .query_row("SELECT EXISTS(SELECT 1 FROM ledger_compaction_prefixes)", [], |row| row.get::<_, bool>(0))
            .unwrap();
    }
    // The database the lookups wrote opens again through admission.
    let before = load_projection(&lookup.storage().connection).unwrap();
    drop(lookup.storage.take());
    let reopened = open(shape, &lookup.path);
    assert_eq!(load_projection(&reopened.connection).unwrap(), before);
    if compaction {
        assert!(compacted, "{shape:?} seed {seed}: the script never compacted, the seed lookups went untested");
    }
}

#[test]
fn appends_by_lookup_equal_the_full_replay_on_every_step() {
    for seed in 1..=6u64 {
        compare(Shape::LegacyV8, seed * 7919, 70);
    }
}

#[test]
fn appends_by_lookup_equal_the_full_replay_with_compaction_and_reopening() {
    for seed in 1..=4u64 {
        compare(Shape::AdmissionV10, seed * 104_729, 70);
        compare(Shape::DurableV13, seed * 15_485_863, 70);
    }
}

/// A stored projection row that differs from the ledger refuses the write
/// (the old replay overwrote that one row and left the rest to the next
/// start's check); nothing is written.
#[test]
fn a_stored_record_that_differs_from_the_ledger_refuses_the_write() {
    let (_root, path) = database();
    let mut storage = Storage::open(&path).unwrap();
    storage
        .upsert_projection_records_atomic(vec![upsert("project", PROJECTS[0], "op_la_tamper_1".into(), 1)])
        .unwrap();
    storage
        .connection
        .execute("UPDATE projects SET projection_json=json_set(projection_json,'$.note',99) WHERE project_id=?1", [PROJECTS[0]])
        .unwrap();
    let before = ledger_facts(&storage);
    let error = storage
        .upsert_projection_records_atomic(vec![upsert("project", PROJECTS[0], "op_la_tamper_2".into(), 2)])
        .unwrap_err();
    assert_eq!(error.kind(), "projectionMismatch");
    assert_eq!(ledger_facts(&storage), before);
    assert!(verify_projection_replay(&storage.connection).is_err());
}

/// Two upserts of one aggregate in one batch: the second sees the first
/// (sequence 2, and its record is the one written).
#[test]
fn a_batch_sees_its_own_earlier_appends() {
    let (_root, path) = database();
    let mut storage = Storage::open(&path).unwrap();
    let outcomes = storage
        .upsert_projection_records_atomic(vec![
            upsert("project", PROJECTS[0], "op_la_twice_1".into(), 1),
            upsert("project", PROJECTS[0], "op_la_twice_2".into(), 2),
        ])
        .unwrap();
    assert_eq!(outcomes, vec![AppendOutcome::Committed, AppendOutcome::Committed]);
    let record = storage.projection_record("project", PROJECTS[0]).unwrap().unwrap();
    assert_eq!(record["last_event_sequence"], 2);
    assert_eq!(record["note"], 2);
    verify_projection_replay(&storage.connection).unwrap();
}

/// A project event made by this test (its own IDs and timestamp).
fn project_event(id: &str, sequence: u64, note: u64) -> LedgerEventV1 {
    event(
        &format!("evt_cb_{id}_{sequence}"),
        &format!("op_cb_{id}_{sequence}"),
        "project",
        id,
        sequence,
        Value::Object(payload("project", id, note)),
        "2026-12-01T00:00:00Z",
    )
}

/// Maintenance (lifetime records, then compaction) until it has nothing left.
fn compact_to_rest(storage: &mut Storage) {
    let mut scheduler = CooperativeScheduler::default();
    for _ in 0..5_000 {
        let result = scheduler.tick(storage).unwrap();
        if result == crate::storage_lifetime::scheduler::MaintenanceTickResult::NoWork && scheduler.is_dormant() {
            return;
        }
    }
    panic!("maintenance did not come to rest");
}

fn prefixes(storage: &Storage, id: &str) -> Vec<u64> {
    let mut statement = storage
        .connection
        .prepare("SELECT deleted_through_sequence FROM ledger_compaction_prefixes WHERE aggregate_type='project' AND aggregate_id=?1 ORDER BY deleted_through_sequence")
        .unwrap();
    statement.query_map([id], |row| row_u64(row, 0)).unwrap().collect::<Result<_, _>>().unwrap()
}

fn live_sequences(storage: &Storage, id: &str) -> (u64, u64) {
    storage
        .connection
        .query_row("SELECT min(aggregate_sequence), max(aggregate_sequence) FROM events WHERE aggregate_type='project' AND aggregate_id=?1", [id], |row| Ok((row_u64(row, 0)?, row_u64(row, 1)?)))
        .unwrap()
}

/// PR #28 review I3: the compaction boundary and retries, pinned rather than
/// left to the random scripts. On V10 and V13, for the lookups and the old
/// full replay alike: after a compaction deletes an aggregate's early events,
/// the same event again is a no-op and the same operation with other content
/// a conflict (both judged against the frozen receipt); an event whose first
/// attempt failed after its insert commits when retried; and after a second
/// compaction with a later cutoff the next writes continue the sequence.
#[test]
fn compaction_boundaries_and_retries_behave_alike_with_and_without_lookups() {
    const P: &str = "project_la_1";
    for shape in [Shape::AdmissionV10, Shape::DurableV13] {
        let mut outcomes: Vec<Vec<Outcome>> = Vec::new();
        let mut projections = Vec::new();
        for oracle in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("ledger.sqlite3");
            let mut storage = open(shape, &path);
            let mut run = |storage: &mut Storage, action: &mut dyn FnMut(&mut Storage) -> Outcome| {
                if oracle { with_full_replay_oracle(|| action(storage)) } else { action(storage) }
            };
            let mut seen = Vec::new();
            for sequence in 1..=1_012 {
                let event = project_event(P, sequence, sequence);
                assert_eq!(run(&mut storage, &mut |s| outcome(s.append_event(&event))), Ok("Committed".into()));
            }
            compact_to_rest(&mut storage);
            let first_cutoff = *prefixes(&storage, P).last().expect("the first compaction made a prefix");
            assert!(live_sequences(&storage, P).0 > 1, "event 1 was compacted away");

            // The very first event again, and its operation with other content.
            let first = project_event(P, 1, 1);
            seen.push(run(&mut storage, &mut |s| outcome(s.append_event(&first))));
            let mut changed = first.clone();
            changed.canonical_json_payload = canonical_json_v1(Value::Object(payload("project", P, 999))).unwrap();
            seen.push(run(&mut storage, &mut |s| outcome(s.append_event(&changed))));
            // An event whose first attempt failed after its insert, retried.
            let next = project_event(P, 1_013, 1_013);
            seen.push(run(&mut storage, &mut |s| outcome(s.append_event_with_failure(&next, Some(AppendFailurePoint::AfterEventInsertBeforeProjection)))));
            assert_eq!(live_sequences(&storage, P).1, 1_012, "the failed attempt left nothing");
            seen.push(run(&mut storage, &mut |s| outcome(s.append_event(&next))));
            // Retried again before maintenance wrote its receipt: refused
            // without writing (as before this change); after it, a no-op.
            seen.push(run(&mut storage, &mut |s| outcome(s.append_event(&next))));
            compact_to_rest(&mut storage);
            seen.push(run(&mut storage, &mut |s| outcome(s.append_event(&next))));

            // A second compaction with a later cutoff, then the next writes.
            for sequence in 1_014..=2_030 {
                let event = project_event(P, sequence, sequence);
                assert_eq!(run(&mut storage, &mut |s| outcome(s.append_event(&event))), Ok("Committed".into()));
            }
            compact_to_rest(&mut storage);
            let cutoffs = prefixes(&storage, P);
            assert!(cutoffs.len() >= 2 && *cutoffs.last().unwrap() > first_cutoff, "{cutoffs:?}: no later cutoff");
            seen.push(run(&mut storage, &mut |s| outcome(s.upsert_projection_records_atomic_checked(
                vec![upsert("project", P, "op_cb_after_second".into(), 3_000)],
                &[("project", P, 2_030)],
            ))));
            // New operations at a sequence behind the head and past it.
            for (label, sequence) in [("stale", 1_500), ("gap", 2_100)] {
                let mut event = project_event(P, sequence, 0);
                event.event_id = format!("evt_cb_{label}");
                event.operation_id = format!("op_cb_{label}");
                seen.push(run(&mut storage, &mut |s| outcome(s.append_event(&event))));
            }
            let record = storage.projection_record("project", P).unwrap().unwrap();
            assert_eq!(record["last_event_sequence"], 2_031);
            assert_eq!(record["note"], 3_000);
            verify_projection_replay(&storage.connection).unwrap();
            projections.push(load_projection(&storage.connection).unwrap());
            drop(storage);
            let reopened = open(shape, &path);
            assert_eq!(&load_projection(&reopened.connection).unwrap(), projections.last().unwrap());
            outcomes.push(seen);
        }
        let expected_head: Vec<Outcome> = vec![
            Ok("DuplicateNoOp".into()),
            Ok("Conflict".into()),
            Err(("injectedFailure".into(), "failure injected after event insert before projection update".into())),
            Ok("Committed".into()),
            Err(("storageSchemaMismatch".into(), "storage v8 compaction state is not runnable before the next reviewed consumer".into())),
            Ok("DuplicateNoOp".into()),
            Ok("[Committed]".into()),
        ];
        assert_eq!(outcomes[0], outcomes[1], "{shape:?}: lookups and full replay differ");
        assert_eq!(outcomes[0][..7], expected_head[..], "{shape:?}");
        // A sequence behind the head and a gap are refused alike.
        assert!(outcomes[0][7].is_err() && outcomes[0][8].is_err(), "{shape:?}: {:?}", &outcomes[0][7..]);
        assert_eq!(outcomes[0].len(), 9);
        assert_eq!(outcomes[0], outcomes[1], "{shape:?}: lookups and full replay differ");
        assert_eq!(projections[0], projections[1], "{shape:?}");
    }
}
