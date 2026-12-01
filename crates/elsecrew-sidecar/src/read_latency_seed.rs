//! Seed for the read-latency bench (`scripts/m5-read-latency-bench.mjs`).
//!
//! Writes a synthetic engine data folder whose ledger has about the size of
//! the development app's (PR #25 measurement: 8,666 events, 46 MB payload):
//! one Git project, padding tasks whose records are upserted again and again,
//! and ready tasks for the bench (per round one warm run and four starts). No account,
//! provider or user data: the fake agent runs them. Maintenance (lifetime
//! records, compaction) is driven to rest before the folder is closed cleanly,
//! so a measurement does not pay a one-time catch-up.
//!
//! Run by the bench script, not by the ordinary test run:
//!   ELSECREW_READ_LATENCY_SEED=<empty dir> cargo test --release -p elsecrew-sidecar \
//!     --lib read_latency_seed -- --ignored --exact read_latency_seed::write_read_latency_seed
use super::*;
use serde_json::json;
use crate::agent_runtime::{AgentRuntime, FakeScenario};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Each bench round uses one warm task and four start tasks.
const TASKS_PER_ROUND: usize = 5;

fn env_number(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default)
}

/// A Git command for the seed's own repositories: every inherited `GIT_*`
/// variable (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`,
/// `GIT_OBJECT_DIRECTORY`, configuration and so on) is dropped, so a shell
/// that points Git at another repository never has that repository changed
/// (PR #28 review B2). The product's own Git commands clear the whole
/// environment already (`ProjectManager::fixed_git_command`).
fn seed_git(dir: &Path, inherited: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>) -> Command {
    let mut command = Command::new("/usr/bin/git");
    command
        .current_dir(dir)
        .env_clear()
        .envs(inherited.into_iter().filter(|(name, _)| !name.to_string_lossy().to_ascii_uppercase().starts_with("GIT_")))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir));
    command
}

/// Creates `path` with `bytes`; fails if anything is there, a link included
/// (create_new = O_CREAT|O_EXCL, plus O_NOFOLLOW). Every file this module
/// writes goes through here (PR #28 fourth check).
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o644)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Creates the folder `path` (its parent must exist); fails if anything is there.
fn create_new_dir(path: &Path) {
    std::fs::create_dir(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
}

fn git_repository(dir: &Path) {
    git_repository_from(dir, std::env::vars_os().collect());
}

fn git_repository_from(dir: &Path, inherited: Vec<(std::ffi::OsString, std::ffi::OsString)>) {
    create_new_dir(dir);
    let dir = std::fs::canonicalize(dir).unwrap();
    write_new(&dir.join("README.md"), b"# Read latency bench\n\nA tiny synthetic project.\n").unwrap();
    let run = |args: &[&str]| {
        let output = seed_git(&dir, inherited.clone()).args(args).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        output.stdout
    };
    run(&["init", "-q", "--template="]);
    // The repository the next commands change is this folder's own.
    let git_dir = String::from_utf8(run(&["rev-parse", "--absolute-git-dir"])).unwrap();
    assert_eq!(std::path::Path::new(git_dir.trim()), dir.join(".git"), "the seed's Git commands must work on its own repository");
    run(&["add", "."]);
    run(&["-c", "core.hooksPath=/dev/null", "-c", "user.name=Bench", "-c", "user.email=bench@example.invalid", "commit", "-qm", "start"]);
}

fn task(sidecar: &mut Sidecar, project_id: &str, goal: &str, label: &str) -> Value {
    let snapshot = sidecar
        .g5
        .prepare_chat_workspace_with_baseline(&mut sidecar.storage, &mut sidecar.projects, project_id, &format!("req_seed_snapshot_{label}"), true)
        .unwrap()
        .result;
    let manifest = &snapshot["manifest"];
    sidecar
        .g5
        .create_chat(
            &mut sidecar.storage,
            &sidecar.projects,
            snapshot["preparationId"].as_str().unwrap(),
            project_id,
            manifest["worktreeId"].as_str().unwrap(),
            manifest["workspaceIdentity"].as_str().unwrap(),
            goal,
            2,
            &format!("req_seed_chat_{label}"),
        )
        .unwrap()
        .result
}

/// A Git project opened with every role on the fake agent (Claude Code).
fn bench_project(sidecar: &mut Sidecar, dir: &Path, label: &str) -> String {
    git_repository(dir);
    let project = sidecar.projects.open_project(&mut sidecar.storage, dir.to_str().unwrap(), &format!("req_seed_open_{label}")).unwrap().result;
    let project_id = project["projectId"].as_str().unwrap().to_owned();
    sidecar.g5.default_role_settings(&mut sidecar.storage, &sidecar.projects, &project_id, &format!("req_seed_defaults_{label}")).unwrap();
    let roles: Vec<_> = ["coordinator", "planning", "design", "coding", "review"]
        .iter()
        .map(|role| json!({"roleId":role,"runtime":"claude-code","modelSelector":"claude-opus-5","reasoningEffort":null,"permission":if *role=="coding"{"workspaceWrite"}else{"readOnly"}}))
        .collect();
    sidecar.g5.update_role_settings(&mut sidecar.storage, &project_id, 1, json!(roles), None, &format!("req_seed_roles_{label}")).unwrap();
    project_id
}

fn ledger_size(storage: &Storage) -> (u64, u64) {
    storage
        .connection_for_test()
        .query_row("SELECT count(*), coalesce(sum(length(canonical_json_payload)),0) FROM events;", [], |row| {
            Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64))
        })
        .unwrap()
}

