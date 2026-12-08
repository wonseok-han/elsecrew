//! M5 Rust sidecar의 G4 프로젝트·파일 안전 경계와 bounded JSONL 전송 구현.
//!
//! 실제 유료 agent 실행과 원본 적용은 후속 게이트에서 추가한다.

mod agent_runtime;
#[cfg(target_os = "macos")]
mod agent_start;
mod background_check;
mod orchestration;
mod orchestration_dispatch;
mod application_cancel;
mod dispatch_timing;
mod latency_log;
mod chat;
mod project;
#[cfg(windows)]
mod git_preparation;
mod process_spawn;
#[cfg(unix)]
mod cli_locator;
#[cfg(all(test, target_os = "macos"))]
mod stage1_offline_probe;
#[cfg(target_os = "macos")]
mod provider_claude_login;
#[cfg(target_os = "macos")]
mod provider_claude_profile;
#[cfg(unix)]
#[allow(dead_code)] // Pin validation is not vendor activation or signature admission.
mod provider_executable;
mod preview_build_holds;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Internal gate; executable admission and vendor environment remain separate.
mod provider_login_gate;
#[cfg(unix)]
#[allow(dead_code)] // Internal login I/O; the isolated process owner is not activated yet.
mod provider_login_io;
#[cfg(target_os = "macos")]
mod provider_login_manager;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Installer worker/IPC integration is not activated yet.
mod provider_install_owner;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
// Lifecycle owner; validated vendor launcher and IPC activation remain separate.
mod provider_login_process;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Internal session, pending validated vendor launcher and IPC/UI activation.
mod provider_login_session;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Internal broker; native compatibility/product admission pending.
mod provider_model_proxy;
#[cfg(all(test, target_os = "macos"))]
mod provider_permission_probe;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Internal preflight; not product execution authority.
mod provider_preflight_session;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Internal Claude control IO; launch policy and runtime activation remain separate.
mod provider_claude_session;
#[cfg(unix)]
#[allow(dead_code)] // Prepared profile capability; login transport is not activated yet.
mod provider_profile;
#[cfg(target_os = "macos")]
mod provider_runtime_sandbox;
mod provider_run_binding;
mod storage;
#[allow(dead_code)] // D1A keeps status internal until the later wire-activation wave.
mod storage_lifetime;
mod work_scope;

use chrono::{SecondsFormat, Utc};
use elsecrew_core as _;
use elsecrew_protocol::agent_adapter_v1::G5D_AGENT_FIXTURE_CAPABILITIES_V1;
use elsecrew_protocol::lifecycle_g5d_v1::{
    DatabaseStatusG5DV1, StorageAdmissionStateV1, StorageAdmissionV1, SystemStateG5DV1,
    SystemStatusG5DV1, G5D_ALLOWED_WHILE_STORAGE_NOT_READY_V1, STORAGE_ADMISSION_FAILED_DETAIL_V1,
    STORAGE_VERIFYING_BLOCKED_DETAIL_V1,
};
use elsecrew_protocol::lifecycle_v1::SQLITE_FILE_V1;
use elsecrew_protocol::run_recovery_v1::G5D_PRODUCT_CAPABILITIES_V1;
use elsecrew_protocol::{
    decode_jsonl, encode_jsonl, EnvelopeV1, ErrorV1, EventV1, PrepareQuitResultV1,
    ProtocolSessionV1, ReadyPayloadV1, RequestV1, ResponseV1, APP_SCHEMA_VERSION,
    MAX_CONTROL_LINE_BYTES, METHODS_V1, PROTOCOL_VERSION, SIDECAR_SCHEMA_VERSION,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt::{self, Display};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub use project::{
    ProjectFailure, ProjectManager, SaveFailurePoint, WorkspaceAddress, WorktreeFailurePoint,
};
pub use storage::{AppendFailurePoint, AppendOutcome, ProjectionUpsert, Storage};

pub const STARTUP_FAILURE_EXIT_CODE: i32 = 70;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarError {
    kind: &'static str,
    detail: String,
}

impl SidecarError {
    pub(crate) fn new(kind: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    pub fn kind(&self) -> &'static str {
        self.kind
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl Display for SidecarError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl std::error::Error for SidecarError {}

pub fn run_cli<I>(args: I) -> Result<(), SidecarError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    let _program = args.next();
    let mode = args.next();
    if mode.as_deref() == Some(std::ffi::OsStr::new("--git-preparation")) {
        if args.next().is_some() { return Err(SidecarError::new("invalidArguments", "Git preparation accepts no path arguments")); }
        #[cfg(windows)]
        { return git_preparation::run(); }
        #[cfg(not(windows))]
        { return Err(SidecarError::new("unsupportedPlatform", "Git preparation is Windows-only")); }
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--fixture-child")) {
        let scenario = args.next().ok_or_else(|| {
            SidecarError::new("invalidArguments", "fixture child scenario is required")
        })?;
        if args.next().is_some() {
            return Err(SidecarError::new(
                "invalidArguments",
                "fixture child has extra arguments",
            ));
        }
        return chat::run_fixture_child(&scenario.to_string_lossy());
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--fixture-leaf")) {
        if args.next().is_some() {
            return Err(SidecarError::new(
                "invalidArguments",
                "fixture leaf has extra arguments",
            ));
        }
        chat::run_fixture_leaf();
        return Ok(());
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--agent-fixture-launcher")) {
        let scenario = args.next().ok_or_else(|| {
            SidecarError::new(
                "invalidArguments",
                "agent fixture launcher scenario is required",
            )
        })?;
        if args.next().is_some() {
            return Err(SidecarError::new(
                "invalidArguments",
                "agent fixture launcher has extra arguments",
            ));
        }
        return agent_runtime::run_agent_fixture_launcher(&scenario.to_string_lossy());
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--agent-fixture-child")) {
        let scenario = args.next().ok_or_else(|| {
            SidecarError::new(
                "invalidArguments",
                "agent fixture child scenario is required",
            )
        })?;
        if args.next().is_some() {
            return Err(SidecarError::new(
                "invalidArguments",
                "agent fixture child has extra arguments",
            ));
        }
        return agent_runtime::run_agent_fixture_child(&scenario.to_string_lossy());
    }
    if mode.as_deref() == Some(std::ffi::OsStr::new("--agent-fixture-grandchild")) {
        if args.next().is_some() {
            return Err(SidecarError::new(
                "invalidArguments",
                "agent fixture grandchild has extra arguments",
            ));
        }
        agent_runtime::run_agent_fixture_grandchild();
        return Ok(());
    }
    // What the app says the last clean shutdown sealed (`storage::shutdown_seal`).
    let mut storage_seal = None;
    let fixture_runtime = if mode.as_deref() == Some(std::ffi::OsStr::new("--stdio-agent-fixture"))
    {
        let scenario = args.next().ok_or_else(|| {
            SidecarError::new(
                "invalidArguments",
                "stdio agent fixture scenario is required",
            )
        })?;
        // The app adds a clean shutdown's seal on the next start; fixture runs
        // take it too, so a probe can start the fake agent from a seal.
        match args.next() {
            None => {}
            Some(flag) if flag == "--storage-seal" => {
                storage_seal = Some(args.next().and_then(|value| value.into_string().ok())
                    .filter(|value| storage::shutdown_seal::valid_seal(value))
                    .ok_or_else(|| SidecarError::new("invalidArguments", "stdio agent fixture seal is invalid"))?);
            }
            Some(_) => return Err(SidecarError::new("invalidArguments", "stdio agent fixture has extra arguments")),
        }
        if args.next().is_some() {
            return Err(SidecarError::new(
                "invalidArguments",
                "stdio agent fixture has extra arguments",
            ));
        }
        let scenario = match scenario.to_string_lossy().as_ref() {
            "clean" => agent_runtime::FakeScenario::Clean,
            // Standard release builds retain the durable-fixture rejection.
            // QA can exercise the same optimized storage/transport code via an
            // explicitly selected build, without changing normal --stdio mode.
            #[cfg(any(debug_assertions, feature = "qa-output-fixtures"))]
            "long-stream" => agent_runtime::FakeScenario::LongStream,
            #[cfg(any(debug_assertions, feature = "qa-output-fixtures"))]
            "paced-long-stream" => agent_runtime::FakeScenario::PacedLongStream,
            #[cfg(any(debug_assertions, feature = "qa-output-fixtures"))]
            "paced-long-stream-read-only" => agent_runtime::FakeScenario::PacedLongStreamReadOnly,
            "final-delayed" => agent_runtime::FakeScenario::FinalDelayed,
            "cancel-clean" => agent_runtime::FakeScenario::CancelClean,
            "cancel-uncertain" => agent_runtime::FakeScenario::CancelUncertain,
            "malformed" => agent_runtime::FakeScenario::Malformed,
            "oversized" => agent_runtime::FakeScenario::Oversized,
            "descendant" => agent_runtime::FakeScenario::Descendant,
            "discovery-missing-helper" => agent_runtime::FakeScenario::DiscoveryMissingHelper,
            "discovery-unknown-version" => agent_runtime::FakeScenario::DiscoveryUnknownVersion,
            "discovery-unknown-auth" => agent_runtime::FakeScenario::DiscoveryUnknownAuth,
            "discovery-stale-closure" => agent_runtime::FakeScenario::DiscoveryStaleClosure,
            "discovery-profile-drift" => agent_runtime::FakeScenario::DiscoveryProfileDrift,
            "handshake-before-public" => agent_runtime::FakeScenario::HandshakeBeforePublic,
            "handshake-version-mismatch" => agent_runtime::FakeScenario::HandshakeVersionMismatch,
            "handshake-model-mismatch" => agent_runtime::FakeScenario::HandshakeModelMismatch,
            "handshake-cwd-mismatch" => agent_runtime::FakeScenario::HandshakeCwdMismatch,
            "handshake-permission-mismatch" => {
                agent_runtime::FakeScenario::HandshakePermissionMismatch
            }
            "handshake-tools-mismatch" => agent_runtime::FakeScenario::HandshakeToolsMismatch,
            "handshake-mcp-mismatch" => agent_runtime::FakeScenario::HandshakeMcpMismatch,
            "handshake-plugins-mismatch" => agent_runtime::FakeScenario::HandshakePluginsMismatch,
            "handshake-config-mismatch" => agent_runtime::FakeScenario::HandshakeConfigMismatch,
            "attestation-persistence-failure" => {
                agent_runtime::FakeScenario::AttestationPersistenceFailure
            }
            "provider-auth-failure" => agent_runtime::FakeScenario::ProviderAuthFailure,
            "provider-terminal-malformed" => agent_runtime::FakeScenario::ProviderTerminalMalformed,
            "public-text-exact" => agent_runtime::FakeScenario::PublicTextExact,
            "public-aggregate-exact" => agent_runtime::FakeScenario::PublicAggregateExact,
            "public-aggregate-plus-one" => agent_runtime::FakeScenario::PublicAggregatePlusOne,
            "provider-terminal-failed" => agent_runtime::FakeScenario::ProviderTerminalFailed,
            "provider-terminal-recovery-required" => {
                agent_runtime::FakeScenario::ProviderTerminalRecoveryRequired
            }
            _ => {
                return Err(SidecarError::new(
                    "invalidArguments",
                    "unknown stdio agent fixture scenario",
                ))
            }
        };
        Some(agent_runtime::AgentRuntime::fake(
            std::env::current_exe().map_err(|error| {
                SidecarError::new("fixtureFailure", format!("fixture executable: {error}"))
            })?,
            scenario,
        ))
    } else {
        let invalid = || SidecarError::new(
            "invalidArguments",
            "sidecar requires --stdio, optionally followed by --storage-seal <sha256>",
        );
        if mode.as_deref() != Some(std::ffi::OsStr::new("--stdio")) {
            return Err(invalid());
        }
        match args.next() {
            None => {}
            Some(flag) if flag == "--storage-seal" => {
                let seal = args.next().and_then(|value| value.into_string().ok())
                    .filter(|value| storage::shutdown_seal::valid_seal(value))
                    .ok_or_else(invalid)?;
                storage_seal = Some(seal);
            }
            Some(_) => return Err(invalid()),
        }
        if args.next().is_some() {
            return Err(invalid());
        }
        None
    };

    let current = std::env::current_dir().map_err(|error| {
        SidecarError::new(
            "dataDirectoryUnavailable",
            format!("could not read cwd: {error}"),
        )
    })?;
    if !current.is_dir() {
        return Err(SidecarError::new(
            "dataDirectoryUnavailable",
            "sidecar cwd is not a directory",
        ));
    }
    let canonical = fs::canonicalize(&current).map_err(|error| {
        SidecarError::new(
            "dataDirectoryUnavailable",
            format!("could not canonicalize sidecar cwd: {error}"),
        )
    })?;
    let database_path = canonical.join(SQLITE_FILE_V1);
    let stdin = io::stdin();
    let stdout = io::stdout();
    match fixture_runtime {
        Some(runtime) => serve_stdio_sealed(
            &database_path,
            stdin,
            stdout.lock(),
            new_sidecar_instance_id(),
            runtime,
            storage_seal,
        ),
        None => serve_stdio_sealed(
            &database_path,
            stdin,
            stdout.lock(),
            new_sidecar_instance_id(),
            if cfg!(target_os = "macos") {
                agent_runtime::AgentRuntime::native_candidate()
            } else {
                agent_runtime::AgentRuntime::blocked()
            },
            storage_seal,
        ),
    }
}

pub fn run_stdio<R: Read + Send + 'static, W: Write>(
    database_path: &Path,
    input: R,
    output: W,
) -> Result<(), SidecarError> {
    serve_stdio_with_identity(database_path, input, output, new_sidecar_instance_id())
}

fn serve_stdio_with_identity<R: Read + Send + 'static, W: Write>(
    database_path: &Path,
    input: R,
    output: W,
    sidecar_instance_id: String,
) -> Result<(), SidecarError> {
    serve_stdio_with_identity_and_runtime(
        database_path,
        input,
        output,
        sidecar_instance_id,
        if cfg!(target_os = "macos") {
            agent_runtime::AgentRuntime::native_candidate()
        } else {
            agent_runtime::AgentRuntime::blocked()
        },
    )
}

fn serve_stdio_with_identity_and_runtime<R: Read + Send + 'static, W: Write>(
    database_path: &Path,
    input: R,
    output: W,
    sidecar_instance_id: String,
    runtime: agent_runtime::AgentRuntime,
) -> Result<(), SidecarError> {
    serve_stdio_sealed(database_path, input, output, sidecar_instance_id, runtime, None)
}

