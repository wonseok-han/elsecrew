#!/usr/bin/env node
// Read latency while runs start, on a synthetic engine data folder (ADE read
// latency work, 2026-12-01). Reproduces the load of the real-account
// measurement (`m5-latency-run.mjs --starting`, PR #25) without accounts,
// providers or user data: one warm run of the fake agent, four starts at once
// beside it, and the screen's three light reads (file read, approval list,
// getChat) sent every second without waiting (open loop).
//
// The engine runs as its own process over stdio, as the app runs it; the
// Electron layer is not in the loop (it adds milliseconds, the waits measured
// here are the engine's loop). The data folder is a seed whose ledger has the
// development app's size (8,666 events, 46 MB payload by default), written by
// the Rust seed test `read_latency_seed::write_read_latency_seed`.
//
//   node scripts/m5-read-latency-bench.mjs --make-seed <dir>
//   node scripts/m5-read-latency-bench.mjs --seed <dir> --engine <elsecrew-sidecar> --out <result.json> [--label <name>] [--tick-ms 1000]
//
// The engine must accept `--stdio-agent-fixture paced-long-stream-read-only`: a debug
// build, or a release build with `--features qa-output-fixtures`. Each run
// restores the seed from its pristine copy (`<dir>.pristine`) at the same
// path (the ledger holds absolute folder paths), so every run starts alike.
// Only the engine this script starts is ever stopped (by its own PID).
//
// Folders (PR #28 review B1): `--make-seed` takes only an empty or missing
// folder and refuses an existing `<dir>.pristine`; it marks both with
// `SEED_MARK`. A run reads and checks the marked pristine seed first and
// replaces `<dir>` only when `<dir>` carries the same mark, so nothing the
// tool did not make is ever deleted. Paths are canonical (macOS `/tmp` is
// `/private/tmp`), as the ledger stores them. The seed's processes get no
// inherited `GIT_*` variables (review B2).
//
// A run that did not hold its load (a start refused, the warm run gone, too
// few samples) ends with exit code 1 (review I2); `report.problems` says why.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const args = process.argv.slice(2);
const option = name => { const i = args.indexOf(name); return i >= 0 ? args[i + 1] : undefined; };
const require = createRequire(import.meta.url);
const { createSampler } = require("./m5-latency-sampler.cjs");
const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const TICK_MS = Number(option("--tick-ms") ?? 1000);
const WARM_TICKS = 12;
const STARTS = 4;
const RUNNING_TICKS = 20;
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));


export const percentile = (values, p) => {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1)];
};
const summary = values => ({ n: values.length, p50: percentile(values, 50), p95: percentile(values, 95), max: values.length ? Math.max(...values) : null });

export const SEED_MARK = ".elsecrew-read-latency-seed";
export const OPEN_LOOP_MIN_SAMPLES = 5;

/** The folder as the ledger will store it: its parent resolved (`/tmp` → `/private/tmp`). */
export function canonicalTarget(dir) {
  const absolute = path.resolve(dir);
  return path.join(fs.realpathSync(path.dirname(absolute)), path.basename(absolute));
}

/** The environment for the seed's processes, without any `GIT_*` variable. */
export function seedChildEnv(env) {
  return Object.fromEntries(Object.entries(env).filter(([name]) => !name.toUpperCase().startsWith("GIT_")));
}

const lstat = p => { try { return fs.lstatSync(p); } catch { return null; } };
/** Refuses a symbolic link (or junction) anywhere the tool reads, copies or deletes (PR #28 re-review). */
function refuseLink(p, what) {
  if (lstat(p)?.isSymbolicLink()) throw new Error(`${p} (${what}) is a symbolic link; refused, nothing was changed`);
}
/** The mark of a real folder, read only from a real file in it. */
const markOf = folder => {
  const mark = path.join(folder, SEED_MARK);
  if (!lstat(folder)?.isDirectory() || !lstat(mark)?.isFile()) return null;
  try { return JSON.parse(fs.readFileSync(mark, "utf8")); } catch { return null; }
};
const owned = (folder, seed) => markOf(folder)?.tool === "m5-read-latency-bench" && markOf(folder)?.seed === seed;

