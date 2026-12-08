//! Orca-style stage 1 offline probe (ignored; run by hand). It starts the
//! person's installed `claude`/`codex` with the app's own stage-1 arguments
//! and drives the app's own observers (`Session::for_native_observing`,
//! `PreflightExchange::observing`) up to a first turn, against a throwaway
//! HOME, a dummy API key and a local fake API server. It never touches a real
//! sign-in: the caller provides every path through `ELSECREW_PROBE_*`.
//! Prints only protocol shapes (methods, event kinds, plugin names).

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use elsecrew_core::provider::BoundedObservation;

fn var(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is required")))
}

fn lines(child: &mut std::process::Child) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    while line.last() == Some(&b'\n') { line.pop(); }
                    if send.send(line).is_err() { break; }
                }
            }
        }
    });
    receive
}

fn stop(child: &mut std::process::Child) {
    // Only the process this probe started (its own group, see process_group(0)).
    unsafe { libc::killpg(child.id() as i32, libc::SIGKILL); }
    let _ = child.wait();
}

fn shape(line: &[u8]) -> String {
    let value: serde_json::Value = serde_json::from_slice(line).unwrap_or(serde_json::Value::Null);
    let method = value.get("method").and_then(|m| m.as_str());
    let kind = value.get("type").and_then(|m| m.as_str());
    let subtype = value.get("subtype").and_then(|m| m.as_str());
    match (method, kind) {
        (Some(method), _) => format!("method={method}"),
        (None, Some(kind)) => format!("type={kind}/{}", subtype.unwrap_or("-")),
        _ => format!("reply id={}", value.get("id").map(|id| id.to_string()).unwrap_or_default()),
    }
}