fn serve_stdio_sealed<R: Read + Send + 'static, W: Write>(
    database_path: &Path,
    input: R,
    mut output: W,
    sidecar_instance_id: String,
    runtime: agent_runtime::AgentRuntime,
    storage_seal: Option<String>,
) -> Result<(), SidecarError> {
    g4_platform_gate()?;
    let mut timings = dispatch_timing::DispatchTiming::default();
    let mut latency = latency_log::LatencyLog::from_env();
    let mut sidecar = SidecarSession::new(sidecar_instance_id, runtime);
    sidecar.storage_seal = storage_seal;
    let ready = EnvelopeV1::Event(sidecar.ready_event()?);
    let mut session = ProtocolSessionV1::default();
    session.observe(&ready).map_err(protocol_error)?;
    write_envelope(&mut output, &ready)?;
    sidecar.start_admission(database_path);

    // Requests keep arriving (status polls) while a long step such as an
    // application backup holds the loop. Queue them up to a byte budget: only
    // a reader that would really have to stop reading (and could then miss a
    // later stop request) stops an in-flight source copy.
    let (sender, receiver) = mpsc::sync_channel(INPUT_QUEUE_MESSAGES);
    let queued_bytes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let reader_queued = queued_bytes.clone();
    let application_cancel = sidecar.application_cancel.clone();
    let input_instance = sidecar.ready.sidecar_instance_id.clone();
    thread::spawn(move || {
        use std::sync::atomic::Ordering;
        let queued_bytes = reader_queued;
        let mut input = BufReader::with_capacity(8 * 1024, input);
        loop {
            let message = match read_bounded_jsonl(&mut input) {
                Ok(Some(line)) => InputMessage::Line(line, Instant::now()),
                Ok(None) => InputMessage::Eof,
                Err(error) => InputMessage::Error(error),
            };
            let finished = !matches!(message, InputMessage::Line(..));
            let size = if let InputMessage::Line(line, _) = &message {
                application_cancel.observe(line, &input_instance);
                line.len()
            } else {
                application_cancel.stop();
                0
            };
            if queued_bytes.fetch_add(size, Ordering::AcqRel) + size > INPUT_QUEUE_BYTES {
                // Over budget: stop any source copy first, then really bound
                // memory by reading nothing more until the loop catches up.
                application_cancel.stop();
                while queued_bytes.load(Ordering::Acquire) > INPUT_QUEUE_BYTES {
                    thread::sleep(Duration::from_millis(10));
                }
            }
            let sent = match sender.try_send(message) {
                Ok(()) => true,
                Err(mpsc::TrySendError::Full(message)) => {
                    // Bound memory without letting a blocked reader hide a later
                    // stop request from an in-flight source copy.
                    application_cancel.stop();
                    sender.send(message).is_ok()
                }
                Err(mpsc::TrySendError::Disconnected(_)) => false,
            };
            if !sent || finished {
                break;
            }
        }
    });
    let runtime_poll_interval = Duration::from_millis(100);
    let mut last_runtime_poll = Instant::now();
    // A message taken while answering waiting requests together (below).
    let mut stashed: Option<InputMessage> = None;
    let mut burst_started: Option<Instant> = None;
    loop {
        // Requests and polling work consume the same interval. Starting a fresh
        // 100ms wait after either would add idle latency to every output batch.
        let wait = runtime_poll_interval.saturating_sub(last_runtime_poll.elapsed());
        let next = match stashed.take() {
            Some(message) => Ok(message),
            None => receiver.recv_timeout(wait),
        };
        let (line, received) = match next {
            Ok(InputMessage::Line(line, received)) => {
                queued_bytes.fetch_sub(line.len(), std::sync::atomic::Ordering::AcqRel);
                (line, received)
            }
            Ok(InputMessage::Eof) => {
                if sidecar.safe_to_quit() {
                    // Hash under the lock, close, then make sure closing wrote
                    // nothing: only then may the app sign it for the next start.
                    let sealed = sidecar.shutdown_seal();
                    drop(sidecar);
                    if let Some((path, sealed, full_check_ms)) = sealed {
                        if sealed.still_holds(&path) {
                            // `full=`: when the state last proven by a full
                            // check was taken, if the background check did one.
                            match full_check_ms {
                                Some(ms) => eprintln!("{} {} full={ms}", STORAGE_SEAL_LINE, sealed.digest),
                                None => eprintln!("{} {}", STORAGE_SEAL_LINE, sealed.digest),
                            }
                        }
                    }
                    return Ok(());
                }
                return Err(SidecarError::new(
                    "unexpectedEof",
                    "stdin closed before app.prepareQuit; clean shutdown was not marked",
                ));
            }
            Ok(InputMessage::Error(error)) => return Err(error),
            Err(RecvTimeoutError::Timeout) => {
                burst_started = None;
                last_runtime_poll = Instant::now();
                sidecar.poll_admission();
                let mut events = latency.measure("watch", || timings.measure("watch", || sidecar.poll_watch_events()));
                let (responses, runtime_events) = latency.measure("runtime", || timings.measure("runtime", || sidecar.poll_runtime_events()))?;
                write_responses(&mut session, &mut output, responses)?;
                events.extend(runtime_events);
                write_events(&mut session, &mut output, events)?;
                latency.measure("maintenance", || timings.measure("maintenance", || sidecar.maintenance_tick()))?;
                latency.drain_steps();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(SidecarError::new(
                    "stdioFailure",
                    "stdin reader stopped without a terminal message",
                ))
            }
        };
        sidecar.poll_admission();
        let envelope = match preflight_blocked_admission_request(&line, &sidecar) {
            Some(request) => EnvelopeV1::Request(request),
            None => decode_jsonl(&line).map_err(protocol_error)?,
        };
        session.observe(&envelope).map_err(protocol_error)?;
        let EnvelopeV1::Request(request) = envelope else {
            return Err(SidecarError::new(
                "protocolViolation",
                "sidecar stdin accepts request envelopes only",
            ));
        };
        let started = Instant::now();
        // Only the protocol's name for the method, never anything the request carried.
        let method = latency.enabled().then(|| latency_log::known_method(&request.method));
        let handled = timings.measure("request", || sidecar.handle_request(request))?;
        if let Some(method) = method {
            latency.request(method, received, started, Instant::now());
        }
        if sidecar.safe_to_quit() { timings.emit(); }
        write_responses(&mut session, &mut output, handled.response)?;
        write_events(&mut session, &mut output, handled.events)?;
        // Requests already waiting are answered together, within a short
        // budget, before the next runtime poll (ADE stabilization A). With
        // several runs at work a poll costs hundreds of milliseconds (it
        // records their output); one poll after every request let a steady
        // stream of light reads queue without bound.
        let burst = *burst_started.get_or_insert(started);
        if !sidecar.safe_to_quit() && burst.elapsed() < REQUEST_BURST {
            match receiver.try_recv() {
                Ok(message) => {
                    stashed = Some(message);
                    continue;
                }
                Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected) => {}
            }
        }
        burst_started = None;
        // A busy renderer must not starve agent/watch progression by keeping
        // recv_timeout from expiring. Preserve response-before-event ordering.
        if !sidecar.safe_to_quit() && last_runtime_poll.elapsed() >= runtime_poll_interval {
            last_runtime_poll = Instant::now();
            let mut events = latency.measure("watch", || timings.measure("watch", || sidecar.poll_watch_events()));
            let (responses, runtime_events) = latency.measure("runtime", || timings.measure("runtime", || sidecar.poll_runtime_events()))?;
            write_responses(&mut session, &mut output, responses)?;
            events.extend(runtime_events);
            write_events(&mut session, &mut output, events)?;
        }
        latency.measure("maintenance", || timings.measure("maintenance", || sidecar.maintenance_tick()))?;
        latency.drain_steps();
    }
}

fn write_responses<W: Write>(
    session: &mut ProtocolSessionV1,
    output: &mut W,
    responses: impl IntoIterator<Item = ResponseV1>,
) -> Result<(), SidecarError> {
    for response in responses {
        let envelope = EnvelopeV1::Response(response);
        session.observe(&envelope).map_err(protocol_error)?;
        write_envelope(output, &envelope)?;
    }
    Ok(())
}

/// Bounds requests waiting behind a busy loop: enough for minutes of status
/// polling. Bytes are the real memory bound (the reader waits past it); the
/// count only caps the channel. A loop blocked for several minutes can still
/// reach the count and stop an in-flight source copy.
const INPUT_QUEUE_MESSAGES: usize = 1024;
/// How long waiting requests may be answered together before the loop polls
/// runs and watches again.
const REQUEST_BURST: Duration = Duration::from_millis(250);
const INPUT_QUEUE_BYTES: usize = 8 * 1024 * 1024;

enum InputMessage {
    /// A request line and when the reader took it off stdin.
    Line(Vec<u8>, Instant),
    Eof,
    Error(SidecarError),
}

fn write_events<W: Write>(
    session: &mut ProtocolSessionV1,
    output: &mut W,
    events: Vec<EventV1>,
) -> Result<(), SidecarError> {
    for event in events {
        let envelope = EnvelopeV1::Event(event);
        session.observe(&envelope).map_err(protocol_error)?;
        write_envelope(output, &envelope)?;
    }
    Ok(())
}

fn read_bounded_jsonl<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>, SidecarError> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().map_err(io_error)?;
        if available.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err(SidecarError::new(
                    "partialJsonl",
                    "stdin ended in the middle of a JSONL record",
                ))
            };
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let take = newline.unwrap_or(available.len());
        if line.len().saturating_add(take) > MAX_CONTROL_LINE_BYTES {
            return Err(SidecarError::new(
                "controlLineTooLarge",
                "control line exceeds 1 MiB before newline",
            ));
        }
        line.extend_from_slice(&available[..take]);
        reader.consume(take + usize::from(newline.is_some()));
        if newline.is_some() {
            line.push(b'\n');
            return Ok(Some(line));
        }
    }
}

fn write_envelope<W: Write>(output: &mut W, envelope: &EnvelopeV1) -> Result<(), SidecarError> {
    let line = encode_jsonl(envelope).map_err(protocol_error)?;
    output.write_all(line.as_bytes()).map_err(io_error)?;
    output.flush().map_err(io_error)
}

fn preflight_blocked_admission_request(line: &[u8], sidecar: &SidecarSession) -> Option<RequestV1> {
    if sidecar.storage_is_ready() {
        return None;
    }
    let request: RequestV1 = serde_json::from_slice(line).ok()?;
    let valid_identity = request.protocol_version == PROTOCOL_VERSION
        && request.kind == "request"
        && !request.sidecar_instance_id.is_empty()
        && !request.request_id.is_empty()
        && METHODS_V1.contains(&request.method.as_str());
    if !valid_identity
        || request.params.is_object()
        || G5D_ALLOWED_WHILE_STORAGE_NOT_READY_V1.contains(&request.method.as_str())
    {
        return None;
    }
    Some(request)
}

struct Sidecar {
    #[cfg(target_os = "macos")]
    login: provider_login_manager::LoginManager,
    #[cfg(target_os = "macos")]
    claude_login: provider_login_manager::LoginManager,
    #[cfg(target_os = "macos")]
    install: provider_install_owner::manager::InstallManager,
    storage: Storage,
    projects: ProjectManager,
    ready: ReadyPayloadV1,
    prepared_to_quit: bool,
    safe_to_quit: bool,
    g5: chat::G5Manager,
    agent_runtime: agent_runtime::AgentRuntime,
    pending_agent_cancels: BTreeMap<String, (RequestV1, agent_runtime::RunIdentity)>,
    deferred_runtime_error: Option<SidecarError>,
    pending_agent_capabilities: BTreeMap<String, RequestV1>,
    pending_agent_starts: BTreeMap<String, PendingAgentStart>,
    /// Counts starts as they arrive (`PendingAgentStart::arrival`).
    start_arrivals: u64,
    maintenance_scheduler: storage_lifetime::scheduler::CooperativeScheduler,
    maintenance_poisoned: bool,
    /// The full storage check run on a copy while the app rests.
    background_check: background_check::BackgroundCheck,
    workflow_chats: std::collections::BTreeSet<String>,
    /// Build-then-preview jobs main runs in a task's workspace (PR #22
    /// re-review): while one is held, that task (and any whose write scope
    /// meets it) cannot start a team run, save, merge or discard; a build
    /// cannot be reserved while such work goes on (work_scope.rs).
    preview_build_holds: preview_build_holds::Holds,
    /// Where those holds are kept across an engine restart (preview_build_holds.rs).
    build_hold_file: preview_build_holds::HoldFile,
    workflow_requests: BTreeMap<String, (String, String)>,
    workflow_outbound: Vec<EventV1>,
    workflow_roots: BTreeMap<String, String>,
    workflow_announcements: Vec<EventV1>,
    /// A team step that asks again later: since when its provider was busy
    /// with another check (model list, sign-in check; `None` while it only
    /// waits its turn, which is not a provider error, PR #20 review I2),
    /// when to ask again, and how many times it asked.
    workflow_busy: BTreeMap<String, (Option<Instant>, Instant, u32)>,
    /// Team steps waiting their turn: their provider already runs as many as
    /// allowed (ADE multi-project P3′). Told once per wait. Each holds its
    /// place in line for its provider (`workflow_turn`): a slot that frees
    /// goes to the earliest, never to a later step or a new start (review I2).
    workflow_waiting: BTreeMap<String, (u64, String)>,
    workflow_turn: u64,
    /// Teams put in line at their very start: their first accepted run is
    /// their own root (P3′). A later team of the same task never borrows an
    /// earlier team's root (PR #20 review B3).
    workflow_queued_roots: std::collections::BTreeSet<String>,
}

struct PendingAgentStart {
    runtime: String,
    request: RequestV1,
    input: elsecrew_protocol::agent_adapter_v1::AgentRunStartRequestV1,
    reservation: Option<agent_runtime::preparation::RunReservation>,
    #[cfg(target_os = "macos")]
    process: Option<provider_login_process::LoginProcess<'static>>,
    result: Option<Result<chat::G5Action, SidecarError>>,
    /// Where this start is (agent_start.rs).
    #[cfg(target_os = "macos")]
    stage: agent_start::StartStage,
    /// Arrival order: the oldest start takes the loop's step first.
    #[cfg(target_os = "macos")]
    arrival: u64,
    /// How many times this start checked the provider again because its
    /// check got too old while it waited (agent_start.rs `ready_check`).
    #[cfg(target_os = "macos")]
    rediscoveries: u8,
}

struct AdmissionWorker {
    cancellation: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<Sidecar, SidecarError>>>,
}

enum AdmissionState {
    NotStarted {
        runtime: Option<agent_runtime::AgentRuntime>,
    },
    Verifying(AdmissionWorker),
    Ready {
        completed_at: String,
        sidecar: Box<Sidecar>,
    },
    Failed {
        completed_at: String,
    },
}

struct SidecarSession {
    application_cancel: application_cancel::ApplicationCancel,
    ready: ReadyPayloadV1,
    started_at: String,
    admission: AdmissionState,
    safe_to_quit: bool,
    /// Taken by the admission worker: the app's claim of the last clean
    /// shutdown's seal, checked against the file there.
    storage_seal: Option<String>,
}

/// The one stderr line the app reads at a clean exit to sign the seal.
const STORAGE_SEAL_LINE: &str = "elsecrew-storage-seal v1";

impl SidecarSession {
    fn new(sidecar_instance_id: String, runtime: agent_runtime::AgentRuntime) -> Self {
        let native_capabilities = elsecrew_protocol::agent_adapter_v1::g5d_native_capabilities_v1();
        let capabilities = if runtime.uses_native_providers() {
            native_capabilities.as_slice()
        } else if runtime.advertises_g5a() {
            G5D_AGENT_FIXTURE_CAPABILITIES_V1
        } else {
            G5D_PRODUCT_CAPABILITIES_V1
        };
        Self {
            application_cancel: Default::default(),
            ready: ReadyPayloadV1 {
                protocol_version: PROTOCOL_VERSION,
                sidecar_schema_version: SIDECAR_SCHEMA_VERSION,
                app_schema_version: APP_SCHEMA_VERSION,
                pid: std::process::id(),
                platform: protocol_platform().to_string(),
                capabilities: capabilities
                    .iter()
                    .chain(std::iter::once(&"chat.appendMessage"))
                    .chain(["agent.outputHead", "agent.outputPage"].iter())
                    .chain(std::iter::once(&"provider.login"))
                    .chain(std::iter::once(&"run.approval"))
                    .chain(std::iter::once(&"project.catalog"))
                    .chain(std::iter::once(&"provider.install"))
                    .chain(elsecrew_protocol::preview_v1::PREVIEW_METHODS_V1.iter())
                    .map(|value| (*value).to_string())
                    .collect(),
                sidecar_instance_id,
            },
            started_at: now_utc(),
            admission: AdmissionState::NotStarted {
                runtime: Some(runtime),
            },
            safe_to_quit: false,
            storage_seal: None,
        }
    }

    /// A clean exit's seal of the database, if the engine opened it and
    /// nothing is unsettled. The path is checked again after closing.
    fn shutdown_seal(&self) -> Option<(std::path::PathBuf, storage::shutdown_seal::SealedFile, Option<u64>)> {
        let AdmissionState::Ready { sidecar, .. } = &self.admission else { return None };
        // A damaged ledger found in the background: the next start checks in full.
        if sidecar.maintenance_poisoned || sidecar.background_check.failed() {
            return None;
        }
        let sealed = sidecar.storage.shutdown_seal()?;
        Some((sidecar.storage.database_path().to_path_buf(), sealed, sidecar.background_check.last_success_ms()))
    }

    fn ready_event(&self) -> Result<EventV1, SidecarError> {
        Ok(EventV1 {
            protocol_version: PROTOCOL_VERSION,
            kind: "event".to_string(),
            sidecar_instance_id: self.ready.sidecar_instance_id.clone(),
            stream_id: "system".to_string(),
            seq: 1,
            event: "system.ready".to_string(),
            chat_id: None,
            task_id: None,
            run_id: None,
            payload: serde_json::to_value(&self.ready).map_err(json_error)?,
        })
    }

    fn start_admission(&mut self, database_path: &Path) {
        self.start_admission_with_gate(database_path, None);
    }

    fn start_admission_with_gate(
        &mut self,
        database_path: &Path,
        start_gate: Option<Arc<AtomicBool>>,
    ) {
        let AdmissionState::NotStarted { runtime } = &mut self.admission else {
            return;
        };
        let runtime = runtime.take().expect("admission runtime starts once");
        let seal = self.storage_seal.take();
        let database_path = database_path.to_path_buf();
        let ready = self.ready.clone();
        let cancellation = Arc::new(AtomicBool::new(false));
        let worker_cancellation = Arc::clone(&cancellation);
        let handle = thread::spawn(move || {
            while start_gate
                .as_ref()
                .is_some_and(|gate| !gate.load(Ordering::Acquire))
            {
                admission_not_cancelled(&worker_cancellation)?;
                thread::sleep(Duration::from_millis(1));
            }
            Sidecar::initialize_with_seal(database_path, ready, runtime, &worker_cancellation, seal.as_deref())
        });
        self.admission = AdmissionState::Verifying(AdmissionWorker {
            cancellation,
            handle: Some(handle),
        });
    }

    fn poll_admission(&mut self) {
        let finished = matches!(
            &self.admission,
            AdmissionState::Verifying(worker)
                if worker.handle.as_ref().is_some_and(JoinHandle::is_finished)
        );
        if !finished {
            return;
        }
        let AdmissionState::Verifying(mut worker) = std::mem::replace(
            &mut self.admission,
            AdmissionState::Failed {
                completed_at: now_utc(),
            },
        ) else {
            unreachable!("finished admission state changed")
        };
        let outcome = worker
            .handle
            .take()
            .expect("finished admission worker")
            .join();
        self.admission = match outcome {
            Ok(Ok(mut sidecar)) => {
                if sidecar.storage.opened_from_seal() {
                    eprintln!("storage admission: clean shutdown seal");
                }
                sidecar.projects.application_cancel = self.application_cancel.clone();
                AdmissionState::Ready {
                    completed_at: now_utc(),
                    sidecar: Box::new(sidecar),
                }
            }
            Ok(Err(error)) => {
                // Fixed kind only: a failed admission otherwise leaves no cause.
                eprintln!("storage admission failed: {}", error.kind());
                if std::env::var_os("ELSECREW_DEBUG_ADMISSION").is_some() { eprintln!("storage admission detail: {}", error.detail()); }
                AdmissionState::Failed { completed_at: now_utc() }
            }
            Err(_) => {
                eprintln!("storage admission failed: workerPanicked");
                AdmissionState::Failed { completed_at: now_utc() }
            }
        };
    }