/** Checks a target for `--make-seed`; throws before anything is touched. */
export function prepareSeedTarget(dir) {
  dir = canonicalTarget(dir);
  refuseLink(dir, "seed");
  if (lstat(dir) && (!lstat(dir).isDirectory() || fs.readdirSync(dir).length)) throw new Error(`${dir} must be empty or missing`);
  if (lstat(`${dir}.pristine`)) throw new Error(`${dir}.pristine exists; remove it yourself if it is an old seed`);
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

/** A whole folder copied to a new path (links kept as links, nothing overwritten). */
function copyTree(from, to) {
  fs.cpSync(from, to, { recursive: true, errorOnExist: true, force: false, verbatimSymlinks: true, preserveTimestamps: true });
}

/** Marks a freshly written seed and keeps its pristine copy. */
export function finishSeed(dir) {
  refuseLink(dir, "seed");
  if (lstat(`${dir}.pristine`)) throw new Error(`${dir}.pristine exists`);
  fs.writeFileSync(path.join(dir, SEED_MARK), JSON.stringify({ tool: "m5-read-latency-bench", seed: dir }));
  copyTree(dir, `${dir}.pristine`);
}

function makeSeed(dir) {
  dir = prepareSeedTarget(dir);
  execFileSync("cargo", ["test", "--release", "-p", "elsecrew-sidecar", "--lib", "read_latency_seed", "--", "--ignored", "--exact", "read_latency_seed::write_read_latency_seed", "--nocapture"], {
    cwd: repoRoot, stdio: "inherit",
    env: { ...seedChildEnv(process.env), ELSECREW_READ_LATENCY_SEED: dir, CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS || "4", RUST_TEST_THREADS: "1" },
  });
  finishSeed(dir);
  console.log(JSON.stringify({ seed: dir, ...readPristine(dir).ledger }));
}

/** The checked plan of a marked pristine seed; throws if it is not one. */
export function readPristine(dir) {
  const pristine = `${dir}.pristine`;
  refuseLink(pristine, "pristine seed");
  if (!owned(pristine, dir)) throw new Error(`${pristine} is not a seed this tool made for ${dir} (run --make-seed first)`);
  const plan = JSON.parse(fs.readFileSync(path.join(pristine, "seed.json"), "utf8"));
  if (plan.schema !== 1 || !Number.isInteger(plan.rounds) || plan.rounds < 1 || !Array.isArray(plan.tasks) || plan.tasks.length !== plan.rounds * 5) {
    throw new Error(`${pristine}/seed.json is not a read-latency seed plan`);
  }
  return plan;
}

/** Puts the pristine seed back at `dir`. Deletes `dir` only when it is this tool's seed for `dir`. */
export function restoreSeed(dir) {
  dir = canonicalTarget(dir);
  const pristine = `${dir}.pristine`;
  refuseLink(dir, "seed");
  const plan = readPristine(dir);
  // Two separate real folders, neither inside the other.
  const real = fs.realpathSync(pristine);
  const inside = (a, b) => a === b || a.startsWith(b + path.sep);
  const target = lstat(dir) ? fs.realpathSync(dir) : dir;
  if (inside(real, target) || inside(target, real)) throw new Error(`${pristine} and ${dir} are not separate folders; nothing was changed`);
  if (lstat(dir) && !owned(dir, dir)) throw new Error(`${dir} exists and is not this tool's seed; nothing was deleted`);
  // Copy first, beside the target; only a finished copy replaces it.
  const staging = path.join(path.dirname(dir), `.${path.basename(dir)}.restoring-${process.pid}-${Date.now()}`);
  if (lstat(staging)) throw new Error(`${staging} exists`);
  try {
    copyTree(pristine, staging);
  } catch (error) {
    fs.rmSync(staging, { recursive: true, force: true });
    throw error;
  }
  if (lstat(dir)) fs.rmSync(dir, { recursive: true, force: true });
  fs.renameSync(staging, dir);
  return { dir, plan };
}

/** Why a run does not count (empty when it does). */
export function judgeReport(report, plan) {
  const problems = [];
  if (report.status !== "DONE") problems.push(`status ${report.status}`);
  if (report.rounds.length !== plan.rounds) problems.push(`${report.rounds.length} of ${plan.rounds} rounds`);
  const starts = report.rounds.flatMap(r => r.starts ?? []);
  const accepted = starts.filter(s => s.ok).length;
  if (accepted !== plan.rounds * STARTS) problems.push(`${accepted} of ${plan.rounds * STARTS} starts accepted`);
  report.rounds.forEach((r, i) => { if (!(r.warmHeld && r.warmStillRunning)) problems.push(`round ${i}: the warm run did not hold`); });
  for (const condition of ["warm", "starting", "running"]) {
    for (const label of ["file:read", "approval:list", "getChat"]) {
      const own = report.measurements.filter(m => m.condition === condition && m.label === label && m.loaded);
      if (own.length < OPEN_LOOP_MIN_SAMPLES) problems.push(`${condition} ${label}: ${own.length} samples (< ${OPEN_LOOP_MIN_SAMPLES})`);
      const failed = own.filter(m => !m.ok).length;
      if (failed) problems.push(`${condition} ${label}: ${failed} reads failed`);
    }
  }
  return problems;
}

class Engine {
  constructor(binary, cwd, env) {
    this.child = spawn(binary, ["--stdio-agent-fixture", "paced-long-stream-read-only"], { cwd, env, stdio: ["pipe", "pipe", "pipe"] });
    this.pending = new Map();
    this.events = [];
    this.stderr = "";
    this.next = 0;
    this.exited = new Promise(resolve => this.child.once("exit", (code, signal) => resolve({ code, signal })));
    let buffer = "";
    this.ready = new Promise((resolve, reject) => {
      this.child.once("error", reject);
      this.child.stdout.on("data", chunk => {
        buffer += chunk;
        for (let end; (end = buffer.indexOf("\n")) >= 0;) {
          const line = buffer.slice(0, end); buffer = buffer.slice(end + 1);
          const message = JSON.parse(line);
          if (message.kind === "event") {
            if (message.event === "system.ready") { this.instance = message.sidecarInstanceId; resolve(); }
            this.events.push({ at: Date.now(), event: message.event, runId: message.runId ?? null, state: message.payload?.run?.state ?? null });
          } else if (message.kind === "response") {
            const waiter = this.pending.get(message.requestId);
            if (waiter) { this.pending.delete(message.requestId); waiter(message); }
          }
        }
      });
    });
    this.child.stderr.on("data", chunk => { this.stderr = (this.stderr + chunk).slice(-20_000); });
  }
  request(method, params) {
    const requestId = `bench_${++this.next}`;
    const envelope = { protocolVersion: 1, kind: "request", sidecarInstanceId: this.instance, requestId, method, params };
    const answered = new Promise(resolve => this.pending.set(requestId, resolve));
    this.child.stdin.write(`${JSON.stringify(envelope)}\n`);
    return answered;
  }
  async call(method, params) {
    const response = await this.request(method, params);
    if (!response.ok) throw new Error(`${method}: ${response.error?.code} ${response.error?.detail ?? ""}`);
    return response.result;
  }
}

async function waitFor(check, label, ms) {
  const end = Date.now() + ms;
  for (;;) {
    if (await check()) return;
    if (Date.now() > end) throw new Error(`timeout: ${label}`);
    await sleep(200);
  }
}

async function bench({ seed: target, binary, out, label }) {
  const { dir: seed, plan } = restoreSeed(target);
  const timingLog = path.join(path.dirname(path.resolve(out)), `${path.basename(out, ".json")}-timing.jsonl`);
  fs.rmSync(timingLog, { force: true });
  const home = path.join(seed, "home");
  fs.mkdirSync(home, { recursive: true });
  // A fixed environment: nothing inherited (no `GIT_*` either).
  const env = { PATH: "/usr/bin:/bin:/usr/sbin:/sbin", HOME: home, TMPDIR: os.tmpdir(), ELSECREW_SIDECAR_TIMING_LOG: timingLog };
  const engine = new Engine(path.resolve(binary), path.join(seed, "engine"), env);
  const report = { label, engine: path.resolve(binary), seed: plan.ledger, startedAt: new Date().toISOString(), pid: engine.child.pid, rounds: [], measurements: [] };
  try {
    await engine.ready;
    const admittedFrom = Date.now();
    await waitFor(async () => {
      const status = await engine.call("system.status", {});
      return status.storageAdmission ? status.storageAdmission.state === "ready" : status.state === "ready";
    }, "storage admission", 600_000);
    report.admissionMs = Date.now() - admittedFrom;

    const capability = async chatId => (await engine.call("agent.getCapabilities", { runtime: "claude-code", refresh: true, chatId, roleId: "coordinator" })).fingerprint;
    // As the screen starts a run: the task, a fresh capability check, the start.
    const startRun = async task => {
      const detail = await engine.call("chat.get", { chatId: task.chatId, afterEventSequence: 0, cursor: null, limit: 50 });
      const fingerprint = await capability(task.chatId);
      const sentAt = Date.now();
      const response = await engine.request("run.startAgent", { chatId: task.chatId, roleId: "coordinator", inputMessageIds: [detail.messages[0].messageId], expectedCapabilityFingerprint: fingerprint });
      return { response, sentAt, answeredAt: Date.now() };
    };
    const runOf = async (chatId, runId) => {
      const detail = await engine.call("chat.get", { chatId, afterEventSequence: 0, cursor: null, limit: 1 });
      return (detail.agentRuns ?? []).find(run => runId ? run.runId === runId : true) ?? null;
    };

    for (let round = 0; round < plan.rounds; round++) {
      const tasks = plan.tasks.slice(round * 5, round * 5 + 5);
      const [warmTask, ...starters] = tasks;
      const { response: warm } = await startRun(warmTask);
      if (!warm.ok) throw new Error(`warm start: ${JSON.stringify(warm.error)}`);
      const identity = Object.fromEntries(["chatId", "taskId", "projectId", "worktreeId", "workspaceIdentity", "runId"].map(key => [key, warm.result[key]]));
      await waitFor(async () => (await runOf(identity.chatId, identity.runId))?.state === "running", "warm running", 60_000);
      let pendingStarts = 0;
      const sampler = createSampler({
        now: () => Date.now(), setTimeout, clearTimeout, startsPending: () => pendingStarts > 0, tickMs: TICK_MS,
        reads: {
          getChat: () => engine.call("chat.get", { chatId: identity.chatId, afterEventSequence: 0, cursor: null, limit: 50 }),
          "approval:list": () => engine.call("run.approval", { action: "list", identity }),
          "file:read": () => engine.call("workspace.file.read", { chatId: identity.chatId, projectId: identity.projectId, worktreeId: identity.worktreeId, workspaceIdentity: identity.workspaceIdentity, path: "README.md" }),
        },
      });
      const record = { round, warmRunId: identity.runId };
      report.rounds.push(record);

      // One timer for the whole round (the screen keeps its pace whatever
      // the engine does), so where the start window falls between two reads
      // differs from round to round. Reads are sorted afterwards by time:
      // "warm" answered before the first start step was sent, "starting"
      // waited while a start request was in the engine (sent before the last
      // start answered, answered after the first start request was sent),
      // "running" sent after every start answered, while the runs work.
      record.warmFrom = Date.now();
      sampler.begin("round");
      await waitFor(() => (sampler.ticks.round ?? 0) >= WARM_TICKS, "warm ticks", 60_000);
      record.warmHeld = (await runOf(identity.chatId, identity.runId))?.state === "running";
      // Where the starts fall between two reads: the same spread for every
      // engine (fixed sequence), so a start window shorter than the tick is
      // not always missed by the reads (or always hit).
      record.offsetMs = (round * 7_919 + 409) % TICK_MS;
      await sleep(record.offsetMs);

      record.startFrom = Date.now();
      pendingStarts = STARTS;
      const results = await Promise.all(starters.map(task => startRun(task).then(({ response, sentAt, answeredAt }) => {
        pendingStarts--;
        return { chatId: task.chatId, ok: response.ok, error: response.error?.code ?? null, runId: response.result?.runId ?? null, sentAt, at: answeredAt };
      })));
      record.startTo = Date.now();
      record.windowFrom = Math.min(...results.map(r => r.sentAt));
      record.windowTo = Math.max(...results.map(r => r.at));
      record.starts = results;
      const ticksAtStartEnd = sampler.ticks.round;
      const runIds = [identity.runId, ...results.map(r => r.runId).filter(Boolean)];
      const chats = [identity.chatId, ...results.map(r => r.chatId)];
      const live = async () => (await Promise.all(chats.map((chatId, i) => runOf(chatId, runIds[i])))).filter(run => run && ["preparing", "running", "cancelling"].includes(run.state)).length;
      record.runningFrom = Date.now();
      await waitFor(async () => sampler.ticks.round - ticksAtStartEnd >= RUNNING_TICKS || (await live()) === 0, "running ticks", 180_000);
      sampler.end();
      await waitFor(() => sampler.outstanding === 0, "round reads", 300_000);
      record.runningTo = Date.now();
      record.warmStillRunning = (await runOf(identity.chatId, identity.runId))?.state === "running";
      for (const m of sampler.measurements) {
        const condition = m.t1 < record.startFrom ? "warm"
          : m.t0 <= record.windowTo && m.t1 >= record.windowFrom ? "starting"
          : m.t0 > record.windowTo ? "running" : "between";
        report.measurements.push({ round, ...m, condition, loaded: condition === "warm" ? record.warmHeld : condition !== "between" });
      }
      // Let every run of this round end before the next round.
      await waitFor(async () => (await live()) === 0, "runs end", 300_000);
      record.endedAt = Date.now();
    }

    await waitFor(async () => (await engine.call("app.prepareQuit", {})).safeToQuit === true, "safe to quit", 120_000);
    engine.child.stdin.end();
    const exit = await Promise.race([engine.exited, sleep(60_000).then(() => null)]);
    if (!exit) { process.kill(engine.child.pid, "SIGKILL"); report.exit = "killed own engine after 60 s"; } else report.exit = exit;
    report.status = "DONE";
  } catch (error) {
    report.status = "FAIL";
    report.error = String(error.stack || error);
    report.stderr = engine.stderr;
    if (engine.child.exitCode === null) { process.kill(engine.child.pid, "SIGKILL"); await engine.exited; }
  }
  report.timing = await readTiming(timingLog, report);
  report.summary = summarize(report);
  report.problems = judgeReport(report, plan);
  if (report.status === "DONE" && report.problems.length) report.status = "INCOMPLETE";
  fs.writeFileSync(out, JSON.stringify(report, null, 2));
  console.log(JSON.stringify({ label, status: report.status, problems: report.problems, error: report.error?.slice(0, 300), summary: report.summary }, null, 2));
  return report;
}

async function readTiming(file, report) {
  await sleep(300);
  const lines = fs.existsSync(file) ? fs.readFileSync(file, "utf8").split("\n").filter(Boolean).map(line => JSON.parse(line)) : [];
  const windows = report.rounds.map(r => [r.windowFrom, r.windowTo]);
  const inStart = at => windows.some(([from, to]) => at >= from && at <= to + 50);
  const phases = {};
  for (const line of lines.filter(l => l.kind === "phase")) {
    const key = line.phase;
    (phases[key] ??= { all: [], starting: [] }).all.push(line.ms);
    if (inStart(line.at)) phases[key].starting.push(line.ms);
  }
  const requests = {};
  for (const line of lines.filter(l => l.kind === "request")) {
    (requests[line.method] ??= []).push(line.handleMs);
  }
  return {
    phases: Object.fromEntries(Object.entries(phases).map(([key, v]) => [key, { count: v.all.length, totalMs: Math.round(v.all.reduce((a, b) => a + b, 0)), max: Math.max(...v.all), startingCount: v.starting.length, startingTotalMs: Math.round(v.starting.reduce((a, b) => a + b, 0)), startingMax: v.starting.length ? Math.max(...v.starting) : 0 }])),
    requestHandleMs: Object.fromEntries(Object.entries(requests).map(([key, v]) => [key, summary(v)])),
    dropped: lines.at(-1)?.dropped ?? 0,
  };
}

function summarize(report) {
  const out = {};
  for (const condition of ["warm", "starting", "running"]) {
    for (const label of ["file:read", "approval:list", "getChat"]) {
      const own = report.measurements.filter(m => m.condition === condition && m.label === label && m.loaded);
      out[`${condition} ${label}`] = { ...summary(own.map(m => m.totalMs)), failed: own.filter(m => !m.ok).length };
    }
  }
  const starts = report.rounds.flatMap(r => r.starts ?? []);
  out.starts = {
    accepted: starts.filter(s => s.ok).length, of: starts.length,
    // From the first start request sent to the last answered: the longest a
    // read sent among them can wait behind them.
    window: summary(report.rounds.map(r => r.windowTo - r.windowFrom)),
    handle: summary(starts.map(s => s.at - s.sentAt)),
  };
  out.warmHeld = report.rounds.every(r => r.warmHeld && r.warmStillRunning);
  const loop = report.timing?.phases ?? {};
  out.loop = {
    startingWindowMs: report.rounds.reduce((a, r) => a + (r.windowTo - r.windowFrom), 0),
    startingBusyMs: Object.entries(loop).filter(([k]) => ["request", "runtime", "watch", "maintenance"].includes(k)).reduce((a, [, v]) => a + v.startingTotalMs, 0),
    longestHoldMs: Math.max(0, ...["request", "runtime", "maintenance"].map(k => loop[k]?.max ?? 0)),
    ledgerReplay: loop["ledger.replay"] ?? null,
    ledgerLoad: loop["ledger.load"] ?? null,
  };
  return out;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const seedTarget = option("--make-seed");
  if (seedTarget) makeSeed(seedTarget);
  else {
    const seed = option("--seed"), binary = option("--engine"), out = option("--out");
    if (!seed || !binary || !out) {
      console.error("usage: --make-seed <dir> | --seed <dir> --engine <binary> --out <file> [--label <name>]");
      process.exit(2);
    }
    const report = await bench({ seed, binary, out, label: option("--label") ?? path.basename(out, ".json") });
    process.exit(report.status === "DONE" ? 0 : 1);
  }
}