#[test]
#[ignore = "offline real-CLI probe; run by hand with ELSECREW_PROBE_* set"]
fn stage1_offline_probe_claude() {
    use crate::provider_claude_session::{expected_tools, scoped_arguments, ToolAccess};
    use elsecrew_core::provider::vendor_observation::{claude_control::InitializeExchange, claude_init::ExpectedInit, claude_session::{Event, Session}};
    let bin = var("ELSECREW_PROBE_CLAUDE");
    let home = var("ELSECREW_PROBE_HOME");
    let app = var("ELSECREW_PROBE_APP");
    let ws = var("ELSECREW_PROBE_WS");
    let source = var("ELSECREW_PROBE_SOURCE");
    let base = std::env::var("ELSECREW_PROBE_BASE_URL").unwrap();
    let model = "claude-opus-5-5";
    let args = scoped_arguments(model, Some("medium"), ToolAccess::Edit, &app, &ws, &source).unwrap();
    let mut command = Command::new(&bin);
    command.args(&args).current_dir(&ws).env_clear()
        // Same environment as `provider_claude_session/launch.rs` except HOME is
        // the throwaway one. CLAUDE_CONFIG_DIR names that same `~/.claude` only so
        // the CLI's keychain service name differs from the person's real one.
        .env("HOME", &home).env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("TMPDIR", app.join("tmp")).env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("BROWSER", "/usr/bin/false").env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS", "1").env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("ANTHROPIC_API_KEY", "sk-ant-offline-probe-dummy").env("ANTHROPIC_BASE_URL", &base)
        .env("HTTPS_PROXY", "http://127.0.0.1:9").env("HTTP_PROXY", "http://127.0.0.1:9").env("NO_PROXY", "127.0.0.1,localhost")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().unwrap();
    println!("[claude] pid={}", child.id());
    let receive = lines(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    let mut exchange = InitializeExchange::new("init_probe").unwrap();
    stdin.write_all(exchange.request().unwrap().as_str().as_bytes()).unwrap();
    stdin.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut control_ok = false;
    while Instant::now() < deadline && !control_ok {
        let Ok(line) = receive.recv_timeout(Duration::from_millis(500)) else { continue };
        let observation = BoundedObservation::new(line.clone()).unwrap();
        match exchange.accept_response(&observation) {
            Ok(()) => { control_ok = true; println!("[claude] control initialize accepted ({})", shape(&line)); }
            Err(_) => println!("[claude] control frame not a response: {} stage={}", shape(&line), exchange.diagnostic_stage()),
        }
    }
    assert!(control_ok, "control initialize was not accepted");
    let resolved = exchange.profile_model(model, Some("medium")).unwrap().to_owned();
    println!("[claude] model resolved={resolved} catalog={}", exchange.display_models().len());
    let cwd = ws.to_str().unwrap();
    let tools = expected_tools(ToolAccess::Edit);
    let expected = ExpectedInit { cwd, model: &resolved, permission_mode: "default", tools };
    let mut session = Session::for_native_observing(&expected);
    let frame = serde_json::json!({"type":"user","session_id":"","message":{"role":"user","content":"hi"},"parent_tool_use_id":null});
    stdin.write_all(format!("{frame}\n").as_bytes()).unwrap();
    stdin.flush().unwrap();
    let mut initialized = false;
    let mut outcome = None;
    while Instant::now() < deadline && outcome.is_none() {
        let Ok(line) = receive.recv_timeout(Duration::from_millis(500)) else {
            if child.try_wait().unwrap().is_some() { break; } else { continue; }
        };
        let label = shape(&line);
        match session.observe(&BoundedObservation::new(line).unwrap()) {
            Ok(Event::Initialized { receipt, .. }) => {
                initialized = true;
                println!("[claude] INIT accepted plugins={:?} differences={:?}", receipt.observed_builtin_plugins(), receipt.differences());
            }
            Ok(Event::Output(projection)) => {
                println!("[claude] {label} -> output");
                if label.starts_with("type=result") {
                    use elsecrew_core::provider::vendor_observation::claude_events::Projection;
                    outcome = Some(match projection { Projection::Result(_) => "result", Projection::RequiresHandling => "requiresHandling", _ => "other" }.to_owned());
                }
            }
            Ok(Event::Permission(_)) => println!("[claude] {label} -> permission"),
            Err(error) => { println!("[claude] {label} -> ERROR {} stage={}", error.0, session.diagnostic_stage()); break; }
        }
    }
    stop(&mut child);
    println!("[claude] initialized={initialized} outcome={outcome:?}");
    assert!(initialized, "Claude init was refused");
}

#[test]
#[ignore = "offline real-CLI probe; run by hand with ELSECREW_PROBE_* set"]
fn stage1_offline_probe_codex() {
    use crate::provider_preflight_session::run_arguments;
    use elsecrew_core::provider::vendor_observation::codex_preflight::{exchange::PreflightExchange, CodexApprovalPolicy, ExpectedPermission, ExpectedProfile};
    let bin = var("ELSECREW_PROBE_CODEX");
    let home = var("ELSECREW_PROBE_HOME");
    let app = var("ELSECREW_PROBE_APP");
    let ws = var("ELSECREW_PROBE_WS");
    let base = std::env::var("ELSECREW_PROBE_BASE_URL").unwrap();
    let expected = ExpectedProfile { model: "gpt-5.5", reasoning_effort: "medium", approval: CodexApprovalPolicy::OnRequest };
    let args = run_arguments(&ws, &expected, ExpectedPermission::WorkspaceWrite).unwrap();
    let mut args = args;
    // Probe only: extra candidate overrides to try, separated by ";".
    for setting in std::env::var("ELSECREW_PROBE_CODEX_EXTRA").unwrap_or_default().split(';').filter(|s| !s.is_empty()) {
        args.extend(["-c".into(), setting.into()]);
    }
    let mut command = Command::new(&bin);
    // Same environment as `discovery_environment` except HOME is the throwaway one.
    command.args(&args).current_dir(&ws).env_clear()
        .env("HOME", &home).env("TMPDIR", app.join("tmp")).env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("OPENAI_BASE_URL", &base)
        // Probe only: the fake server instead of OpenAI, and any other
        // outbound connection goes to a closed local port.
        .arg("-c").arg(format!("openai_base_url=\"{base}\""))
        .env("HTTPS_PROXY", "http://127.0.0.1:9").env("HTTP_PROXY", "http://127.0.0.1:9").env("NO_PROXY", "127.0.0.1,localhost")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().unwrap();
    println!("[codex] pid={}", child.id());
    let receive = lines(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    let mut flow = PreflightExchange::observing(&expected, &ws, ExpectedPermission::WorkspaceWrite).unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let next = |flow: &mut PreflightExchange, stdin: &mut std::process::ChildStdin| -> bool {
        let frames = flow.next_frames().unwrap();
        for frame in &frames { stdin.write_all(frame.as_str().as_bytes()).unwrap(); }
        stdin.flush().unwrap();
        !frames.is_empty()
    };
    let mut failed = None;
    while Instant::now() < deadline && failed.is_none() && next(&mut flow, &mut stdin) {
        while flow.awaiting_response() && Instant::now() < deadline {
            let Ok(line) = receive.recv_timeout(Duration::from_millis(500)) else { continue };
            let label = shape(&line);
            match flow.accept(&BoundedObservation::new(line).unwrap()) {
                Ok(state) => println!("[codex] {label} -> {state:?}"),
                Err(_) => { failed = Some(format!("{label} stage={}", flow.diagnostic_stage())); break; }
            }
        }
    }
    if let Some(failed) = failed { stop(&mut child); panic!("preflight refused: {failed}"); }
    println!("[codex] preflight state={:?} models={:?}", flow.state(), flow.display_models().map(|m| m.len()));
    let request = flow.start_thread(&ws).unwrap();
    let sent: serde_json::Value = serde_json::from_str(request.as_str()).unwrap();
    println!("[codex] thread/start sandbox={} mcp_off={:?}", sent["params"]["sandbox"],
        sent["params"]["config"]["mcp_servers"].as_object().map(|table| table.keys().cloned().collect::<Vec<_>>()));
    stdin.write_all(request.as_str().as_bytes()).unwrap();
    stdin.flush().unwrap();
    while Instant::now() < deadline && flow.matched_thread_id().is_none() {
        let Ok(line) = receive.recv_timeout(Duration::from_millis(500)) else { continue };
        let label = shape(&line);
        match flow.accept(&BoundedObservation::new(line).unwrap()) {
            Ok(state) => println!("[codex] {label} -> {state:?}"),
            Err(_) => { stop(&mut child); panic!("thread start refused: {label} stage={}", flow.diagnostic_stage()); }
        }
    }
    let thread = flow.matched_thread_id().map(str::to_owned);
    println!("[codex] thread matched={}", thread.is_some());
    assert!(thread.is_some(), "thread/start was not matched");
    let mut turn = flow.into_text_turn("hi").unwrap();
    stdin.write_all(turn.take_request().unwrap().as_bytes()).unwrap();
    stdin.flush().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        let Ok(line) = receive.recv_timeout(Duration::from_millis(500)) else { continue };
        let label = shape(&line);
        println!("[codex] turn {label}");
        if label == "method=turn/completed" { break; }
    }
    stop(&mut child);
}