    fn handle_request(&mut self, request: RequestV1) -> Result<HandledRequest, SidecarError> {
        let result = self.handle_validated_request(request.clone());
        answer_failed_request(&request, result)
    }

    fn handle_validated_request(
        &mut self,
        request: RequestV1,
    ) -> Result<HandledRequest, SidecarError> {
        if request.method == "run.startFixture" && !self.ready.capabilities.iter().any(|method| method == "run.startFixture") {
            return Ok(HandledRequest::response(error_response(
                &request, "unsupportedMethod", "requestBlocked", "fixture execution is unavailable in native mode",
            )));
        }
        match &mut self.admission {
            AdmissionState::Ready { sidecar, .. } => {
                if request.method == "system.status" {
                    require_exact_params(&request.params, &[]).map_err(invalid_params)?;
                    return Ok(HandledRequest::response(success_response(
                        &request,
                        serde_json::to_value(self.system_status()?).map_err(json_error)?,
                    )));
                }
                let handled = sidecar.handle_request(request);
                // Whatever the outcome, mirror what the engine durably marked.
                self.safe_to_quit = sidecar.safe_to_quit;
                handled
            }
            AdmissionState::NotStarted { .. } | AdmissionState::Verifying(_) => {
                self.handle_not_ready_request(request, StorageAdmissionStateV1::Verifying)
            }
            AdmissionState::Failed { .. } => {
                self.handle_not_ready_request(request, StorageAdmissionStateV1::Failed)
            }
        }
    }

    fn handle_not_ready_request(
        &mut self,
        request: RequestV1,
        state: StorageAdmissionStateV1,
    ) -> Result<HandledRequest, SidecarError> {
        match request.method.as_str() {
            "system.status" => {
                require_exact_params(&request.params, &[]).map_err(invalid_params)?;
                Ok(HandledRequest::response(success_response(
                    &request,
                    serde_json::to_value(self.system_status()?).map_err(json_error)?,
                )))
            }
            "app.prepareQuit" => {
                require_exact_params(&request.params, &[]).map_err(invalid_params)?;
                self.cancel_and_join_admission();
                self.safe_to_quit = true;
                Ok(HandledRequest::response(success_response(
                    &request,
                    serde_json::to_value(PrepareQuitResultV1 {
                        safe_to_quit: true,
                        blockers: Vec::new(),
                    })
                    .map_err(json_error)?,
                )))
            }
            _ => Ok(HandledRequest::response(admission_blocked_response(
                &request, state,
            ))),
        }
    }

    fn cancel_and_join_admission(&mut self) {
        let AdmissionState::Verifying(worker) = &mut self.admission else {
            return;
        };
        worker.cancellation.store(true, Ordering::Release);
        let mut worker = match std::mem::replace(
            &mut self.admission,
            AdmissionState::Failed {
                completed_at: now_utc(),
            },
        ) {
            AdmissionState::Verifying(worker) => worker,
            _ => unreachable!("verifying admission state changed"),
        };
        if let Some(handle) = worker.handle.take() {
            let _ = handle.join();
        }
    }

    fn system_status(&self) -> Result<SystemStatusG5DV1, SidecarError> {
        let (storage_admission, database, recovery_required, blocker_ids) = match &self.admission {
            AdmissionState::Ready {
                completed_at,
                sidecar,
            } => {
                let blocker_ids = sidecar.storage.blocker_ids()?;
                (
                    StorageAdmissionV1 {
                        schema_version: 1,
                        state: StorageAdmissionStateV1::Ready,
                        started_at: self.started_at.clone(),
                        completed_at: Some(completed_at.clone()),
                        error: None,
                    },
                    DatabaseStatusG5DV1::Healthy {
                        schema_version: APP_SCHEMA_VERSION,
                    },
                    Some(!blocker_ids.is_empty()),
                    blocker_ids,
                )
            }
            AdmissionState::Failed { completed_at } => (
                StorageAdmissionV1 {
                    schema_version: 1,
                    state: StorageAdmissionStateV1::Failed,
                    started_at: self.started_at.clone(),
                    completed_at: Some(completed_at.clone()),
                    error: Some(ErrorV1 {
                        code: "storageAdmissionFailed".to_string(),
                        kind: "storageUnavailable".to_string(),
                        detail: STORAGE_ADMISSION_FAILED_DETAIL_V1.to_string(),
                        retryable: false,
                        outcome_unknown: Some(true),
                    }),
                },
                DatabaseStatusG5DV1::Unavailable {
                    schema_version: None,
                },
                None,
                Vec::new(),
            ),
            AdmissionState::NotStarted { .. } | AdmissionState::Verifying(_) => (
                StorageAdmissionV1 {
                    schema_version: 1,
                    state: StorageAdmissionStateV1::Verifying,
                    started_at: self.started_at.clone(),
                    completed_at: None,
                    error: None,
                },
                DatabaseStatusG5DV1::Verifying {
                    schema_version: None,
                },
                None,
                Vec::new(),
            ),
        };
        Ok(SystemStatusG5DV1 {
            schema_version: 1,
            state: SystemStateG5DV1::ShellReady,
            sidecar: self.ready.clone(),
            storage_admission,
            database,
            recovery_required,
            blocker_ids,
        })
    }

    fn poll_watch_events(&mut self) -> Vec<EventV1> {
        match &mut self.admission {
            AdmissionState::Ready { sidecar, .. } => sidecar.poll_watch_events(),
            _ => Vec::new(),
        }
    }

    fn poll_runtime_events(&mut self) -> Result<(Vec<ResponseV1>, Vec<EventV1>), SidecarError> {
        match &mut self.admission {
            AdmissionState::Ready { sidecar, .. } => sidecar.poll_runtime_events(),
            _ => Ok((Vec::new(), Vec::new())),
        }
    }

    fn safe_to_quit(&self) -> bool {
        self.safe_to_quit
    }

    fn storage_is_ready(&self) -> bool {
        matches!(self.admission, AdmissionState::Ready { .. })
    }

    fn maintenance_tick(&mut self) -> Result<(), SidecarError> {
        let AdmissionState::Ready { sidecar, .. } = &mut self.admission else {
            return Ok(());
        };
        sidecar.maintenance_tick().map(|_| ())
    }
}

impl Drop for SidecarSession {
    fn drop(&mut self) {
        self.cancel_and_join_admission();
    }
}

impl Sidecar {
    #[cfg(test)]
    fn initialize(
        database_path: std::path::PathBuf,
        ready: ReadyPayloadV1,
        agent_runtime: agent_runtime::AgentRuntime,
        cancellation: &AtomicBool,
    ) -> Result<Self, SidecarError> {
        Self::initialize_with_seal(database_path, ready, agent_runtime, cancellation, None)
    }

    fn initialize_with_seal(
        database_path: std::path::PathBuf,
        ready: ReadyPayloadV1,
        agent_runtime: agent_runtime::AgentRuntime,
        cancellation: &AtomicBool,
        seal: Option<&str>,
    ) -> Result<Self, SidecarError> {
        // macOS native and explicit long-output fixtures use the same verified
        // migration/admission path. Blocked platforms keep their existing format.
        let mut storage = if agent_runtime.uses_durable_output() {
            Storage::open_for_durable_admission_with_seal(&database_path, cancellation, seal)?
        } else {
            Storage::open_for_admission(&database_path, cancellation)?
        };
        admission_not_cancelled(cancellation)?;
        if let Some(data_dir) = database_path.parent() {
            background_check::clean_leftovers(data_dir);
        }
        let from_seal = storage.opened_from_seal();
        let mut projects = ProjectManager::new(&database_path)?;
        // The CLI paths pinned in Settings (Orca-style stage 1).
        #[cfg(unix)]
        projects.apply_cli_paths();
        admission_not_cancelled(cancellation)?;
        storage.recover_unclean_shutdown()?;
        let g5 = chat::G5Manager::default();
        agent_runtime.recover_unclean_runs_until(&mut storage, &mut projects, cancellation)?;
        admission_not_cancelled(cancellation)?;
        agent_runtime.reconcile_resolved_catalogs(&mut storage, &projects)?;
        g5.recover_unclean_runs(&mut storage, &mut projects)?;
        orchestration::pause_after_restart(&mut storage).map_err(orchestration_dispatch::failure)?;
        admission_not_cancelled(cancellation)?;
        storage.register_app_instance(&ready)?;
        admission_not_cancelled(cancellation)?;
        // Build holds this same app left with an earlier engine, restored
        // before any request is answered (ADE stabilization A).
        let build_hold_file = preview_build_holds::HoldFile::in_directory(
            database_path.parent().unwrap_or_else(|| Path::new(".")),
        );
        let mut sidecar = Self {
            storage,
            #[cfg(target_os = "macos")]
            login: provider_login_manager::LoginManager::default(),
            #[cfg(target_os = "macos")]
            claude_login: provider_login_manager::LoginManager::claude(),
            #[cfg(target_os = "macos")]
            install: provider_install_owner::manager::InstallManager::default(),
            projects,
            ready,
            prepared_to_quit: false,
            safe_to_quit: false,
            g5,
            agent_runtime,
            pending_agent_cancels: BTreeMap::new(),
            deferred_runtime_error: None,
            pending_agent_capabilities: BTreeMap::new(),
            pending_agent_starts: BTreeMap::new(),
            start_arrivals: 0,
            workflow_chats: Default::default(),
            preview_build_holds: build_hold_file.restore(),
            build_hold_file,
            workflow_requests: Default::default(),
            workflow_outbound: Vec::new(),
            workflow_roots: Default::default(),
            workflow_announcements: Vec::new(),
            workflow_busy: BTreeMap::new(),
            workflow_waiting: BTreeMap::new(),
            workflow_turn: 0,
            workflow_queued_roots: Default::default(),
            maintenance_scheduler: storage_lifetime::scheduler::CooperativeScheduler::default(),
            maintenance_poisoned: false,
            background_check: background_check::BackgroundCheck::new(from_seal),
        };
        // A provider sign-in hold left by a run that has since durably ended
        // (for example it was settled just before the app closed) is released
        // before the first provider request can trip over it.
        sidecar.release_settled_fences();
        Ok(sidecar)
    }

    fn handle_request(&mut self, request: RequestV1) -> Result<HandledRequest, SidecarError> {
        match self.handle_validated_request(request.clone()) {
            Err(error) if error.kind() == "invalidParams" => Ok(HandledRequest::response(
                error_response(&request, "invalidParams", "invalidRequest", error.detail()),
            )),
            // An unconnected provider is an ordinary refusal of this request,
            // not a broken service: answer it instead of ending the sidecar.
            Err(error) if error.kind() == "providerDisconnected" => Ok(HandledRequest::response(
                error_response(&request, "providerDisconnected", "requestBlocked", error.detail()),
            )),
            other => other,
        }
    }