#[test]
#[ignore = "writes the read-latency bench seed; run by scripts/m5-read-latency-bench.mjs"]
fn write_read_latency_seed() {
    let root = PathBuf::from(std::env::var_os("ELSECREW_READ_LATENCY_SEED").expect("ELSECREW_READ_LATENCY_SEED names an empty folder"));
    // The product keeps canonical paths (macOS `/tmp` is `/private/tmp`).
    // The bench creates the folder (it must not have existed); run alone,
    // this makes a missing one without making any parent.
    if std::fs::symlink_metadata(&root).is_err() {
        create_new_dir(&root);
    }
    assert!(std::fs::symlink_metadata(&root).unwrap().is_dir(), "the seed folder must be a real folder, not a link");
    let root = std::fs::canonicalize(&root).unwrap();
    let target_events = env_number("ELSECREW_READ_LATENCY_EVENTS", 8_666) as u64;
    let target_bytes = env_number("ELSECREW_READ_LATENCY_BYTES", 46_000_000) as u64;
    let padding_tasks = env_number("ELSECREW_READ_LATENCY_PADDING_TASKS", 40);
    let rounds = env_number("ELSECREW_READ_LATENCY_ROUNDS", 12);
    assert!(std::fs::read_dir(&root).map(|mut entries| entries.next().is_none()).unwrap_or(true), "the seed folder must be empty");
    let engine = root.join("engine");
    create_new_dir(&engine);

    let runtime = AgentRuntime::fake(crate::chat::test_binary::test_sidecar_binary(), FakeScenario::PacedLongStreamReadOnly);
    let ready = SidecarSession::new("read_latency_seed".into(), AgentRuntime::blocked()).ready.clone();
    let mut sidecar = Sidecar::initialize(engine.join(SQLITE_FILE_V1), ready, runtime, &AtomicBool::new(false)).unwrap();
    // New task folders stay inside the seed whichever build opens it later.
    let workspaces = root.join("workspaces");
    create_new_dir(&workspaces);
    sidecar.projects.set_workspace_folder(&sidecar.storage, Some(workspaces.to_str().unwrap())).unwrap();
    sidecar.projects.set_provider_connection("claude-code", true).unwrap();
    // Warm run plus four starts of one provider (the fake agent is Claude Code).
    sidecar.projects.set_run_limit("claude-code", 6).unwrap();
    // A project's record lists every task folder prepared for it and each
    // new task writes it again, so one project per bench round keeps that
    // growth from outweighing the padding.
    let project_id = bench_project(&mut sidecar, &root.join("project"), "padding");

    // Padding: tasks with a long goal, each record upserted again until the
    // ledger reaches the target count and size.
    let (base_events, base_bytes) = ledger_size(&sidecar.storage);
    let per_event = target_bytes.saturating_sub(base_bytes) / target_events.saturating_sub(base_events).max(1);
    let mut padding = Vec::new();
    for index in 0..padding_tasks {
        // The chat record holds the goal twice (record, last message) plus
        // about 2.9 KB of fields; the bench tasks made after it
        // take events with small payloads, hence 2.3 KB here (measured).
        let goal_bytes = (per_event.saturating_sub(2_300) / 2).clamp(64, 16 * 1024 - 64) as usize;
        let mut goal = format!("Padding task {index}: ");
        while goal.len() < goal_bytes {
            goal.push_str("keep the synthetic ledger as large as the development app's. ");
        }
        goal.truncate(goal_bytes);
        let chat = task(&mut sidecar, &project_id, &goal, &format!("pad_{index}"));
        padding.push(chat["chatId"].as_str().unwrap().to_owned());
    }

    let mut bench = Vec::new();
    create_new_dir(&root.join("bench-projects"));
    for round in 0..rounds {
        let project = bench_project(&mut sidecar, &root.join("bench-projects").join(format!("round-{round}")), &format!("round_{round}"));
        for index in 0..TASKS_PER_ROUND {
            let goal = if index == 0 { "Warm run: write a long answer slowly." } else { "Reply with the single word OK." };
            bench.push(task(&mut sidecar, &project, goal, &format!("bench_{round}_{index}")));
        }
    }

    let (events, _) = ledger_size(&sidecar.storage);
    let remaining = target_events.saturating_sub(events);
    for (index, chat_id) in padding.iter().enumerate() {
        let share = remaining / padding.len() as u64 + u64::from((index as u64) < remaining % padding.len() as u64);
        sidecar.storage.pad_ledger_for_test("chat", chat_id, share as usize).unwrap();
    }

    // Maintenance to rest: lifetime records and compaction of what it may compact.
    let started = std::time::Instant::now();
    let mut ticks = 0u64;
    loop {
        let result = sidecar.maintenance_scheduler.tick(&mut sidecar.storage).unwrap();
        ticks += 1;
        if result == storage_lifetime::scheduler::MaintenanceTickResult::NoWork && sidecar.maintenance_scheduler.is_dormant() {
            break;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(1_800), "maintenance did not come to rest");
    }
    let (events, bytes) = ledger_size(&sidecar.storage);
    sidecar.storage.checkpoint().unwrap();
    sidecar.storage.mark_app_instance_clean(&sidecar.ready.sidecar_instance_id).unwrap();
    drop(sidecar);

    let tasks: Vec<Value> = bench
        .iter()
        .map(|chat| json!({"chatId":chat["chatId"],"projectId":chat["projectId"],"worktreeId":chat["worktreeId"],"workspaceIdentity":chat["workspaceIdentity"]}))
        .collect();
    let seed = json!({
        "schema": 1,
        "projectId": project_id,
        "tasks": tasks,
        "ledger": {"events": events, "payloadBytes": bytes},
        "maintenance": {"ticks": ticks, "ms": started.elapsed().as_millis() as u64},
        "paddingTasks": padding.len(),
        "rounds": rounds,
    });
    write_new(&root.join("seed.json"), &serde_json::to_vec_pretty(&seed).unwrap()).unwrap();
    println!("{seed}");
}