    fn handle_validated_request(
        &mut self,
        request: RequestV1,
    ) -> Result<HandledRequest, SidecarError> {
        if self.maintenance_poisoned && request.method != "system.status" {
            return Err(maintenance_poisoned_error());
        }
        if request.method == "provider.login" && matches!(request.params["action"].as_str(), Some("start" | "check" | "submitCode")) && self.agent_runtime.uses_native_providers() {
            let runtime = if request.params["provider"] == "claude" { "claude-code" } else { "codex" };
            if self.projects.provider_connections().map_err(|_| SidecarError::new("providerDisconnected","connection settings unavailable"))?[runtime] != true {
                return Err(SidecarError::new("providerDisconnected","connect the provider in settings first"));
            }
        }
        // This single dispatcher serializes admission before any asynchronous
        // login, discovery, native run, or installer worker can be reserved.
        #[cfg(target_os = "macos")]
        if self.installation_conflicts(&request) {
            return Ok(HandledRequest::response(error_response(
                &request, "providerBusy", "requestBlocked",
                "installation and provider work cannot overlap; check status or request cancellation",
            )));
        }
        // A save, merge, discard, cleanup or erasure waits only for its own
        // task; applying a copy to the user's folder waits for every team
        // (work_scope.rs, ADE multi-project P2′).
        if let Some((code, detail)) = self.write_refusal(&request) {
            if code == "invalidParams" {
                return Err(invalid_params(detail.into()));
            }
            return Ok(HandledRequest::response(error_response(&request, code, "requestBlocked", detail)));
        }
        if self.projects.application_running()
            && !matches!(request.method.as_str(), "system.status" | "app.prepareQuit")
            && !(request.method == "project.catalog" && matches!(request.params["action"].as_str(), Some("applicationStatus" | "chatApplicationStatus" | "applicationHistory" | "cancelApplication")))
        {
            return Ok(HandledRequest::response(error_response(&request, "applicationBusy", "requestBlocked", "source application owns the active write slot")));
        }
        if self.prepared_to_quit
            && !matches!(
                request.method.as_str(),
                "app.prepareQuit"
                    | "system.status"
                    | "recovery.list"
                    | "recovery.inspect"
                    | "recovery.markResolved"
                    | "recovery.inspectAgent"
                    | "recovery.resolveAgent"
            )
        {
            return Ok(HandledRequest::response(error_response(
                &request,
                "quitting",
                "requestBlocked",
                "sidecar is prepared to quit and blocks new requests",
            )));
        }

        if matches!(
            request.method.as_str(),
            "project.getRoleSettings"
                | "project.updateRoleSettings"
                | "workspace.prepareChat"
                | "workspace.abandonPrepared"
                | "chat.create"
                | "chat.list"
                | "chat.get"
                | "chat.appendMessage"
                | "run.startFixture"
                | "run.cancel"
                | "recovery.list"
                | "recovery.inspect"
                | "recovery.markResolved"
                | "agent.getCapabilities"
                | "agent.getModelChoices"
                | "agent.outputHead"
                | "agent.outputPage"
                | "run.startAgent"
                | "run.cancelAgent"
                | "recovery.inspectAgent"
                | "recovery.resolveAgent"
        ) {
            return if matches!(
                request.method.as_str(),
                "agent.getCapabilities"
                    | "agent.getModelChoices"
                    | "agent.outputHead"
                    | "agent.outputPage"
                    | "run.startAgent"
                    | "run.cancelAgent"
                    | "recovery.inspectAgent"
                    | "recovery.resolveAgent"
            ) {
                self.handle_agent_request(request)
            } else {
                self.handle_g5_request(request)
            };
        }

        if request.method == "project.catalog" && request.params["action"] == "cancelTeamTask" {
            return self.cancel_team_task(request);
        }
        let action = match request.method.as_str() {
            "run.approval" => {
                let result = match self.agent_runtime.approval_request(
                    &mut self.storage,
                    &self.projects,
                    &request.params,
                ) {
                    Ok(result) => result,
                    Err(error) => {
                        return Ok(HandledRequest::response(error_response(
                            &request,
                            "approvalUnavailable",
                            error.kind(),
                            error.detail(),
                        )))
                    }
                };
                Ok(project::ProjectAction {
                    result,
                    ..project::ProjectAction::default()
                })
            }
            "provider.install" => {
                // User-approved macOS activation. Each execution still requires
                // a fresh destination-bound consent plan; status never installs.
                #[cfg(target_os = "macos")]
                let result = self.install.request(&self.storage, &request.params, true)?;
                #[cfg(not(target_os = "macos"))]
                let result = serde_json::json!({"state":"unsupported","operationId":null,"provider":null,"plan":null,"error":null,"cancelRequested":false});
                Ok(project::ProjectAction { result, ..project::ProjectAction::default() })
            }
            "provider.login" => {
                #[cfg(target_os = "macos")]
                let result =
                    if request.params.get("provider").and_then(Value::as_str) == Some("claude") {
                        self.claude_login.request_with_projects(&self.storage, &request.params, &self.projects)?
                    } else {
                        self.login.request_with_projects(&self.storage, &request.params, &self.projects)?
                    };
                #[cfg(not(target_os = "macos"))]
                let result = serde_json::json!({"state":"unsupported","attemptId":null,"authUrl":null,"error":null});
                Ok(project::ProjectAction {
                    result,
                    ..project::ProjectAction::default()
                })
            }
            "system.status" => Ok({
                require_exact_params(&request.params, &[]).map_err(invalid_params)?;
                project::ProjectAction {
                    result: Value::Null,
                    ..project::ProjectAction::default()
                }
            }),
            "storage.status" => Ok({
                elsecrew_protocol::storage_lifetime_v1::validate_storage_status_request_v1(
                    &request.params,
                )
                .map_err(|error| invalid_params(error.to_string()))?;
                project::ProjectAction {
                    result: serde_json::to_value(self.storage.lifetime_status()?)
                        .map_err(json_error)?,
                    ..project::ProjectAction::default()
                }
            }),
            "app.prepareQuit" => Ok({
                require_exact_params(&request.params, &[]).map_err(invalid_params)?;
                if !self.prepared_to_quit {
                    self.projects.stop_application();
                    self.projects.stop_watchers();
                    orchestration::pause_after_restart(&mut self.storage).map_err(orchestration_dispatch::failure)?;
                    self.workflow_chats.clear();
                    self.workflow_waiting.clear();
                    self.workflow_queued_roots.clear();
                    self.prepared_to_quit = true;
                }
                self.agent_runtime
                    .prepare_quit(&mut self.storage, &mut self.projects);
                let blockers = self
                    .g5
                    .prepare_quit(&mut self.storage, &mut self.projects)
                    .map_err(|failure| SidecarError::new(failure.kind, failure.detail))?;
                #[cfg(target_os = "macos")]
                let login_blockers = {
                    let mut blockers = Vec::new();
                    if !self.login.prepare_quit() {
                        blockers.push("provider-login:codex".to_owned());
                    }
                    if !self.claude_login.prepare_quit() {
                        blockers.push("provider-login:claude".to_owned());
                    }
                    if !self.install.prepare_quit(&self.storage) {
                        blockers.push("provider-install".to_owned());
                    }
                    blockers
                };
                #[cfg(not(target_os = "macos"))]
                let login_blockers: Vec<String> = Vec::new();
                let login_stopped = login_blockers.is_empty();
                // Live work is listed by bare ID, apart from the stored `run:`
                // and `lock:` records: the app may close over stored records
                // only (the next start recovers them), never over live work.
                let mut runtime_blockers = self.agent_runtime.owned_run_ids();
                runtime_blockers.extend(self.g5.active_run_ids());
                if blockers.is_empty()
                    && login_stopped
                    && runtime_blockers.is_empty()
                    && self.pending_agent_cancels.is_empty()
                    && self.pending_agent_capabilities.is_empty()
                    && self.pending_agent_starts.is_empty()
                    && !self.safe_to_quit
                {
                    self.storage.checkpoint()?;
                    self.storage
                        .mark_app_instance_clean(&self.ready.sidecar_instance_id)?;
                    self.safe_to_quit = true;
                }
                let mut blockers = self.storage.blocker_ids()?;
                blockers.extend(login_blockers);
                for run_id in runtime_blockers {
                    if !blockers.contains(&run_id) {
                        blockers.push(run_id);
                    }
                }
                for run_id in self.pending_agent_cancels.keys() {
                    if !blockers.contains(run_id) {
                        blockers.push(run_id.clone());
                    }
                }
                blockers.extend(self.pending_agent_starts.keys().map(|id| format!("agent-start:{id}")));
                blockers.extend(self.pending_agent_capabilities.keys().map(|id| format!("agent-discovery:{id}")));
                project::ProjectAction {
                    result: serde_json::to_value(PrepareQuitResultV1 {
                        safe_to_quit: self.safe_to_quit && blockers.is_empty(),
                        blockers,
                    })
                    .map_err(json_error)?,
                    ..project::ProjectAction::default()
                }
            }),
            "project.catalog" => match request.params.get("action").and_then(Value::as_str) {
                Some("workspaceCleanupList") => {
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    self.projects.workspace_cleanup_list(&self.storage)
                }
                Some("cleanupWorkspace") => {
                    let params = require_exact_params(&request.params, &["action", "chatId", "confirmed"]).map_err(invalid_params)?;
                    // The task itself must be idle: checked by `write_refusal`.
                    if params["confirmed"] != true || self.g5.cleanup_blocked() {
                        return Err(invalid_params("cleanup requires explicit confirmation and idle execution".into()));
                    }
                    self.projects.cleanup_workspace(&mut self.storage, param_string(params,"chatId").map_err(invalid_params)?, &request.request_id)
                }
                Some("chatErasureList") => {
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    self.projects.chat_erasure_list(&self.storage)
                }
                Some("eraseChatContent") => {
                    // Same explicit-confirmation and idle gate as copy cleanup (docs/proposals/m5-chat-erasure.md).
                    let params = require_exact_params(&request.params, &["action", "chatId", "confirmed"]).map_err(invalid_params)?;
                    // The task itself must be idle: checked by `write_refusal`.
                    if params["confirmed"] != true || self.g5.cleanup_blocked() {
                        return Err(invalid_params("chat erasure requires explicit confirmation and idle execution".into()));
                    }
                    self.projects.erase_chat_content(&mut self.storage, param_string(params,"chatId").map_err(invalid_params)?, &request.request_id)
                }

                Some("getAutomationPermissions" | "setAutomationPermissions") => {
                    let setting = request.params["action"] == "setAutomationPermissions";
                    let fields: &[&str] = if setting { &["action", "projectId", "permissions", "confirmed"] } else { &["action", "projectId"] };
                    let params = require_exact_params(&request.params, fields).map_err(invalid_params)?;
                    let change = if setting {
                        if params["confirmed"] != true { return Err(invalid_params("permission confirmation required".into())); }
                        Some(serde_json::from_value::<project::automation_permissions::AutomationPermissions>(params["permissions"].clone()).map_err(|_| invalid_params("invalid automation permissions".into()))?)
                    } else { None };
                    self.projects.automation_settings(&mut self.storage, param_string(params,"projectId").map_err(invalid_params)?, change, &request.request_id)
                }

                Some("cancelApplication") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "applicationId"]).map_err(invalid_params)?;
                    self.projects.cancel_application(param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "applicationId").map_err(invalid_params)?)
                }
                Some("cancelApplicationConfirmation") => {
                    let params = require_exact_params(&request.params, &["action", "confirmationId"]).map_err(invalid_params)?;
                    self.projects.cancel_application_confirmation(param_string(params, "confirmationId").map_err(invalid_params)?)
                }
                Some("openApplicationConfirmation") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "chatId", "fingerprint"]).map_err(invalid_params)?;
                    self.projects.open_application_confirmation(&mut self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "chatId").map_err(invalid_params)?, param_string(params, "fingerprint").map_err(invalid_params)?, &request.request_id)
                }
                Some("inspectChatDiscard" | "discardChatWorkspace") => {
                    // This task's agents must be idle: checked by `write_refusal`.
                    let committing = request.params["action"] == "discardChatWorkspace";
                    let fields = ["chatId", "taskId", "projectId", "worktreeId", "workspaceIdentity"];
                    let params = if committing {
                        let outer = require_exact_params(&request.params, &["action", "inspection", "confirmed"]).map_err(invalid_params)?;
                        if outer["confirmed"] != true { return Err(invalid_params("workspace discard requires explicit confirmation".into())); }
                        require_exact_params(&outer["inspection"], &["chatId", "taskId", "projectId", "worktreeId", "workspaceIdentity", "chatRevision"]).map_err(invalid_params)?
                    } else {
                        require_exact_params(&request.params, &["action", "chatId", "taskId", "projectId", "worktreeId", "workspaceIdentity"]).map_err(invalid_params)?
                    };
                    for field in fields { param_string(params, field).map_err(invalid_params)?; }
                    let address = project::WorkspaceAddress {
                        chat_id: param_string(params, "chatId").map_err(invalid_params)?.to_owned(),
                        project_id: param_string(params, "projectId").map_err(invalid_params)?.to_owned(),
                        worktree_id: param_string(params, "worktreeId").map_err(invalid_params)?.to_owned(),
                        workspace_identity: param_string(params, "workspaceIdentity").map_err(invalid_params)?.to_owned(),
                    };
                    let task_id = param_string(params, "taskId").map_err(invalid_params)?;
                    if committing {
                        let revision = params["chatRevision"].as_u64().filter(|value| *value > 0 && *value <= 9_007_199_254_740_991).ok_or_else(|| invalid_params("invalid chat revision".into()))?;
                        self.g5.discard_workspace(&mut self.storage, &mut self.projects, &address, task_id, revision, &request.request_id)
                            .map(|chat| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"discardChatWorkspace","chat":chat}), ..Default::default() })
                    } else {
                        self.g5.preview_workspace_discard(&self.storage, &self.projects, &address, task_id)
                            .map(|inspection| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"inspectChatDiscard","inspection":inspection}), ..Default::default() })
                    }
                }
                Some(action @ ("getWorkspaceFolder" | "setWorkspaceFolder" | "resetWorkspaceFolder")) => {
                    let result = match action {
                        "setWorkspaceFolder" => {
                            let params = require_exact_params(&request.params, &["action", "path"]).map_err(invalid_params)?;
                            self.projects.set_workspace_folder(&self.storage, Some(param_string(params, "path").map_err(invalid_params)?))
                        }
                        "resetWorkspaceFolder" => {
                            require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                            self.projects.set_workspace_folder(&self.storage, None)
                        }
                        _ => {
                            require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                            self.projects.workspace_folder()
                        }
                    };
                    result.map(|folder| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":action,"folder":folder}), ..Default::default() })
                }
                Some("inspectSourceChanges") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"]).map_err(invalid_params)?;
                    self.projects.source_uncommitted(&self.storage, param_string(params, "projectId").map_err(invalid_params)?)
                        .map(|changes| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"inspectSourceChanges","changes":changes}), ..Default::default() })
                }
                Some(action @ ("inspectChatMerge" | "mergeChatWorkspace")) => {
                    let merging = action == "mergeChatWorkspace";
                    // No agent of this task may be writing (`write_refusal`).
                    // Other tasks write only their own workspaces, and the
                    // app's Git writes all run on this dispatcher thread.
                    let mut fields = vec!["action", "chatId", "projectId", "worktreeId", "workspaceIdentity"];
                    if merging { fields.extend(["expectedHead", "expectedBase", "keepConflicts", "confirmed"]); }
                    let params = require_exact_params(&request.params, &fields).map_err(invalid_params)?;
                    if merging && params["confirmed"] != true { return Err(invalid_params("merging requires explicit confirmation".into())); }
                    let address = project::WorkspaceAddress {
                        chat_id: param_string(params, "chatId").map_err(invalid_params)?.to_owned(),
                        project_id: param_string(params, "projectId").map_err(invalid_params)?.to_owned(),
                        worktree_id: param_string(params, "worktreeId").map_err(invalid_params)?.to_owned(),
                        workspace_identity: param_string(params, "workspaceIdentity").map_err(invalid_params)?.to_owned(),
                    };
                    let result = if merging {
                        let oid = |key: &str| param_string(params, key).map_err(invalid_params).and_then(|value| {
                            (matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
                                .then_some(value).ok_or_else(|| invalid_params("invalid commit id".into()))
                        });
                        let (head, base) = (oid("expectedHead")?, oid("expectedBase")?);
                        let keep = params["keepConflicts"].as_bool().ok_or_else(|| invalid_params("invalid keepConflicts".into()))?;
                        self.projects.workspace_merge(&self.storage, &address, head, base, keep)
                            .map(|mut outcome| { outcome["schemaVersion"] = serde_json::json!(1); outcome["action"] = serde_json::json!(action); outcome })
                    } else {
                        self.projects.workspace_merge_inspect(&self.storage, &address)
                            .map(|merge| serde_json::json!({"schemaVersion":1,"action":action,"merge":merge}))
                    };
                    result.map(|result| project::ProjectAction { result, ..Default::default() })
                }
                Some("applicationCapabilities") => {
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    Ok(self.projects.application_capabilities())
                }
                Some(action @ ("inspectGitTrust" | "confirmGitTrust" | "revokeGitTrust")) => {
                    if action == "confirmGitTrust" {
                        let params = require_exact_params(&request.params, &["action", "identity", "confirmed"]).map_err(invalid_params)?;
                        require_exact_params(&params["identity"], &["installationPath", "volumePath", "directoryId", "commonName", "organization"]).map_err(invalid_params)?;
                        if params["confirmed"] != true { return Err(invalid_params("Git trust requires explicit confirmation".into())); }
                    } else {
                        require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    }
                    #[cfg(windows)]
                    {
                        let result = match action {
                            "inspectGitTrust" => self.projects.preview_git_trust().map(|inspection| serde_json::json!({"schemaVersion":1,"action":action,"inspection":inspection})),
                            "confirmGitTrust" => {
                                let identity = serde_json::from_value(request.params["identity"].clone()).map_err(|_| invalid_params("invalid Git trust identity".into()))?;
                                self.projects.confirm_git_trust(identity, true).map(|inspection| serde_json::json!({"schemaVersion":1,"action":action,"inspection":inspection}))
                            },
                            _ => self.projects.revoke_git_trust().map(|()| serde_json::json!({"schemaVersion":1,"action":action,"revoked":true})),
                        };
                        result.map(|result| project::ProjectAction { result, ..Default::default() })
                    }
                    #[cfg(not(windows))]
                    { return Ok(HandledRequest::response(error_response(&request, "methodUnavailable", "unsupportedCapability", "Windows Git trust is not available on this platform"))); }
                }
                Some("getProviderConnections" | "setProviderConnection") => {
                    let action = request.params["action"].as_str().unwrap();
                    let connections = if action == "setProviderConnection" {
                        let params = require_exact_params(&request.params, &["action", "runtime", "connected"]).map_err(invalid_params)?;
                        let connected = params["connected"].as_bool().ok_or_else(|| invalid_params("invalid connection choice".into()))?;
                        if !connected && (!self.workflow_chats.is_empty() || !self.agent_runtime.owned_run_ids().is_empty() || !self.pending_agent_starts.is_empty() || !self.pending_agent_capabilities.is_empty() || !self.pending_agent_cancels.is_empty()) {
                            return Ok(HandledRequest::response(error_response(&request,"providerBusy","requestBlocked","finish or stop provider work before changing connections")));
                        }
                        #[cfg(target_os = "macos")]
                        if !connected && (self.login.blocks_installation(&self.storage) || self.claude_login.blocks_installation(&self.storage)) {
                            return Ok(HandledRequest::response(error_response(&request,"providerBusy","requestBlocked","finish login before changing connections")));
                        }
                        let runtime = param_string(params,"runtime").map_err(invalid_params)?;
                        self.projects.set_provider_connection(runtime,connected)
                    } else {
                        require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                        self.projects.provider_connections()
                    };
                    connections.map(|connections| project::ProjectAction {result:serde_json::json!({"schemaVersion":1,"action":action,"connections":connections}),..Default::default()})
                }
                #[cfg(unix)]
                Some(action @ ("getCliPaths" | "setCliPath")) => {
                    // Orca-style stage 1: the person's own `claude` and
                    // `codex`, where they were found or pinned, and their
                    // version. Nothing here reads a sign-in.
                    let saved = if action == "setCliPath" {
                        let params = require_exact_params(&request.params, &["action", "runtime", "path"]).map_err(invalid_params)?;
                        let path = match &params["path"] {
                            Value::Null => None,
                            Value::String(path) => Some(path.as_str()),
                            _ => return Err(invalid_params("invalid cli path".into())),
                        };
                        self.projects.set_cli_path(param_string(params, "runtime").map_err(invalid_params)?, path)
                    } else {
                        require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                        self.projects.cli_paths()
                    };
                    saved.map(|_| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":action,"cli":{
                        "codex": cli_locator::describe(cli_locator::Cli::Codex),
                        "claude-code": cli_locator::describe(cli_locator::Cli::Claude),
                    }}), ..Default::default() })
                }
                Some(action @ ("getRunLimits" | "setRunLimit")) => {
                    // How many runs of a provider may work at once (ADE multi-project P3′).
                    let limits = if action == "setRunLimit" {
                        let params = require_exact_params(&request.params, &["action", "runtime", "limit"]).map_err(invalid_params)?;
                        let limit = params["limit"].as_u64().ok_or_else(|| invalid_params("invalid run limit".into()))?;
                        self.projects.set_run_limit(param_string(params, "runtime").map_err(invalid_params)?, limit)
                    } else {
                        require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                        self.projects.run_limits()
                    };
                    limits.map(|limits| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":action,"limits":limits}), ..Default::default() })
                }
                Some("getAppRoleDefaults") => {
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    self.storage.custom_roles_enabled().map_err(|error| ProjectFailure::manifest(error.detail)).and_then(|custom| self.projects.app_role_defaults(custom)).map(|settings| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"getAppRoleDefaults","settings":settings}), ..Default::default() })
                }
                Some("updateAppRoleDefaults") => {
                    let keys: &[&str] = if request.params.get("roleDefinitions").is_some() { &["action", "expectedRevision", "roles", "roleDefinitions"] } else { &["action", "expectedRevision", "roles"] };
                    let params = require_exact_params(&request.params, keys).map_err(invalid_params)?;
                    let revision = params.get("expectedRevision").and_then(Value::as_u64).ok_or_else(|| invalid_params("invalid settings revision".into()))?;
                    self.projects.update_app_role_defaults(&self.storage, revision, params["roles"].clone(), params.get("roleDefinitions").cloned()).map(|settings| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"updateAppRoleDefaults","settings":settings}), ..Default::default() })
                }
                Some("backupStorageUsage") => {
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    self.projects.backup_storage_usage()
                }
                Some("setBackupStorageLimit") => {
                    let params = require_exact_params(&request.params, &["action", "expectedLimitBytes", "limitBytes"]).map_err(invalid_params)?;
                    let expected = params.get("expectedLimitBytes").and_then(Value::as_u64).ok_or_else(|| invalid_params("invalid expected budget".to_string()))?;
                    let limit = params.get("limitBytes").and_then(Value::as_u64).ok_or_else(|| invalid_params("invalid budget".to_string()))?;
                    self.projects.set_backup_storage_limit(expected, limit)
                }
                Some("backupPreparations") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"]).map_err(invalid_params)?;
                    self.projects.backup_preparations(&self.storage, param_string(params, "projectId").map_err(invalid_params)?)
                }
                Some("backupRetention") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"]).map_err(invalid_params)?;
                    self.projects.backup_retention(&self.storage, param_string(params, "projectId").map_err(invalid_params)?)
                }
                Some("inspectBackupCleanup") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "reviewId"]).map_err(invalid_params)?;
                    self.projects.inspect_backup_cleanup(&self.storage, param_string(params,"projectId").map_err(invalid_params)?, param_string(params,"reviewId").map_err(invalid_params)?)
                }
                Some("inspectApplicationRetirement") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "applicationId"]).map_err(invalid_params)?;
                    self.projects.inspect_application_retirement(&self.storage, param_string(params,"projectId").map_err(invalid_params)?, param_string(params,"applicationId").map_err(invalid_params)?)
                }
                Some("retireApplication") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "applicationId", "fingerprint"]).map_err(invalid_params)?;
                    self.projects.retire_application(&mut self.storage, param_string(params,"projectId").map_err(invalid_params)?, param_string(params,"applicationId").map_err(invalid_params)?, param_string(params,"fingerprint").map_err(invalid_params)?, &request.request_id)
                }
                Some("cleanupBackup") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "reviewId", "fingerprint"]).map_err(invalid_params)?;
                    self.projects.cleanup_backup(&mut self.storage, param_string(params,"projectId").map_err(invalid_params)?, param_string(params,"reviewId").map_err(invalid_params)?, param_string(params,"fingerprint").map_err(invalid_params)?, &request.request_id)
                }
                Some("abandonBackupPreparation") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "reviewId", "fingerprint"]).map_err(invalid_params)?;
                    self.projects.abandon_backup_preparation(&mut self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "reviewId").map_err(invalid_params)?, param_string(params, "fingerprint").map_err(invalid_params)?, &request.request_id)
                }
                Some("startApplication") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "chatId", "confirmationId"]).map_err(invalid_params)?;
                    self.projects.start_application_request(&mut self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "chatId").map_err(invalid_params)?, param_string(params, "confirmationId").map_err(invalid_params)?, &request.request_id)
                }
                Some("restoreApplication") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "applicationId", "fingerprint"]).map_err(invalid_params)?;
                    self.projects.restore_application_request(&self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "applicationId").map_err(invalid_params)?, param_string(params, "fingerprint").map_err(invalid_params)?, &request.request_id)
                }
                Some("applicationPreviewPage") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "chatId", "offset", "fingerprint"]).map_err(invalid_params)?;
                    let chat_id = if params["chatId"].is_null() { None } else { Some(param_string(params, "chatId").map_err(invalid_params)?) };
                    let fingerprint = if params["fingerprint"].is_null() { None } else { Some(param_string(params, "fingerprint").map_err(invalid_params)?) };
                    let offset = params["offset"].as_u64().filter(|v| *v <= 100_000).ok_or_else(|| invalid_params("invalid review offset".into()))? as usize;
                    self.projects.application_preview_page(&self.storage, param_string(params, "projectId").map_err(invalid_params)?, chat_id, offset, fingerprint)
                }
                Some("restorationPreview") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "applicationId", "offset", "fingerprint"]).map_err(invalid_params)?;
                    let fingerprint = if params["fingerprint"].is_null() { None } else { Some(param_string(params, "fingerprint").map_err(invalid_params)?) };
                    let offset = params["offset"].as_u64().filter(|v| *v <= 100_000).ok_or_else(|| invalid_params("invalid restoration offset".into()))? as usize;
                    self.projects.restoration_preview(&self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "applicationId").map_err(invalid_params)?, offset, fingerprint)
                }
                Some("chatApplicationPreview") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "chatId"]).map_err(invalid_params)?;
                    self.projects.chat_application_preview(&self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "chatId").map_err(invalid_params)?)
                }
                // `prepareApplicationWorkspace` and `applicationPreview` (the manual,
                // project-level application flow) were retired on 2026-11-13; a
                // task's own workspace and review page replace them.
                Some("applicationHistory") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"]).map_err(invalid_params)?;
                    self.projects.application_history(&self.storage, param_string(params, "projectId").map_err(invalid_params)?)
                }
                Some("applicationStatus") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"]).map_err(invalid_params)?;
                    self.projects.application_status(&self.storage,param_string(params,"projectId").map_err(invalid_params)?)
                }
                Some("applyChatLatest") => {
                    // Latest wins (user decision 2026-11-17): the workspace as it
                    // is now is written over the original, no review step.
                    let params = require_exact_params(&request.params, &["action", "projectId", "chatId"]).map_err(invalid_params)?;
                    self.projects.apply_chat_latest(&self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "chatId").map_err(invalid_params)?)
                }
                Some("inspectChatApply") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "chatId"]).map_err(invalid_params)?;
                    self.projects.inspect_chat_apply(&self.storage, param_string(params, "projectId").map_err(invalid_params)?, param_string(params, "chatId").map_err(invalid_params)?)
                }
                Some("chatApplicationStatus") => {
                    let params = require_exact_params(&request.params, &["action", "projectId", "chatId"]).map_err(invalid_params)?;
                    self.projects.chat_application_status(&self.storage, param_string(params,"projectId").map_err(invalid_params)?, param_string(params,"chatId").map_err(invalid_params)?)
                }
                Some("inspectPreparation") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"]).map_err(invalid_params)?;
                    let project_id = param_string(params, "projectId").map_err(invalid_params)?;
                    // A project that is not stuck mid-preparation has nothing to
                    // close: say so plainly instead of failing.
                    let stuck = self.storage.projection_record("project", project_id)?
                        .is_some_and(|project| project.get("lifecycle").and_then(serde_json::Value::as_str) == Some("recoveryRequired"));
                    if stuck {
                        self.projects.inspect_unstarted_snapshot(&self.storage, project_id)
                            .map(|inspection| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"inspectPreparation","inspection":inspection}), ..Default::default() })
                    } else {
                        Ok(project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"inspectPreparation","inspection":null}), ..Default::default() })
                    }
                }
                Some("abandonPreparation") => {
                    let params = require_exact_params(&request.params, &["action", "inspection"]).map_err(invalid_params)?;
                    let inspection = params.get("inspection").ok_or_else(|| invalid_params("inspection missing".into()))?;
                    self.projects.abandon_unstarted_snapshot(&mut self.storage, inspection, &request.request_id)
                        .map(|()| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"abandonPreparation","inspection":inspection}), ..Default::default() })
                }
                Some("deleteProject" | "deleteChat") => {
                    // Deleting is the user's call (docs/proposals/m5-project-deletion.md):
                    // record it, stop what still runs there, then remove the
                    // app-owned files once those runs have provably exited.
                    let action = request.params["action"].as_str().unwrap();
                    let fields: &[&str] = if action == "deleteChat" { &["action", "projectId", "chatId", "confirmed"] } else { &["action", "projectId", "confirmed"] };
                    let params = require_exact_params(&request.params, fields).map_err(invalid_params)?;
                    if params["confirmed"] != true { return Err(invalid_params("deletion requires explicit confirmation".into())); }
                    let project_id = param_string(params, "projectId").map_err(invalid_params)?;
                    let chat_id = if action == "deleteChat" { Some(param_string(params, "chatId").map_err(invalid_params)?) } else { None };
                    // A build may be writing there (PR #25 re-review B2): the
                    // deletion is not recorded while a hold touches it.
                    let deleted = match (self.preview_build_deletion_refusal(project_id, chat_id), chat_id) {
                        (Some(detail), _) => Err(project::ProjectFailure::manifest(detail)),
                        (None, Some(chat_id)) => self.projects.delete_chat(&mut self.storage, project_id, chat_id, &request.request_id),
                        (None, None) => self.projects.delete_project(&mut self.storage, project_id, &request.request_id),
                    };
                    if deleted.is_ok() {
                        // A stop that could not be recorded leaves the runs to
                        // their ordinary owners; deletion waits for their exit.
                        if let Err(error) = self.stop_sessions_for_removal(project_id, chat_id) {
                            eprintln!("deletion could not stop every session: {}", error.kind);
                        }
                        if self.deletion_idle() {
                            if let Err(error) = self.settle_deleted_work(&request.request_id) {
                                eprintln!("deletion files are still pending: {}", error.kind);
                            }
                        }
                    }
                    deleted
                }
                Some("taskInbox") => {
                    // Every project's tasks at work, waiting for the person or a
                    // review (ADE multi-project P4); `waiting`: in line for a run.
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    let busy = self.busy_chats();
                    self.g5.task_inbox(&self.storage).map(|items| {
                        let items: Vec<Value> = items.into_iter().map(|mut item| {
                            let chat = item["chatId"].as_str().unwrap_or_default().to_owned();
                            item["waiting"] = serde_json::json!(self.workflow_waiting.contains_key(&chat));
                            item["working"] = serde_json::json!(busy.contains(&chat) && !matches!(busy, work_scope::BusyChats::Unknown));
                            item
                        }).collect();
                        // The project badges count every task at work, not only
                        // those the shortened list shows (PR #20 review I4).
                        let working_tasks: Vec<Value> = items.iter()
                            .filter(|item| item["state"] != "reviewReady" && !matches!(item["state"].as_str(), Some("needsAttention" | "recoveryRequired" | "waitingForUser"))
                                || item["state"] == "reviewReady" && (item["working"] == true || item["waiting"] == true))
                            .take(chat::TASK_INBOX_WORKING_MAX)
                            .map(|item| serde_json::json!({"projectId":item["projectId"],"chatId":item["chatId"]}))
                            .collect();
                        let items = chat::order_task_inbox(items);
                        project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"taskInbox","items":items,"workingTasks":working_tasks}), ..Default::default() }
                    })
                }
                Some("workStatus") => {
                    // Any task of any project at work: a run, a start or stop on
                    // its way, or a team between steps (the app update waits).
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    let working = !self.busy_chats().is_empty();
                    Ok(project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"workStatus","working":working}), ..Default::default() })
                }
                Some("finishDeletions") => {
                    require_exact_params(&request.params, &["action"]).map_err(invalid_params)?;
                    let pending = if self.deletion_idle() {
                        self.settle_deleted_work(&request.request_id)
                    } else {
                        self.projects.pending_deletions(&self.storage)
                    };
                    pending.map(|pending| project::ProjectAction { result: serde_json::json!({"schemaVersion":1,"action":"finishDeletions","pending":pending}), ..Default::default() })
                }
                Some("releaseView") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"])
                        .map_err(invalid_params)?;
                    self.projects.release_project_view(
                        &self.storage,
                        param_string(params, "projectId").map_err(invalid_params)?,
                    )
                }
                Some("list") => {
                    let params = require_exact_params(&request.params, &["action", "cursor"])
                        .map_err(invalid_params)?;
                    self.projects.list_saved_projects(
                        &self.storage,
                        param_nullable_string(params, "cursor").map_err(invalid_params)?,
                    )
                }
                Some("reopen") => {
                    let params = require_exact_params(&request.params, &["action", "projectId"])
                        .map_err(invalid_params)?;
                    self.projects.reopen_project(
                            &mut self.storage,
                            param_string(params, "projectId").map_err(invalid_params)?,
                            &request.request_id,
                        ).map(|mut action| {
                            action.result = serde_json::json!({ "schemaVersion": 1, "action": "reopen", "project": action.result });
                            action
                        })
                }
                _ => return Err(invalid_params("invalid project catalog action".to_owned())),
            },
            "project.open" => {
                let initializing = request.params.get("emptyFolderIdentity").is_some();
                // A plain folder with files gets a shadow history (link file).
                let recording = request.params.get("folderRecordIdentity").is_some();
                let keys: &[&str] = if initializing { &["selectedPath", "emptyFolderIdentity"] }
                    else if recording { &["selectedPath", "folderRecordIdentity"] } else { &["selectedPath"] };
                let params = require_exact_params(&request.params, keys).map_err(invalid_params)?;
                let selected = param_string(params, "selectedPath").map_err(invalid_params)?;
                // First, before anything is written to the folder (a new Git
                // record for an empty or plain folder): it may not meet a
                // task's workspace (PR #18 re-review B1).
                let empty_identity = if initializing { Some(param_string(params, "emptyFolderIdentity").map_err(invalid_params)?) } else { None };
                let record_identity = if recording { Some(param_string(params, "folderRecordIdentity").map_err(invalid_params)?) } else { None };
                let prepared = self.projects.refuse_workspace_overlap(&self.storage, std::path::Path::new(selected), "the project folder")
                    .and_then(|()| match (empty_identity, record_identity) {
                        (Some(identity), _) => self.projects.initialize_empty_project(selected, identity),
                        (_, Some(identity)) => self.projects.initialize_folder_project(selected, identity),
                        _ => Ok(()),
                    });
                prepared.and_then(|()| self.projects.open_project(&mut self.storage, selected, &request.request_id))
            }
            "project.getTree" => {
                let params =
                    require_exact_params(&request.params, &["projectId", "parentPath", "cursor"])
                        .map_err(invalid_params)?;
                self.projects.get_tree(
                    &self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                    param_string_allow_empty(params, "parentPath").map_err(invalid_params)?,
                    param_nullable_string(params, "cursor").map_err(invalid_params)?,
                )
            }
            "project.createWorktree" => {
                let params = require_exact_params(&request.params, &["projectId"])
                    .map_err(invalid_params)?;
                self.projects.create_worktree(
                    &mut self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                    &request.request_id,
                )
            }
            "project.close" => {
                let params = require_exact_params(&request.params, &["projectId"])
                    .map_err(invalid_params)?;
                self.projects.close_project(
                    &mut self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                    &request.request_id,
                )
            }
            "file.read" => {
                let params = require_exact_params(&request.params, &["projectId", "path"])
                    .map_err(invalid_params)?;
                self.projects.read_file(
                    &self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                    param_string(params, "path").map_err(invalid_params)?,
                )
            }
            "file.save" => self.handle_file_save(&request)?,
            "file.watch" => {
                let params = require_exact_params(&request.params, &["projectId"])
                    .map_err(invalid_params)?;
                self.projects.watch_project(
                    &self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                )
            }
            "diff.getSummary" => {
                let params = require_exact_params(&request.params, &["projectId"])
                    .map_err(invalid_params)?;
                self.projects.diff_summary(
                    &self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                )
            }
            "diff.getFile" => {
                let params = require_exact_params(&request.params, &["projectId", "path"])
                    .map_err(invalid_params)?;
                self.projects.diff_file(
                    &self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                    param_string(params, "path").map_err(invalid_params)?,
                )
            }
            "workspace.getTree" => {
                let params = require_exact_params(
                    &request.params,
                    &[
                        "chatId",
                        "projectId",
                        "worktreeId",
                        "workspaceIdentity",
                        "parentPath",
                        "cursor",
                    ],
                )
                .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                self.projects
                    .workspace_get_tree(
                        &self.storage,
                        &address,
                        param_string_allow_empty(params, "parentPath").map_err(invalid_params)?,
                        param_nullable_string(params, "cursor").map_err(invalid_params)?,
                    )
                    .map(|action| addressed_action(action, &address))
            }
            "workspace.close" => {
                let params = require_exact_params(
                    &request.params,
                    &["chatId", "projectId", "worktreeId", "workspaceIdentity"],
                )
                .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                self.projects
                    .workspace_close(&self.storage, &address)
                    .map(|action| addressed_action(action, &address))
            }
            "workspace.file.read" => {
                let params = require_exact_params(
                    &request.params,
                    &[
                        "chatId",
                        "projectId",
                        "worktreeId",
                        "workspaceIdentity",
                        "path",
                    ],
                )
                .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                self.projects
                    .workspace_read_file(
                        &self.storage,
                        &address,
                        param_string(params, "path").map_err(invalid_params)?,
                    )
                    .map(|action| addressed_action(action, &address))
            }
            // Result preview (read-only). The address comes from the chat
            // binding at resolve; each read re-checks it (project/preview.rs).
            "preview.resolve" => {
                let params = require_exact_params(&request.params, &["projectId", "chatId", "entry"])
                    .map_err(invalid_params)?;
                self.projects.preview_resolve(
                    &self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                    param_string(params, "chatId").map_err(invalid_params)?,
                    param_nullable_string(params, "entry").map_err(invalid_params)?,
                )
            }
            // Build-then-preview (read-only): what a build would need. Main
            // runs the build itself after the person agrees (project/preview_build.rs).
            "preview.buildPlan" => {
                let params = require_exact_params(&request.params, &["projectId", "chatId"])
                    .map_err(invalid_params)?;
                self.projects.preview_build_plan(
                    &self.storage,
                    param_string(params, "projectId").map_err(invalid_params)?,
                    param_string(params, "chatId").map_err(invalid_params)?,
                )
            }
            // The build's write hold (work_scope.rs): reserved before a job
            // starts, released once its processes are proven ended.
            "preview.buildReserve" => {
                let params = require_exact_params(&request.params, &["projectId", "chatId", "holdId"]).map_err(invalid_params)?;
                let project_id = param_string(params, "projectId").map_err(invalid_params)?.to_owned();
                let chat_id = param_string(params, "chatId").map_err(invalid_params)?.to_owned();
                let hold_id = param_string(params, "holdId").map_err(invalid_params)?.to_owned();
                self.preview_build_reserve(&project_id, &chat_id, &hold_id)
            }
            "preview.buildRelease" => {
                let params = require_exact_params(&request.params, &["holdId", "chatId"]).map_err(invalid_params)?;
                let hold = param_string(params, "holdId").map_err(invalid_params)?.to_owned();
                let chat = param_string(params, "chatId").map_err(invalid_params)?.to_owned();
                self.preview_build_release(&hold, &chat)
            }
            "preview.buildHolds" => {
                let params = require_exact_params(&request.params, &["holds", "pending", "leftoversSettled", "leftoversSuspected"]).map_err(invalid_params)?;
                let flag = |name: &str| params.get(name).and_then(Value::as_bool)
                    .ok_or_else(|| invalid_params(format!("{name} must be a boolean")));
                let (settled, suspected) = (flag("leftoversSettled")?, flag("leftoversSuspected")?);
                if settled && suspected {
                    return Err(invalid_params("leftovers cannot be settled and suspected at once".into()));
                }
                let list = |name: &str| -> Result<std::collections::BTreeMap<String, String>, SidecarError> {
                    let mut map = std::collections::BTreeMap::new();
                    for entry in params.get(name).and_then(Value::as_array).ok_or_else(|| invalid_params(format!("{name} must be a list")))? {
                        let entry = require_exact_params(entry, &["holdId", "chatId"]).map_err(invalid_params)?;
                        map.insert(param_string(entry, "holdId").map_err(invalid_params)?.to_owned(), param_string(entry, "chatId").map_err(invalid_params)?.to_owned());
                    }
                    Ok(map)
                };
                self.preview_build_sync(list("holds")?, list("pending")?, settled, suspected)
            }
            "preview.readAsset" => {
                let params = require_exact_params(
                    &request.params,
                    &["chatId", "projectId", "worktreeId", "workspaceIdentity", "previewHandle", "path", "offset"],
                )
                .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                let offset = param_u64(params, "offset").map_err(invalid_params)?;
                if offset >= elsecrew_protocol::preview_v1::PREVIEW_ASSET_MAX_BYTES_V1 {
                    return Err(invalid_params("preview read offset is out of range".into()));
                }
                self.projects
                    .preview_read_asset(
                        &self.storage,
                        param_string(params, "previewHandle").map_err(invalid_params)?,
                        &address,
                        param_string(params, "path").map_err(invalid_params)?,
                        offset,
                    )
                    .map(|action| addressed_action(action, &address))
            }
            "workspace.resolveSaveRecovery" => {
                let params = require_exact_params(&request.params,
                    &["chatId", "projectId", "worktreeId", "workspaceIdentity", "saveId", "expectedLockRevision", "decision", "confirmed"])
                    .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                let save_id = param_string(params, "saveId").map_err(invalid_params)?;
                let revision = param_u64(params, "expectedLockRevision").map_err(invalid_params)?;
                let decision = param_string(params, "decision").map_err(invalid_params)?;
                if params.get("confirmed") != Some(&Value::Bool(true)) || revision == 0
                    || revision > elsecrew_protocol::MAX_SEQUENCE || !matches!(decision, "complete" | "abort") {
                    return Err(invalid_params("explicit save recovery confirmation is invalid".into()));
                }
                if !cfg!(windows) || !project::WINDOWS_SAVE_RECOVERY_MUTATIONS_ENABLED {
                    return Ok(HandledRequest::response(error_response(&request, "methodUnavailable", "unsupportedCapability",
                        "Windows save recovery mutations have not been activated")));
                }
                #[cfg(windows)]
                {
                    let result = if decision == "abort" {
                        self.projects.abort_windows_save(&mut self.storage, &address, save_id, revision, &request.request_id)
                    } else {
                        self.projects.resume_windows_save_cleanup(&mut self.storage, &address, save_id, revision, &request.request_id)
                    };
                    result.map(|action| addressed_action(action, &address))
                }
                #[cfg(not(windows))]
                { let _ = (address, save_id); unreachable!("non-Windows recovery rejected above") }
            }
            "workspace.saveRecovery" => {
                let params = require_exact_params(&request.params,
                    &["chatId", "projectId", "worktreeId", "workspaceIdentity"])
                    .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                #[cfg(windows)]
                { self.projects.describe_windows_save_recovery(&self.storage, &address)
                    .map(|action| addressed_action(action, &address)) }
                #[cfg(not(windows))]
                { let _ = address; return Ok(HandledRequest::response(error_response(
                    &request, "methodUnavailable", "unsupportedCapability",
                    "Windows save recovery is not available on this platform"))); }
            }
            "workspace.file.save" => self.handle_workspace_file_save(&request)?,
            "workspace.file.watch" => {
                let params = require_exact_params(
                    &request.params,
                    &["chatId", "projectId", "worktreeId", "workspaceIdentity"],
                )
                .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                self.projects
                    .workspace_watch(&self.storage, &address)
                    .map(|action| addressed_action(action, &address))
            }
            "workspace.diff.getSummary" => {
                let params = require_exact_params(
                    &request.params,
                    &["chatId", "projectId", "worktreeId", "workspaceIdentity"],
                )
                .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                self.projects
                    .workspace_diff_summary(&self.storage, &address)
                    .map(|action| addressed_action(action, &address))
            }
            "workspace.diff.getFile" => {
                let params = require_exact_params(
                    &request.params,
                    &[
                        "chatId",
                        "projectId",
                        "worktreeId",
                        "workspaceIdentity",
                        "path",
                    ],
                )
                .map_err(invalid_params)?;
                let address = workspace_address(params).map_err(invalid_params)?;
                self.projects
                    .workspace_diff_file(
                        &self.storage,
                        &address,
                        param_string(params, "path").map_err(invalid_params)?,
                    )
                    .map(|action| addressed_action(action, &address))
            }
            _ => {
                return Ok(HandledRequest::response(error_response(
                    &request,
                    "methodUnavailable",
                    "unsupportedCapability",
                    "method is not exposed by the G4 sidecar",
                )))
            }
        };

        let action = match action {
            Ok(action) => action,
            Err(failure) => {
                return Ok(HandledRequest::response(project_error_response(
                    &request, &failure,
                )))
            }
        };
        // The stdio loop advances watchers after responses (and on its 100ms
        // idle tick). Do not repeat a scan/identity check before every project
        // response, which delays user requests while a large scan is pending.
        let events = self.action_events(&action);
        Ok(HandledRequest {
            response: Some(ResponseV1 {
                protocol_version: PROTOCOL_VERSION,
                kind: "response".to_string(),
                sidecar_instance_id: request.sidecar_instance_id,
                request_id: request.request_id,
                ok: true,
                result: Some(action.result),
                error: None,
            }),
            events,
        })
    }

    fn handle_file_save(
        &mut self,
        request: &RequestV1,
    ) -> Result<Result<project::ProjectAction, ProjectFailure>, SidecarError> {
        let object = request
            .params
            .as_object()
            .ok_or_else(|| invalid_params("file.save params must be an object".to_string()))?;
        let keys = object.keys().map(String::as_str).collect::<BTreeSet<_>>();
        if keys
            == BTreeSet::from([
                "projectId",
                "path",
                "expectedVersion",
                "totalBytes",
                "encoding",
            ])
        {
            return Ok(self.projects.begin_save(
                &self.storage,
                param_string(object, "projectId").map_err(invalid_params)?,
                param_string(object, "path").map_err(invalid_params)?,
                param_string(object, "expectedVersion").map_err(invalid_params)?,
                param_u64(object, "totalBytes").map_err(invalid_params)?,
                param_string(object, "encoding").map_err(invalid_params)?,
            ));
        }
        if keys == BTreeSet::from(["saveId", "seq", "text"]) {
            return Ok(self.projects.append_save_chunk(
                param_string(object, "saveId").map_err(invalid_params)?,
                param_u64(object, "seq").map_err(invalid_params)?,
                param_string(object, "text").map_err(invalid_params)?,
            ));
        }
        if keys == BTreeSet::from(["saveId", "expectedVersion", "lastSeq", "totalBytes"]) {
            return Ok(self.projects.commit_save(
                &mut self.storage,
                param_string(object, "saveId").map_err(invalid_params)?,
                param_string(object, "expectedVersion").map_err(invalid_params)?,
                param_u64(object, "lastSeq").map_err(invalid_params)?,
                param_u64(object, "totalBytes").map_err(invalid_params)?,
                &request.request_id,
            ));
        }
        Err(invalid_params(
            "file.save params do not match begin, chunk, or commit".to_string(),
        ))
    }

    fn handle_workspace_file_save(
        &mut self,
        request: &RequestV1,
    ) -> Result<Result<project::ProjectAction, ProjectFailure>, SidecarError> {
        let object = request.params.as_object().ok_or_else(|| {
            invalid_params("workspace.file.save params must be an object".to_string())
        })?;
        let address = workspace_address(object).map_err(invalid_params)?;
        let keys = object.keys().map(String::as_str).collect::<BTreeSet<_>>();
        let reference = ["chatId", "projectId", "worktreeId", "workspaceIdentity"];
        if keys
            == reference
                .into_iter()
                .chain(["path", "expectedVersion", "totalBytes", "encoding"])
                .collect()
        {
            return Ok(self
                .projects
                .workspace_begin_save(
                    &mut self.storage,
                    &address,
                    param_string(object, "path").map_err(invalid_params)?,
                    param_string(object, "expectedVersion").map_err(invalid_params)?,
                    param_u64(object, "totalBytes").map_err(invalid_params)?,
                    param_string(object, "encoding").map_err(invalid_params)?,
                )
                .map(|action| addressed_action(action, &address)));
        }
        if keys
            == reference
                .into_iter()
                .chain(["saveId", "seq", "text"])
                .collect()
        {
            return Ok(self
                .projects
                .workspace_append_save_chunk(
                    &self.storage,
                    &address,
                    param_string(object, "saveId").map_err(invalid_params)?,
                    param_u64(object, "seq").map_err(invalid_params)?,
                    param_string(object, "text").map_err(invalid_params)?,
                )
                .map(|action| addressed_action(action, &address)));
        }
        if keys
            == reference
                .into_iter()
                .chain(["saveId", "expectedVersion", "lastSeq", "totalBytes"])
                .collect()
        {
            return Ok(self
                .projects
                .workspace_commit_save(
                    &mut self.storage,
                    &address,
                    param_string(object, "saveId").map_err(invalid_params)?,
                    param_string(object, "expectedVersion").map_err(invalid_params)?,
                    param_u64(object, "lastSeq").map_err(invalid_params)?,
                    param_u64(object, "totalBytes").map_err(invalid_params)?,
                    &request.request_id,
                )
                .map(|action| addressed_action(action, &address)));
        }
        Err(invalid_params(
            "workspace.file.save params do not match begin, chunk, or commit".to_string(),
        ))
    }

    fn handle_g5_request(&mut self, request: RequestV1) -> Result<HandledRequest, SidecarError> {
        let result = (|| -> Result<chat::G5Action, ProjectFailure> {
            let action = match request.method.as_str() {
                "project.getRoleSettings" => {
                    let params = require_exact_params(&request.params, &["projectId"])
                        .map_err(ProjectFailure::manifest)?;
                    chat::G5Action {
                        result: self.g5.default_role_settings(
                            &mut self.storage,
                            &self.projects,
                            param_string(params, "projectId").map_err(ProjectFailure::manifest)?,
                            &request.request_id,
                        )?,
                        ..chat::G5Action::default()
                    }
                }
                "project.updateRoleSettings" => {
                    let keys: &[&str] = if request.params.get("roleDefinitions").is_some() {
                        &["projectId", "expectedRevision", "roles", "roleDefinitions"]
                    } else {
                        &["projectId", "expectedRevision", "roles"]
                    };
                    let params = require_exact_params(&request.params, keys)
                        .map_err(ProjectFailure::manifest)?;
                    chat::G5Action {
                        result: self.g5.update_role_settings(
                            &mut self.storage,
                            param_string(params, "projectId").map_err(ProjectFailure::manifest)?,
                            param_u64(params, "expectedRevision")
                                .map_err(ProjectFailure::manifest)?,
                            params.get("roles").cloned().unwrap_or(Value::Null),
                            params.get("roleDefinitions").cloned(),
                            &request.request_id,
                        )?,
                        ..chat::G5Action::default()
                    }
                }
                "workspace.prepareChat" => {
                    let keys: &[&str] = if request.params.get("applicationBaseline").is_some() { &["projectId", "applicationBaseline"] } else { &["projectId"] };
                    let params = require_exact_params(&request.params, keys)
                        .map_err(ProjectFailure::manifest)?;
                    let baseline = match params.get("applicationBaseline") {
                        Some(value) => value.as_bool().ok_or_else(|| ProjectFailure::manifest("applicationBaseline must be boolean"))?,
                        None => false,
                    };
                    self.g5.prepare_chat_workspace_with_baseline(
                        &mut self.storage,
                        &mut self.projects,
                        param_string(params, "projectId").map_err(ProjectFailure::manifest)?,
                        &request.request_id,
                        baseline,
                    )?
                }
                "workspace.abandonPrepared" => {
                    let params = require_exact_params(
                        &request.params,
                        &[
                            "preparationId",
                            "projectId",
                            "worktreeId",
                            "workspaceIdentity",
                        ],
                    )
                    .map_err(ProjectFailure::manifest)?;
                    self.g5.abandon_prepared_workspace(
                        &mut self.storage,
                        &mut self.projects,
                        param_string(params, "preparationId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "projectId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "worktreeId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "workspaceIdentity")
                            .map_err(ProjectFailure::manifest)?,
                        &request.request_id,
                    )?
                }
                "chat.create" => {
                    let params = require_exact_params(
                        &request.params,
                        &[
                            "preparationId",
                            "projectId",
                            "worktreeId",
                            "workspaceIdentity",
                            "goal",
                            "expectedSettingsRevision",
                        ],
                    )
                    .map_err(ProjectFailure::manifest)?;
                    self.g5.create_chat(
                        &mut self.storage,
                        &self.projects,
                        param_string(params, "preparationId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "projectId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "worktreeId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "workspaceIdentity")
                            .map_err(ProjectFailure::manifest)?,
                        param_string(params, "goal").map_err(ProjectFailure::manifest)?,
                        param_u64(params, "expectedSettingsRevision")
                            .map_err(ProjectFailure::manifest)?,
                        &request.request_id,
                    )?
                }
                "chat.appendMessage" => self.g5.append_user_message(
                    &mut self.storage,
                    &self.projects,
                    &request.params,
                )?,
                "chat.list" => {
                    let params =
                        require_exact_params(&request.params, &["projectId", "cursor", "limit"])
                            .map_err(ProjectFailure::manifest)?;
                    chat::G5Action {
                        result: self.g5.list_chats(
                            &self.storage,
                            param_string(params, "projectId").map_err(ProjectFailure::manifest)?,
                            param_nullable_string(params, "cursor")
                                .map_err(ProjectFailure::manifest)?,
                            param_u64(params, "limit").map_err(ProjectFailure::manifest)?,
                        )?,
                        ..chat::G5Action::default()
                    }
                }
                "chat.get" => {
                    let params = require_exact_params(
                        &request.params,
                        &["chatId", "afterEventSequence", "cursor", "limit"],
                    )
                    .map_err(ProjectFailure::manifest)?;
                    chat::G5Action {
                        result: self.g5.get_chat(
                            &self.storage,
                            param_string(params, "chatId").map_err(ProjectFailure::manifest)?,
                            param_u64(params, "afterEventSequence")
                                .map_err(ProjectFailure::manifest)?,
                            param_nullable_string(params, "cursor")
                                .map_err(ProjectFailure::manifest)?,
                            param_u64(params, "limit").map_err(ProjectFailure::manifest)?,
                            self.agent_runtime.advertises_g5a(),
                        )?,
                        ..chat::G5Action::default()
                    }
                }
                "run.startFixture" => {
                    let params =
                        require_exact_params(&request.params, &["chatId", "roleId", "scenario"])
                            .map_err(ProjectFailure::manifest)?;
                    self.g5.start_fixture(
                        &mut self.storage,
                        &mut self.projects,
                        param_string(params, "chatId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "roleId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "scenario").map_err(ProjectFailure::manifest)?,
                        &request.request_id,
                    )?
                }
                "run.cancel" => {
                    let params = require_exact_params(&request.params, &["chatId", "runId"])
                        .map_err(ProjectFailure::manifest)?;
                    self.g5.cancel_run(
                        &mut self.storage,
                        &mut self.projects,
                        param_string(params, "chatId").map_err(ProjectFailure::manifest)?,
                        param_string(params, "runId").map_err(ProjectFailure::manifest)?,
                    )?
                }
                "recovery.list" => {
                    let params = require_exact_params(&request.params, &["cursor", "limit"])
                        .map_err(ProjectFailure::manifest)?;
                    chat::G5Action {
                        result: self.g5.list_recoveries(
                            &self.storage,
                            param_nullable_string(params, "cursor")
                                .map_err(ProjectFailure::manifest)?,
                            param_u64(params, "limit").map_err(ProjectFailure::manifest)?,
                        )?,
                        ..chat::G5Action::default()
                    }
                }
                "recovery.inspect" => {
                    let params = require_exact_params(&request.params, &["recoveryId"])
                        .map_err(ProjectFailure::manifest)?;
                    chat::G5Action {
                        result: self.g5.inspect_recovery(
                            &self.storage,
                            param_string(params, "recoveryId").map_err(ProjectFailure::manifest)?,
                        )?,
                        ..chat::G5Action::default()
                    }
                }
                "recovery.markResolved" => {
                    let params = require_exact_params(
                        &request.params,
                        &["recoveryId", "expectedRevision", "resolution"],
                    )
                    .map_err(ProjectFailure::manifest)?;
                    chat::G5Action {
                        result: self.g5.mark_recovery_resolved(
                            &mut self.storage,
                            &mut self.projects,
                            param_string(params, "recoveryId").map_err(ProjectFailure::manifest)?,
                            param_u64(params, "expectedRevision")
                                .map_err(ProjectFailure::manifest)?,
                            param_string(params, "resolution").map_err(ProjectFailure::manifest)?,
                            &request.request_id,
                        )?,
                        ..chat::G5Action::default()
                    }
                }
                _ => unreachable!("G5 dispatcher called for non-G5 method"),
            };
            Ok(action)
        })();
        let action = match result {
            Ok(action) => action,
            Err(failure) => {
                return Ok(HandledRequest::response(project_error_response(
                    &request, &failure,
                )))
            }
        };
        Ok(HandledRequest {
            response: Some(ResponseV1 {
                protocol_version: PROTOCOL_VERSION,
                kind: "response".to_string(),
                sidecar_instance_id: request.sidecar_instance_id,
                request_id: request.request_id,
                ok: true,
                result: Some(action.result),
                error: None,
            }),
            events: self.g5_events(action.events),
        })
    }

    #[cfg(target_os = "macos")]
    fn installation_conflicts(&mut self, request: &RequestV1) -> bool {
        if request.method == "provider.install"
            && matches!(request.params["action"].as_str(), Some("prepare" | "start" | "recover"))
        {
            return self.login.blocks_installation(&self.storage)
                || self.claude_login.blocks_installation(&self.storage)
                || !self.agent_runtime.owned_run_ids().is_empty()
                // A team between steps, waiting its turn or a busy provider,
                // starts a run on its own later (PR #20 review B1).
                || !self.workflow_chats.is_empty()
                || !self.pending_agent_starts.is_empty()
                || !self.pending_agent_capabilities.is_empty()
                || !self.pending_agent_cancels.is_empty();
        }
        let launching = matches!(request.method.as_str(),
            "agent.getCapabilities" | "agent.getModelChoices" | "run.startAgent")
            || (request.method == "provider.login"
                && matches!(request.params["action"].as_str(), Some("diagnose" | "start" | "check" | "recover")));
        launching && self.install.blocks_provider_launch(&self.storage)
    }

    /// The provider must be connected in Settings and its CLI found.
    /// `Ok(true)`: a capability query whose CLI is missing — it is answered
    /// with a "not installed" capability (`canStart: false`) instead of an
    /// error. Starts and model lists still refuse (`cli_gate`).
    fn require_provider_connection(&self, request: &RequestV1) -> Result<bool, SidecarError> {
        if !self.agent_runtime.uses_native_providers() || !matches!(request.method.as_str(), "run.startAgent" | "agent.getCapabilities" | "agent.getModelChoices") { return Ok(false); }
        let runtime = if request.method == "run.startAgent" {
            let chat = self.storage.projection_record("chat", request.params["chatId"].as_str().unwrap_or_default())?.ok_or_else(|| SidecarError::new("invalidParams","missing chat"))?;
            chat["record"]["roleSnapshots"].as_array().and_then(|roles| roles.iter().find(|r|r["roleId"] == request.params["roleId"])).and_then(|r| r["runtime"].as_str()).unwrap_or_default().to_owned()
        } else { request.params["runtime"].as_str().unwrap_or_default().to_owned() };
        let connections = self.projects.provider_connections().map_err(|_| SidecarError::new("providerDisconnected","connection settings unavailable"))?;
        if connections[&runtime] != true { return Err(SidecarError::new("providerDisconnected","connect the provider in settings before using it")); }
        // Orca-style stage 1: the person's own CLI must be found (login PATH
        // or the path pinned in Settings). Being signed in is checked by the
        // start's own preflight (`claude auth status`, Codex `account/read`).
        #[cfg(all(unix, not(test)))]
        if let Some(cli) = cli_locator::Cli::from_runtime(&runtime) {
            return cli_gate(&request.method, cli_locator::locate(cli).map(drop));
        }
        Ok(false)
    }

    /// The provider a start request's role runs on, from its task's team.
    fn start_runtime(&self, request: &RequestV1) -> Option<String> {
        let chat = self.storage.projection_record("chat", request.params["chatId"].as_str()?).ok()??;
        chat["record"]["roleSnapshots"].as_array()?.iter().find(|role| role["roleId"] == request.params["roleId"])?["runtime"].as_str().map(str::to_owned)
    }

    /// Runs of a provider started, starting or settling now.
    pub(crate) fn live_runs_of(&self, runtime: &str) -> usize {
        self.agent_runtime.live_runs_of(runtime) + self.pending_agent_starts.values().filter(|start| start.runtime == runtime).count()
    }

    /// A start beyond the provider's limit waits its turn (ADE multi-project P3′).
    pub(crate) fn run_capacity_full(&self, runtime: &str) -> bool {
        self.live_runs_of(runtime) >= self.projects.run_limit(runtime)
    }

    /// Whether a start of this task must wait: no slot is free, or another
    /// task waits for this provider from earlier (PR #20 review I2).
    pub(crate) fn must_wait_turn(&self, chat: &str, runtime: &str) -> bool {
        self.run_capacity_full(runtime) || self.ahead_in_line(chat, runtime)
    }

    /// Another task waits for this provider from before this one (or at all,
    /// when this one is not in line).
    pub(crate) fn ahead_in_line(&self, chat: &str, runtime: &str) -> bool {
        let own = self.workflow_waiting.get(chat).map(|(turn, _)| *turn);
        self.workflow_waiting.iter().any(|(other, (turn, waits_for))| other != chat
            && waits_for == runtime && own.is_none_or(|own| *turn < own))
    }

    /// Puts a task in line for a provider; true the first time (to tell it once).
    pub(crate) fn wait_turn(&mut self, chat: &str, runtime: &str) -> bool {
        if self.workflow_waiting.contains_key(chat) { return false; }
        self.workflow_turn += 1;
        self.workflow_waiting.insert(chat.to_owned(), (self.workflow_turn, runtime.to_owned()));
        true
    }

    fn handle_agent_request_inner(&mut self, request: RequestV1) -> Result<HandledRequest, SidecarError> {
        use elsecrew_protocol::agent_adapter_v1::AgentRunStartRequestV1;
        if let Some(held) = self.preview_build_refusal(&request) {
            return Ok(held);
        }
        let cli_missing = self.require_provider_connection(&request)?;
        // The team loop sends its checks and starts here directly, past the
        // outer admission: an installation in progress holds them as well
        // (PR #20 review B1).
        #[cfg(target_os = "macos")]
        if matches!(request.method.as_str(), "agent.getCapabilities" | "agent.getModelChoices" | "run.startAgent")
            && self.install.blocks_provider_launch(&self.storage)
        {
            return Ok(HandledRequest::response(error_response(&request, "providerBusy", "requestBlocked",
                "installation and provider work cannot overlap; check status or request cancellation")));
        }
        if cli_missing {
            // Only `agent.getCapabilities` gets here (`cli_gate`).
            let input: elsecrew_protocol::agent_adapter_v1::AgentCapabilitiesRequestV1 =
                serde_json::from_value(request.params.clone())
                    .map_err(|_| SidecarError::new("invalidParams", "invalid discovery request"))?;
            return Ok(HandledRequest::response(
                match self.agent_runtime.not_installed_capability(&self.storage, &input) {
                    Ok(capability) => success_response(&request, capability),
                    Err(failure) => project_error_response(&request, &failure),
                },
            ));
        }
        if request.method == "run.startAgent" {
            if let Some(runtime) = self.start_runtime(&request) {
                let chat = request.params["chatId"].as_str().unwrap_or_default().to_owned();
                if self.must_wait_turn(&chat, &runtime) {
                    return Ok(HandledRequest::response(error_response(&request, "providerCapacity", "requestBlocked",
                        "as many runs of this provider as allowed are working; this one waits its turn")));
                }
            }
        }
        if request.method == "agent.getModelChoices" {
            if !self.agent_runtime.uses_native_providers() || !matches!(request.params["runtime"].as_str(), Some("codex" | "claude-code")) {
                return Err(SidecarError::new("agentDiscoveryRejected", "model choices require a native provider context"));
            }
            #[cfg(target_os = "macos")]
            return self.defer_agent_capabilities(request);
        }
        #[cfg(target_os = "macos")]
        if self.agent_runtime.uses_native_providers() {
            if request.method == "run.startAgent" {
                #[cfg(target_os = "macos")]
                return self.defer_agent_start(request);
            }
            if request.method == "agent.getCapabilities" {
                use elsecrew_protocol::agent_adapter_v1::{
                    validate_agent_adapter_payload_v1, AgentCapabilitiesRequestV1,
                };
                validate_agent_adapter_payload_v1("capabilitiesRequest", &request.params)
                    .map_err(|_| SidecarError::new("invalidParams", "invalid discovery request"))?;
                let input: AgentCapabilitiesRequestV1 = serde_json::from_value(request.params.clone())
                    .map_err(|_| SidecarError::new("invalidParams", "invalid discovery request"))?;
                if matches!(input.runtime.as_str(), "codex" | "claude-code") && input.chat_id.is_some() {
                    #[cfg(target_os = "macos")]
                    return self.defer_agent_capabilities(request);
                }
                // Unsupported/unscoped queries keep a blocked capability,
                // never a fixture-derived start permission.
            }
        }
        if request.method == "run.cancelAgent" {
            let queued = (|| -> Result<agent_runtime::RunIdentity, ProjectFailure> {
                let params = require_exact_params(
                    &request.params,
                    &[
                        "chatId",
                        "taskId",
                        "projectId",
                        "worktreeId",
                        "workspaceIdentity",
                        "runId",
                    ],
                )
                .map_err(ProjectFailure::manifest)?;
                let field = |key| {
                    param_string(params, key)
                        .map(str::to_owned)
                        .map_err(ProjectFailure::manifest)
                };
                let identity = agent_runtime::RunIdentity {
                    chat_id: field("chatId")?,
                    task_id: field("taskId")?,
                    project_id: field("projectId")?,
                    worktree_id: field("worktreeId")?,
                    workspace_identity: field("workspaceIdentity")?,
                    run_id: field("runId")?,
                };
                if self.pending_agent_cancels.contains_key(&identity.run_id) {
                    return Err(ProjectFailure::manifest(
                        "agent cancellation is already pending",
                    ));
                }
                self.agent_runtime.request_cancel(&identity)?;
                orchestration::stop(&mut self.storage, &identity.chat_id, &identity.run_id).map_err(|e| ProjectFailure::manifest(e.detail))?;
                self.workflow_chats.remove(&identity.chat_id);
                self.workflow_waiting.remove(&identity.chat_id);
                self.workflow_queued_roots.remove(&identity.chat_id);
                Ok(identity)
            })();
            return match queued {
                Ok(identity) => {
                    self.pending_agent_cancels
                        .insert(identity.run_id.clone(), (request, identity));
                    Ok(HandledRequest {
                        response: None,
                        events: Vec::new(),
                    })
                }
                Err(failure) => Ok(HandledRequest::response(project_error_response(
                    &request, &failure,
                ))),
            };
        }
        let result =
            (|| -> Result<chat::G5Action, ProjectFailure> {
                match request.method.as_str() {
                    "agent.getCapabilities" => {
                        elsecrew_protocol::agent_adapter_v1::validate_agent_adapter_payload_v1(
                            "capabilitiesRequest", &request.params,
                        ).map_err(|error| ProjectFailure::manifest(error.to_string()))?;
                        let input: elsecrew_protocol::agent_adapter_v1::AgentCapabilitiesRequestV1 =
                            serde_json::from_value(request.params.clone())
                                .map_err(|error| ProjectFailure::manifest(error.to_string()))?;
                        Ok(chat::G5Action {
                            result: self.agent_runtime.get_context_capabilities(
                                &self.storage, &self.projects, &input,
                            )?,
                            ..chat::G5Action::default()
                        })
                    }
                    "agent.outputHead" => Ok(chat::G5Action {
                        result: agent_runtime::read_output_head(&self.storage, &request.params)?,
                        ..chat::G5Action::default()
                    }),
                    "agent.outputPage" => Ok(chat::G5Action {
                        result: agent_runtime::read_output_page(&mut self.storage, &request.params)?,
                        ..chat::G5Action::default()
                    }),
                    "run.startAgent" => {
                        let parsed: AgentRunStartRequestV1 =
                            serde_json::from_value(request.params.clone()).map_err(|error| {
                                ProjectFailure::manifest(format!(
                                    "invalid agent start request: {error}"
                                ))
                            })?;
                        self.agent_runtime.start_agent(
                            &mut self.storage,
                            &mut self.projects,
                            parsed,
                            &request.request_id,
                        )
                    }
                    "recovery.inspectAgent" => Ok(chat::G5Action {
                        result: self
                            .agent_runtime
                            .inspect_recovery(&self.storage, &request.params)?,
                        ..chat::G5Action::default()
                    }),
                    "recovery.resolveAgent" => Ok(chat::G5Action {
                        result: self.agent_runtime.resolve_recovery(
                            &mut self.storage,
                            &mut self.projects,
                            &request.params,
                            &request.request_id,
                        )?,
                        ..chat::G5Action::default()
                    }),
                    _ => unreachable!("agent dispatcher called for non-agent method"),
                }
            })();
        let action = match result {
            Ok(action) => action,
            Err(failure) => {
                return Ok(HandledRequest::response(project_error_response(
                    &request, &failure,
                )))
            }
        };
        // Settling a stopped run is what a provider sign-in hold bound to it
        // was waiting for: release it now instead of on a later manual check.
        if request.method == "recovery.resolveAgent" && action.result["outcome"] == "resolvedAbandoned" {
            self.release_settled_fences();
        }
        Ok(HandledRequest {
            response: Some(ResponseV1 {
                protocol_version: PROTOCOL_VERSION,
                kind: "response".into(),
                sidecar_instance_id: request.sidecar_instance_id,
                request_id: request.request_id,
                ok: true,
                result: Some(action.result),
                error: None,
            }),
            events: self.g5_events(action.events),
        })
    }

    fn action_events(&self, action: &project::ProjectAction) -> Vec<EventV1> {
        let mut events = Vec::new();
        let workspace = action.result.as_object().and_then(|result| {
            Some((
                result.get("chatId")?.as_str()?.to_string(),
                result.get("projectId")?.as_str()?.to_string(),
                result.get("worktreeId")?.as_str()?.to_string(),
                result.get("workspaceIdentity")?.as_str()?.to_string(),
            ))
        });
        for stream in &action.streams {
            for (index, text) in stream.chunks.iter().enumerate() {
                events.push(EventV1 {
                    protocol_version: PROTOCOL_VERSION,
                    kind: "event".to_string(),
                    sidecar_instance_id: self.ready.sidecar_instance_id.clone(),
                    stream_id: stream.stream_id.clone(),
                    seq: (index + 1) as u64,
                    event: if workspace.is_some() {
                        "workspace.blob.chunk".to_string()
                    } else {
                        "blob.chunk".to_string()
                    },
                    chat_id: None,
                    task_id: None,
                    run_id: None,
                    payload: match &workspace {
                        Some((chat_id, project_id, worktree_id, workspace_identity)) => {
                            serde_json::json!({
                                "chatId":chat_id,"projectId":project_id,"worktreeId":worktree_id,
                                "workspaceIdentity":workspace_identity,"text":text,
                            })
                        }
                        None => serde_json::json!({"text":text}),
                    },
                });
            }
        }
        for emission in &action.watch_events {
            events.push(EventV1 {
                protocol_version: PROTOCOL_VERSION,
                kind: "event".to_string(),
                sidecar_instance_id: self.ready.sidecar_instance_id.clone(),
                stream_id: emission.stream_id.clone(),
                seq: emission.seq,
                event: if emission.payload.get("chatId").is_some() {
                    "workspace.changed".to_string()
                } else {
                    emission.event.to_string()
                },
                chat_id: None,
                task_id: None,
                run_id: None,
                payload: emission.payload.clone(),
            });
        }
        events
    }

    fn poll_watch_events(&mut self) -> Vec<EventV1> {
        let action = project::ProjectAction {
            result: Value::Null,
            streams: Vec::new(),
            watch_events: self.projects.poll_watchers(&self.storage),
        };
        self.action_events(&action)
    }

    /// Native mode dispatches scoped requests here. Keep the request
    /// until its owned worker has completed, including failed-query cleanup.
    #[cfg(target_os = "macos")]
    fn defer_agent_capabilities(
        &mut self,
        request: RequestV1,
    ) -> Result<HandledRequest, SidecarError> {
        if !matches!(request.method.as_str(), "agent.getCapabilities" | "agent.getModelChoices")
            || self.pending_agent_starts.contains_key(&request.request_id)
            || self
                .pending_agent_capabilities
                .contains_key(&request.request_id)
        {
            return Err(SidecarError::new(
                "invalidParams",
                "duplicate or invalid discovery request",
            ));
        }
        let input: elsecrew_protocol::agent_adapter_v1::AgentCapabilitiesRequestV1 = serde_json::from_value(request.params.clone())
            .map_err(|_| SidecarError::new("invalidParams", "invalid scoped discovery request"))?;
        let discovery = if request.method == "agent.getModelChoices" && input.chat_id.is_none() && input.role_id.is_none() {
            self.agent_runtime.begin_model_catalog(&self.storage, &request.request_id, &input.runtime)
        } else if input.runtime == "claude-code" {
            self.agent_runtime.begin_claude_discovery(&self.storage, &self.projects, &request.request_id, &input)
        } else { self.agent_runtime.begin_scoped_discovery(
            &self.storage,
            &self.projects,
            &input,
            &request.request_id,
        ) };
        // Admission rejection belongs to this query, not the stdio service.
        // Keep cleanup ownership inside the discovery manager and do not queue
        // a request whose discovery did not start.
        if let Err(error) = discovery {
            return Ok(HandledRequest::response(error_response(
                &request, error.kind(), "requestBlocked", error.detail(),
            )));
        }
        self.pending_agent_capabilities
            .insert(request.request_id.clone(), request);
        Ok(HandledRequest {
            response: None,
            events: Vec::new(),
        })
    }

    #[cfg(target_os = "macos")]
    fn defer_agent_start(&mut self, request: RequestV1) -> Result<HandledRequest, SidecarError> {
        if request.method != "run.startAgent"
            || self.pending_agent_starts.contains_key(&request.request_id)
            || self.pending_agent_capabilities.contains_key(&request.request_id)
        {
            return Err(SidecarError::new("invalidParams", "duplicate or invalid start request"));
        }
        let input: elsecrew_protocol::agent_adapter_v1::AgentRunStartRequestV1 = serde_json::from_value(request.params.clone())
            .map_err(|_| SidecarError::new("invalidParams", "invalid start request"))?;
        let runtime = self.agent_runtime.begin_scoped_start(&self.storage, &self.projects, &input, &request.request_id)?;
        self.start_arrivals += 1;
        self.pending_agent_starts.insert(request.request_id.clone(), PendingAgentStart {
            runtime, request, input, reservation: None, process: None, result: None,
            stage: agent_start::StartStage::Discovering, arrival: self.start_arrivals, rediscoveries: 0,
        });
        Ok(HandledRequest { response: None, events: Vec::new() })
    }

    fn poll_runtime_events(&mut self) -> Result<(Vec<ResponseV1>, Vec<EventV1>), SidecarError> {
        if let Some(error) = self.deferred_runtime_error.take() {
            return Err(error);
        }
        let mut events = self.g5.poll_runs(&mut self.storage, &mut self.projects);
        self.projects.poll_application(&mut self.storage);
        // A cleanup error in another owner must not starve completed requests.
        let runtime_error = match self.agent_runtime.poll(&mut self.storage, &mut self.projects) {
            Ok(next) => { events.extend(next); None },
            Err(error) => Some(error),
        };
        let mut responses = Vec::new();
        #[cfg(target_os = "macos")]
        {
        self.advance_agent_starts(&mut responses, &mut events);
        let ids: Vec<_> = self.pending_agent_capabilities.keys().cloned().collect();
        for id in ids {
            if self.pending_agent_capabilities[&id].method == "agent.getModelChoices" {
                let runtime = self.pending_agent_capabilities[&id].params["runtime"].clone();
                if self.pending_agent_capabilities[&id].params.get("chatId").is_none() {
                    let Some(result) = self.agent_runtime.take_model_catalog(&id) else { continue; };
                    let request = self.pending_agent_capabilities.remove(&id).unwrap();
                    responses.push(match result {
                        Ok((choices, usage)) => success_response(&request, serde_json::json!({
                            "schemaVersion":1, "runtime":runtime, "scope":null, "usage":usage,
                            "models":choices.into_iter().map(|choice| model_choice_json(choice)).collect::<Vec<_>>()
                        })),
                        Err(error) => error_response(&request, error.kind(), "requestBlocked", error.detail()),
                    });
                    continue;
                }
                let result = if runtime == "claude-code" {
                    self.agent_runtime.take_claude_discovery(&self.storage, &self.projects, &id)
                        .map(|result| result.map(|evidence| (evidence.scope, evidence.evidence.observation.display_models)))
                } else {
                    self.agent_runtime.take_scoped_model_choices(&self.storage, &self.projects, &id)
                };
                let Some(result) = result else { continue; };
                let request = self.pending_agent_capabilities.remove(&id).unwrap();
                responses.push(match result {
                    Ok((scope, choices)) => success_response(&request, serde_json::json!({
                        "schemaVersion":1, "runtime":runtime, "scope":scope,
                        "models":choices.into_iter().map(|choice| model_choice_json(choice)).collect::<Vec<_>>()
                    })),
                    Err(error) => error_response(&request, error.kind(), "requestBlocked", error.detail()),
                });
                continue;
            }
            let result = if self.pending_agent_capabilities[&id].params["runtime"] == "claude-code" {
                self.agent_runtime
                    .take_claude_discovery(&self.storage, &self.projects, &id)
                    .map(|result| result.and_then(|evidence| evidence.capability()))
            } else {
                self.agent_runtime
                    .take_scoped_discovery(&self.storage, &self.projects, &id)
                    .map(|result| result.and_then(|evidence| evidence.capability()))
            };
            let Some(result) = result else {
                continue;
            };
            let request = self.pending_agent_capabilities.remove(&id).unwrap();
            let result = result
                .and_then(|snapshot| {
                    serde_json::to_value(snapshot).map_err(|_| {
                        SidecarError::new("agentDiscoveryRejected", "invalid discovery response")
                    })
                });
            responses.push(match result {
                Ok(value) => success_response(&request, value),
                Err(error) => {
                    error_response(&request, error.kind(), "requestBlocked", error.detail())
                }
            });
        }
        }
        let ids: Vec<_> = self.pending_agent_cancels.keys().cloned().collect();
        for run_id in ids {
            let (request, identity) = &self.pending_agent_cancels[&run_id];
            let response = match self.agent_runtime.cancel_result(&self.storage, identity) {
                Ok(None) => continue,
                Ok(Some(result)) => success_response(request, result),
                Err(failure) => project_error_response(request, &failure),
            };
            self.pending_agent_cancels.remove(&run_id);
            responses.push(response);
        }
        self.poll_workflows(&mut responses, &mut events)?;
        self.finish_runtime_poll(responses, events, runtime_error)
    }

    fn finish_runtime_poll(&mut self, responses: Vec<ResponseV1>, events: Vec<chat::G5Event>, runtime_error: Option<SidecarError>) -> Result<(Vec<ResponseV1>, Vec<EventV1>), SidecarError> {
        if responses.is_empty() && events.is_empty() && self.workflow_outbound.is_empty() {
            if let Some(error) = runtime_error { return Err(error); }
        } else {
            self.deferred_runtime_error = runtime_error;
        }
        let mut outward_events = std::mem::take(&mut self.workflow_announcements);
        outward_events.extend(self.g5_events(events));
        outward_events.append(&mut self.workflow_outbound);
        Ok((responses, outward_events))
    }

    fn maintenance_tick(
        &mut self,
    ) -> Result<storage_lifetime::scheduler::MaintenanceTickResult, SidecarError> {
        if self.prepared_to_quit {
            self.background_check.stop();
            return Ok(storage_lifetime::scheduler::MaintenanceTickResult::NoWork);
        }
        if self.maintenance_poisoned {
            return Err(maintenance_poisoned_error());
        }
        let idle = self.agent_runtime.owned_run_ids().is_empty()
            && self.workflow_chats.is_empty()
            && self.pending_agent_starts.is_empty()
            && self.pending_agent_capabilities.is_empty();
        self.background_check.tick(&self.storage, idle);
        match self.maintenance_scheduler.tick(&mut self.storage) {
            Ok(result) => Ok(result),
            Err(error) => {
                self.maintenance_poisoned = true;
                Err(error)
            }
        }
    }

    fn g5_events(&self, events: Vec<chat::G5Event>) -> Vec<EventV1> {
        events
            .into_iter()
            .map(|event| EventV1 {
                protocol_version: PROTOCOL_VERSION,
                kind: "event".to_string(),
                sidecar_instance_id: self.ready.sidecar_instance_id.clone(),
                stream_id: event.stream_id,
                seq: event.seq,
                event: event.event.to_string(),
                chat_id: event.chat_id,
                task_id: event.task_id,
                run_id: event.run_id,
                payload: event.payload,
            })
            .collect()
    }
}

fn maintenance_poisoned_error() -> SidecarError {
    SidecarError::new(
        "storageMaintenancePoisoned",
        "storage maintenance is poisoned and durable mutation or agent execution is blocked",
    )
}

fn admission_not_cancelled(cancellation: &AtomicBool) -> Result<(), SidecarError> {
    if cancellation.load(Ordering::Acquire) {
        return Err(SidecarError::new(
            "storageAdmissionCancelled",
            "storage admission was cancelled before startup registration",
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn g4_platform_gate() -> Result<(), SidecarError> {
    Err(SidecarError::new(
        "unsupportedPlatform",
        "G4 project safety is gated to macOS/Unix until Windows handle-bound Git creation, directory durability, replace, and watcher behavior are verified",
    ))
}

#[cfg(target_os = "macos")]
fn g4_platform_gate() -> Result<(), SidecarError> {
    Ok(())
}

struct HandledRequest {
    response: Option<ResponseV1>,
    events: Vec<EventV1>,
}

impl HandledRequest {
    fn response(response: ResponseV1) -> Self {
        Self {
            response: Some(response),
            events: Vec::new(),
        }
    }
}

fn require_exact_params<'a>(
    value: &'a Value,
    expected: &[&str],
) -> Result<&'a Map<String, Value>, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "params must be an object".to_string())?;
    let actual = object.keys().map(String::as_str).collect::<BTreeSet<_>>();
    let expected = expected.iter().copied().collect::<BTreeSet<_>>();
    if actual != expected {
        return Err("params contain missing or unknown fields".to_string());
    }
    Ok(object)
}

fn workspace_address(object: &Map<String, Value>) -> Result<WorkspaceAddress, String> {
    Ok(WorkspaceAddress {
        chat_id: param_string(object, "chatId")?.to_string(),
        project_id: param_string(object, "projectId")?.to_string(),
        worktree_id: param_string(object, "worktreeId")?.to_string(),
        workspace_identity: param_string(object, "workspaceIdentity")?.to_string(),
    })
}

fn addressed_action(
    mut action: project::ProjectAction,
    address: &WorkspaceAddress,
) -> project::ProjectAction {
    if let Some(result) = action.result.as_object_mut() {
        result.insert("chatId".to_string(), Value::String(address.chat_id.clone()));
        result.insert(
            "projectId".to_string(),
            Value::String(address.project_id.clone()),
        );
        result.insert(
            "worktreeId".to_string(),
            Value::String(address.worktree_id.clone()),
        );
        result.insert(
            "workspaceIdentity".to_string(),
            Value::String(address.workspace_identity.clone()),
        );
    }
    action
}

fn param_string<'a>(object: &'a Map<String, Value>, name: &str) -> Result<&'a str, String> {
    object
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} must be a non-empty string"))
}

fn param_string_allow_empty<'a>(
    object: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a str, String> {
    object
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name} must be a string"))
}

fn param_nullable_string<'a>(
    object: &'a Map<String, Value>,
    name: &str,
) -> Result<Option<&'a str>, String> {
    match object.get(name) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => Ok(Some(value)),
        _ => Err(format!("{name} must be a non-empty string or null")),
    }
}

fn param_u64(object: &Map<String, Value>, name: &str) -> Result<u64, String> {
    object
        .get(name)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{name} must be a non-negative integer"))
}

fn invalid_params(detail: String) -> SidecarError {
    SidecarError::new("invalidParams", detail)
}

fn project_error_response(request: &RequestV1, failure: &ProjectFailure) -> ResponseV1 {
    ResponseV1 {
        protocol_version: PROTOCOL_VERSION,
        kind: "response".to_string(),
        sidecar_instance_id: request.sidecar_instance_id.clone(),
        request_id: request.request_id.clone(),
        ok: false,
        result: None,
        error: Some(ErrorV1 {
            code: failure.code.to_string(),
            kind: failure.kind.to_string(),
            detail: failure.detail.clone(),
            retryable: false,
            outcome_unknown: Some(failure.outcome_unknown),
        }),
    }
}

/// Orca-style stage 1 CLI gate: what a request does when the person's own
/// CLI is found or not. `Ok(true)` only for a capability query of a missing
/// CLI (answered "not installed"); a start, a model list or any other
/// failure keeps the error, so nothing launches without the CLI.
#[cfg(unix)]
fn cli_gate(method: &str, located: Result<(), SidecarError>) -> Result<bool, SidecarError> {
    match located {
        Ok(()) => Ok(false),
        Err(missing) if method == "agent.getCapabilities" && missing.kind() == "providerExecutableMissing" => Ok(true),
        Err(error) => Err(error),
    }
}