/// PR #28 review B2: a shell whose `GIT_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE`
/// point at another repository leaves that repository untouched, and the
/// seed's repository gets its commit.
#[test]
fn the_seed_repository_ignores_git_variables_pointing_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let root_path = std::fs::canonicalize(root.path()).unwrap();
    let other = root_path.join("other");
    create_new_dir(&other);
    write_new(&other.join("keep.txt"), b"keep\n").unwrap();
    let plain = |dir: &Path, args: &[&str]| {
        let output = seed_git(dir, std::iter::empty()).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    plain(&other, &["init", "-q", "--template="]);
    plain(&other, &["add", "."]);
    plain(&other, &["-c", "user.name=Other", "-c", "user.email=other@example.invalid", "commit", "-qm", "other"]);
    let before = plain(&other, &["rev-parse", "HEAD"]);
    let inherited = vec![
        ("GIT_DIR".into(), other.join(".git").into_os_string()),
        ("GIT_WORK_TREE".into(), other.clone().into_os_string()),
        ("GIT_INDEX_FILE".into(), other.join(".git/index").into_os_string()),
        ("GIT_COMMON_DIR".into(), other.join(".git").into_os_string()),
        ("PATH".into(), "/usr/bin:/bin".into()),
    ];
    let seed = root_path.join("seed-project");
    git_repository_from(&seed, inherited);
    assert_eq!(plain(&other, &["rev-parse", "HEAD"]), before, "the other repository got a commit");
    assert_eq!(plain(&other, &["ls-files"]), "keep.txt\n", "the other repository's index changed");
    assert_eq!(plain(&seed, &["ls-files"]), "README.md\n");
    assert_eq!(plain(&seed, &["log", "--format=%s"]), "start\n");
}

/// PR #28 fourth check: a link planted at `seed.json` (or `README.md`) while
/// the seed is written is never written through, live or dangling, and a
/// folder that is already there is not taken over.
#[test]
fn the_seed_never_writes_through_a_link_or_into_an_existing_folder() {
    let root = tempfile::tempdir().unwrap();
    let root_path = std::fs::canonicalize(root.path()).unwrap();
    let outside = root_path.join("outside.json");
    std::fs::write(&outside, "outside").unwrap();
    let seed = root_path.join("seed");
    create_new_dir(&seed);
    std::os::unix::fs::symlink(&outside, seed.join("seed.json")).unwrap();
    let error = write_new(&seed.join("seed.json"), b"{\"schema\":1}").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside");
    std::fs::remove_file(&outside).unwrap();
    assert_eq!(write_new(&seed.join("seed.json"), b"{}").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert!(!outside.exists(), "a dangling link was followed");
    // An existing file is not truncated either.
    std::fs::write(seed.join("plain.json"), "kept").unwrap();
    assert!(write_new(&seed.join("plain.json"), b"new").is_err());
    assert_eq!(std::fs::read_to_string(seed.join("plain.json")).unwrap(), "kept");
    // A project folder that exists already (or a link to one) is refused
    // before anything is written into it.
    let existing = root_path.join("project");
    create_new_dir(&existing);
    assert!(std::panic::catch_unwind(|| git_repository_from(&existing, Vec::new())).is_err());
    assert!(!existing.join("README.md").exists());
    std::os::unix::fs::symlink(&existing, root_path.join("linked")).unwrap();
    assert!(std::panic::catch_unwind(|| git_repository_from(&root_path.join("linked"), Vec::new())).is_err());
    assert_eq!(std::fs::read_dir(&existing).unwrap().count(), 0);
}