fn success_response(request: &RequestV1, result: Value) -> ResponseV1 {
    ResponseV1 {
        protocol_version: PROTOCOL_VERSION,
        kind: "response".to_string(),
        sidecar_instance_id: request.sidecar_instance_id.clone(),
        request_id: request.request_id.clone(),
        ok: true,
        result: Some(result),
        error: None,
    }
}

fn admission_blocked_response(request: &RequestV1, state: StorageAdmissionStateV1) -> ResponseV1 {
    let (code, detail, retryable) = match state {
        StorageAdmissionStateV1::Verifying => (
            "storageVerifying",
            STORAGE_VERIFYING_BLOCKED_DETAIL_V1,
            true,
        ),
        StorageAdmissionStateV1::Failed => (
            "storageAdmissionFailed",
            STORAGE_ADMISSION_FAILED_DETAIL_V1,
            false,
        ),
        StorageAdmissionStateV1::Ready => unreachable!("ready requests are not blocked"),
    };
    ResponseV1 {
        protocol_version: PROTOCOL_VERSION,
        kind: "response".to_string(),
        sidecar_instance_id: request.sidecar_instance_id.clone(),
        request_id: request.request_id.clone(),
        ok: false,
        result: None,
        error: Some(ErrorV1 {
            code: code.to_string(),
            kind: "requestBlocked".to_string(),
            detail: detail.to_string(),
            retryable,
            outcome_unknown: Some(false),
        }),
    }
}

/// One request that fails is answered as failed; it never ends the whole
/// engine. Ending it would stop every running task of every project and leave
/// them needing recovery, for something that concerned only this request.
/// Each part of the engine keeps its own state safe (ledger transactions,
/// locks, recovery records); a failed request has changed nothing it could
/// not prove.
///
/// Only failures known to stay within the request are answered. Any other
/// kind (ledger, projection or run-state integrity, or one not listed here)
/// still ends the engine; the app then starts it again and recovery runs on
/// the stored state, as after a crash.
fn answer_failed_request(request: &RequestV1, result: Result<HandledRequest, SidecarError>) -> Result<HandledRequest, SidecarError> {
    const REQUEST_SCOPED: &[&str] = &[
        "agentInputChanged", "agentDiscoveryRejected", "agentApprovalChanged", "agentLaunchRejected",
        "agentRegistrationRejected", "orchestrationBlocked", "operationConflict", "checkpointBusy",
        "storageReadFailed", "storageStatusUnavailable", "chatErasureDenied", "invalidPreparation",
        "invalidArguments", "unsupportedPlatform", "unsupportedMethod", "hookProbeFailed",
        "configProbeFailed", "agentOutputStorageFull",
    ];
    let scoped = |kind: &str| REQUEST_SCOPED.contains(&kind) || kind.starts_with("provider");
    match result {
        Ok(handled) => Ok(handled),
        Err(error) if error.kind() == "invalidParams" => Ok(HandledRequest::response(
            error_response(request, "invalidParams", "invalidRequest", nonempty(error.detail(), error.kind())),
        )),
        // An unconnected provider is an ordinary refusal of this request.
        Err(error) if error.kind() == "providerDisconnected" => Ok(HandledRequest::response(
            error_response(request, "providerDisconnected", "requestBlocked", nonempty(error.detail(), error.kind())),
        )),
        Err(error) if !scoped(error.kind()) => Err(error),
        Err(error) => {
            eprintln!("request {} failed: {}", request.method, error.kind());
            Ok(HandledRequest::response(error_response(
                request, error.kind(), "requestBlocked", nonempty(error.detail(), error.kind()),
            )))
        }
    }
}

/// The app rejects an error without detail as a broken protocol.
fn nonempty<'a>(detail: &'a str, kind: &'a str) -> &'a str {
    if detail.trim().is_empty() { kind } else { detail }
}

fn error_response(request: &RequestV1, code: &str, kind: &str, detail: &str) -> ResponseV1 {
    ResponseV1 {
        protocol_version: PROTOCOL_VERSION,
        kind: "response".to_string(),
        sidecar_instance_id: request.sidecar_instance_id.clone(),
        request_id: request.request_id.clone(),
        ok: false,
        result: None,
        error: Some(ErrorV1 {
            code: code.to_string(),
            kind: kind.to_string(),
            detail: detail.to_string(),
            retryable: false,
            outcome_unknown: None,
        }),
    }
}

fn new_sidecar_instance_id() -> String {
    format!("sidecar_{}", Uuid::new_v4().simple())
}

fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn protocol_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn protocol_error(error: impl Display) -> SidecarError {
    SidecarError::new("protocolViolation", error.to_string())
}

fn io_error(error: io::Error) -> SidecarError {
    SidecarError::new("stdioFailure", error.to_string())
}

fn json_error(error: serde_json::Error) -> SidecarError {
    SidecarError::new("jsonFailure", error.to_string())
}

#[cfg(test)]
mod save_recovery_dispatch_tests;

#[cfg(all(test, target_os = "macos"))]
mod tests;

#[cfg(all(test, target_os = "macos"))]
mod read_latency_seed;

#[cfg(all(test, not(target_os = "macos")))]
mod unsupported_platform_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn unsupported_platform_fails_before_database_or_ready_advertisement() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join(SQLITE_FILE_V1);
        let mut output = Vec::new();
        let error = serve_stdio_with_identity(
            &database,
            Cursor::new(Vec::<u8>::new()),
            &mut output,
            "sidecar_windows_gate".to_string(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), "unsupportedPlatform");
        assert!(output.is_empty());
        assert!(!database.exists());
    }
}

/// Display-only model choice. `resolvedModel` is present only when a provider
/// alias reports the concrete model it maps to; the selector stays the alias.
fn model_choice_json(
    choice: elsecrew_core::provider::vendor_observation::codex_preflight::CatalogModel,
) -> serde_json::Value {
    let mut value = serde_json::json!({"modelSelector":choice.model,"reasoningEfforts":choice.reasoning_efforts,"isDefault":choice.is_default});
    if let Some(resolved) = choice.resolved_model {
        value["resolvedModel"] = resolved.into();
    }
    value
}
