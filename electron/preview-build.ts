/**
 * Build-then-preview runner (결과 미리보기 확장 1단계, 2026-11-27; PR #22
 * review B1–B4, I2).
 *
 * The person asks to install a task's packages or build it; main asks the
 * sidecar what that task's workspace needs (`preview.buildPlan`, read-only,
 * from the chat binding), shows the exact command, scripts, packages,
 * program and folder in its own native box, and only on "예" runs it. The
 * page can neither name the folder nor the command nor answer the box.
 *
 * - Bound to what was agreed (B1): the plan carries a fingerprint of the
 *   folder and every input file; right before starting main asks again and
 *   runs only if the fingerprint, folder and tools are the ones shown.
 *   Otherwise nothing runs and the box asks again with what is there now.
 * - Confined (B2): the job runs in a macOS sandbox profile — writes only to
 *   the workspace, temporary folders and package caches, no reading of the
 *   app's data or key folders, network only while installing.
 * - Ended (B3): a start waiting for its plan or the box is called off by
 *   cancel, a page reload, the window closing and quit preparation. A
 *   running job is the leader of its own process group; its descendants
 *   are looked for every second (also those that leave the group) and are
 *   ended with it. Any still alive after the end count as leftovers: the
 *   person is told, that task cannot build until they are gone, and the
 *   next app start ends those it can still prove are the same processes.
 * - Masked (B4): each stream's lines go through a stateful masker (PEM
 *   blocks, nameless key material, over-long lines hidden whole) before they
 *   are kept, shown or written; nothing raw reaches memory, IPC or disk.
 * - A build counts as done only when it wrote a new `index.html` into its
 *   output folder and nothing it wrote would be recorded by Git (I2·I1).
 */
import type { ChildProcess, SpawnOptions } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  PREVIEW_BUILD_LOG_MAX_LINES_V1,
  type PreviewBuildIpcRequestV1,
  type PreviewBuildIpcResultV1,
  type PreviewBuildJobViewV1,
  type PreviewBuildPlanResultV1,
  type PreviewBuildPlanViewV1,
  type PreviewBuildStartOutcomeV1,
  type PreviewBuildStateV1,
  type PreviewBuildStepV1,
} from "../src/m5/contracts/preview-v1.ts";
import {
  PREVIEW_BUILD_KILL_GRACE_MS,
  PREVIEW_BUILD_MAX_RUNNING,
  PREVIEW_BUILD_PIPE_GRACE_MS,
  PREVIEW_BUILD_TIMEOUT_MS,
  PREVIEW_BUILD_TRACK_MS,
  PREVIEW_INSTALL_TIMEOUT_MS,
  PreviewLineSplitter,
  PreviewLogMasker,
  previewBuildArgs,
  previewBuildCommandLine,
  previewBuildEnvironment,
  previewBuildLogName,
  type PreviewBuildConsentV1,
} from "./preview-build-policy.ts";

export interface PreviewBuildSidecarV1 {
  previewBuildPlan(input: { projectId: string; chatId: string }): Promise<PreviewBuildPlanResultV1>;
  /** The engine's write hold on the task's workspace (PR #22 re-review),
   * under a name main chose (PR #25 review B1). */
  previewBuildReserve(input: { projectId: string; chatId: string; holdId: string }): Promise<{ holdId: string | null; refusal: "busy" | null }>;
  previewBuildRelease(input: { holdId: string; chatId: string }): Promise<{ holdId: string; released: boolean }>;
  /** Main's own holds after an engine start, and whether an earlier app
   * run's builds have all ended (PR #25 review B2). */
  previewBuildHolds(input: { holds: { holdId: string; chatId: string }[]; pending: { holdId: string; chatId: string }[]; leftoversSettled: boolean; leftoversSuspected: boolean }): Promise<{ held: number; blocking: boolean }>;
}

/** Where a job may write and what it may never touch: shown in the box and
 * the very lists its sandbox is made of (re-review B2). */
export interface PreviewBuildPlacesV1 {
  /** Package manager caches, exact folders. */
  caches: string[];
  /** Never read nor written: as named and, when they lead elsewhere, their real targets. */
  hidden: string[];
}

/** A process seen as part of a job: its id and when it started (so a reused
 * id is never taken for it). */
export interface PreviewProcessV1 { pid: number; ppid: number; pgid: number; started: string }
/** A job's processes kept on disk while it runs, for the next app start. */
export interface PreviewRunningRecordV1 { leader: number; leaderStarted?: string; processes: { pid: number; started: string }[] }

/** The running record's text, read strictly (PR #25 re-review B2): anything
 * not exactly a list of records throws, as an unreadable record does, so a
 * damaged record is never read as "no builds". */
export function parsePreviewRunningRecordsV1(text: string): PreviewRunningRecordV1[] {
  const parsed: unknown = JSON.parse(text);
  const bad = (what: string): never => { throw new Error(`preview build record is damaged: ${what}`); };
  if (!Array.isArray(parsed)) bad("not a list");
  return (parsed as unknown[]).map(value => {
    if (typeof value !== "object" || value === null || Array.isArray(value)) bad("a record is not an object");
    const record = value as Record<string, unknown>;
    if (Object.keys(record).some(key => key !== "leader" && key !== "leaderStarted" && key !== "processes")) bad("a record has unknown fields");
    if (!Number.isSafeInteger(record.leader) || (record.leader as number) < 0) bad("a leader is not a process number");
    if (record.leaderStarted !== undefined && typeof record.leaderStarted !== "string") bad("a leader start time is not text");
    // Empty is a job between its start and its first look (its leader known).
    if (!Array.isArray(record.processes)) bad("a record has no process list");
    const processes = (record.processes as unknown[]).map(entry => {
      if (typeof entry !== "object" || entry === null || Array.isArray(entry)) bad("a process is not an object");
      const process = entry as Record<string, unknown>;
      if (Object.keys(process).length !== 2 || !Number.isSafeInteger(process.pid) || (process.pid as number) < 0 || typeof process.started !== "string" || !process.started) bad("a process is not a number and a start time");
      return { pid: process.pid as number, started: process.started as string };
    });
    return { leader: record.leader as number, ...(record.leaderStarted !== undefined ? { leaderStarted: record.leaderStarted as string } : {}), processes };
  });
}

export interface PreviewBuildToolsV1 {
  program: string;
  pathDirs: string[];
  /** The program's and `node`'s real files (path, device, inode, size, change
   * time) and the person's own package manager settings (their bytes). */
  identity: string;
  /** The person's own package manager settings files that apply (shown). */
  userConfigs: string[];
}

export interface PreviewBuildOptionsV1 {
  enabled: boolean;
  sidecar(): PreviewBuildSidecarV1 | undefined;
  /** A new hold name (`pbh_` + 32 hex); random unless a test sets it. */
  newHoldId?(): string;
  /** main's own box: the person confirms an earlier build's processes are
   * gone (PR #25 re-review B2); true only for that yes. */
  confirmLeftovers?(): Promise<boolean>;
  /** A window can show main's box now (unset: always). */
  canAsk?(): boolean;
  /** main's native box; true only for the person's "예". */
  confirm(consent: PreviewBuildConsentV1): Promise<boolean>;
  /** `node` and the package manager, or null when not found on this computer. */
  findTools(manager: "npm" | "pnpm" | "yarn"): PreviewBuildToolsV1 | null;
  /** The folder is a real directory, reached without links. */
  isWorkspaceFolder(path: string): boolean;
  /** The caches and hidden places for a step of this package manager. */
  places(step: PreviewBuildStepV1, manager: "npm" | "pnpm" | "yarn", yarnBerry: boolean): PreviewBuildPlacesV1;
  /** A new folder for this job only (its TMPDIR), and its removal. */
  makeTemp(): string;
  removeTemp(path: string): void;
  /** The sandboxed command for a step, or null when it cannot be confined. */
  confine(step: PreviewBuildStepV1, workspace: string, temp: string, places: PreviewBuildPlacesV1, program: string, args: string[]): { program: string; args: string[] } | null;
  spawn(program: string, args: string[], options: SpawnOptions): ChildProcess;
  /** Signals a process group (POSIX `kill(-pgid)`). */
  killGroup(pid: number, signal: NodeJS.Signals): void;
  /** Signals one process, only if it is still the one that started then. */
  killProcess(pid: number, started: string, signal: NodeJS.Signals): void;
  /** Every process of this user now (`ps`). */
  processes(): PreviewProcessV1[];
  /** The process with this id is still the one that started then. */
  isAlive(pid: number, started: string): boolean;
  /** Running jobs' processes on disk (best effort). */
  saveRunning(records: PreviewRunningRecordV1[]): void;
  /** Null: no record at all. Throws: a record that cannot be read. */
  loadRunning(): PreviewRunningRecordV1[] | null;
  /** `<workspace>/<output>/index.html` is a regular file (no links on the way) changed at or after `since`. */
  outputWritten(workspace: string, output: string, since: number): boolean;
  environment: Readonly<Record<string, string | undefined>>;
  /** Where ended jobs' masked logs are written (best effort). */
  writeLog(name: string, text: string): void;
  log(label: string): void;
  now?(): number;
  timeoutMs?: { install: number; build: number };
  killGraceMs?: number;
  pipeGraceMs?: number;
  trackMs?: number;
}

interface Job {
  readonly key: string;
  readonly projectId: string;
  readonly chatId: string;
  step: PreviewBuildStepV1 | null;
  state: PreviewBuildStateV1;
  /** Lines kept (masked); `base` is the cursor of the first one. */
  lines: string[];
  base: number;
  exitCode: number | null;
  startedAt: number | null;
  endedAt: number | null;
  child: ChildProcess | undefined;
  pid: number | undefined;
  /** Every process seen as part of this job (the leader included). */
  seen: Map<number, string>;
  leaderExited: boolean;
  timers: ReturnType<typeof setTimeout>[];
  tracker: ReturnType<typeof setInterval> | undefined;
  /** Set by a build that succeeded, cleared when another step starts. */
  output: { dir: string; workspaceIdentity: string } | null;
  /** The person asked to stop (or the time ran out) before it ended. */
  stopping: "cancelled" | "timedOut" | null;
  leftovers: number;
  /** The engine's write hold, released once nothing of the job lives. */
  hold: string | null;
  /** This job's own TMPDIR. */
  temp: string | null;
}

/** A start waiting for its plan or the box. */
interface PendingStart { aborted: boolean }

const IDLE_VIEW: PreviewBuildJobViewV1 = { step: null, state: "idle", cursor: 0, lines: [], exitCode: null, outputReady: false, startedAt: null, endedAt: null, leftovers: 0 };

/** How soon a release or hold list that did not reach the engine is tried again. */
const PREVIEW_BUILD_RELEASE_RETRY_MS = 3_000;
/** A record still worth keeping: processes on it, or a group known by its
 * leader alone (a job between its start and its first look). */
const known = (record: PreviewRunningRecordV1): boolean => record.processes.length > 0 || record.leader > 1;
/** Markers kept in place of an earlier run's processes while they cannot be
 * known: the record could not be read, or the process list could not. */
const UNREADABLE = "unreadable";
const UNLISTED = "unlisted";
/** How often main looks again at an earlier app run's build leftovers while
 * the engine still blocks for them (PR #25 review B2). */
const PREVIEW_BUILD_LEFTOVER_RECHECK_MS = 10_000;

export class PreviewBuildManagerV1 {
  readonly #options: PreviewBuildOptionsV1;
  readonly #jobs = new Map<string, Job>();
  readonly #pending = new Map<string, PendingStart>();
  #quitting = false;
  /** Quit preparation in progress: no new start until it is called off. */
  #suspended = false;
  /** Processes an earlier app run left that could not be ended (re-review
   * B3): kept on record, and no build starts while any lives. */
  #orphans: PreviewRunningRecordV1[] = [];
  /** Holds main knows of: hold → task and whether the engine's answer came
   * (`held`) or not yet (`pending`). The engine is the truth (PR #25
   * re-review B1): each new engine gets the held ones to keep and the pending
   * ones to keep only if it already holds them, never to make. */
  readonly #holds = new Map<string, { chatId: string; state: "pending" | "held" }>();
  /** Holds to free by name whose release has had no answer yet (the engine
   * stopped, restarted, or was still checking its storage). Any answer is
   * final (`released` true or false); only no answer is tried again. */
  readonly #unreleased = new Map<string, string>();
  #retry: ReturnType<typeof setTimeout> | undefined;
  #recheck: ReturnType<typeof setTimeout> | undefined;
  /** `recoverLeftovers` has looked at an earlier app run's processes. */
  #leftoversChecked = false;
  /** The record of that run was not there: nothing proves its builds ended
   * (PR #25 re-review B2). Only the person's confirmation clears it. */
  #recordMissing = false;
  /** The engine still blocks for holds it could not confirm. */
  #engineBlocking = false;
  /** Building is off and main has asked the person once this run. */
  #offered = false;

  constructor(options: PreviewBuildOptionsV1) {
    this.#options = options;
  }

  /** Whether every process an earlier app run's build left is proven gone:
   * its record was read (looked at again here when it could not be) and each
   * process is gone; a record not there, unreadable, or a job caught between
   * its start and its record is not proof (PR #25 re-review B2). */
  #leftoversSettled(): boolean {
    if (!this.#leftoversChecked) return false;
    // Looked at first (an unreadable record is read again, which may find
    // it gone), then judged (PR #25 re-review B2: a re-read that finds no
    // record must not pass as settled even once).
    const alive = this.#orphansAlive();
    return !alive && !this.#recordMissing;
  }

  /** The record or the process list could not be read when last looked at. */
  #unreadable(): boolean {
    return this.#orphans.some(record => record.processes.some(entry => entry.started === UNREADABLE || entry.started === UNLISTED));
  }

  /** A (new) engine is ready: it learns main's holds and whether an earlier
   * run's builds are over, then releases that had no answer go again. */
  engineReady(): Promise<void> {
    const sidecar = this.#options.sidecar();
    if (!sidecar) { this.#retryLater(); return Promise.resolve(); }
    const leftoversSettled = this.#leftoversSettled();
    // Something of an earlier run may still write (looked at just now):
    // the engine blocks until main settles it, whatever its own file says.
    const leftoversSuspected = this.#leftoversChecked && this.#orphans.length > 0;
    const list = (state: "pending" | "held") => [...this.#holds].filter(([, hold]) => hold.state === state).map(([holdId, hold]) => ({ holdId, chatId: hold.chatId }));
    return sidecar.previewBuildHolds({ holds: list("held"), pending: list("pending"), leftoversSettled, leftoversSuspected })
      .then(result => {
        this.#engineBlocking = result.blocking;
        if (result.blocking) this.#recheckLeftovers();
        // Building is off here, so no page offers the way out: main asks in
        // its own box, once a window can show it (PR #25 re-review round 4).
        if (result.blocking && !this.#options.enabled && !this.#offered && (this.#options.canAsk?.() ?? true)) {
          this.#offered = true;
          void this.#confirmLeftovers();
        }
        const holds = [...this.#unreleased];
        this.#unreleased.clear();
        for (const [hold, chatId] of holds) this.#sendRelease(hold, chatId);
      }, () => this.#retryLater());
  }

  /** For tests and probes (never IPC): releases still to send, holds known,
   * and whether the engine still blocks for an earlier build. */
  get unreleasedHolds(): string[] { return [...this.#unreleased.keys()]; }
  get heldHolds(): string[] { return [...this.#holds].filter(([, hold]) => hold.state === "held").map(([id]) => id); }
  get pendingHolds(): string[] { return [...this.#holds].filter(([, hold]) => hold.state === "pending").map(([id]) => id); }
  get engineBlocking(): boolean { return this.#engineBlocking; }

  /** Asks the engine for a hold under a name main chose; held only on its
   * answer. No answer: the name is freed by release until one answers. */
  async #reserve(sidecar: PreviewBuildSidecarV1, projectId: string, chatId: string, hold: string): Promise<boolean> {
    this.#holds.set(hold, { chatId, state: "pending" });
    let answer: { holdId: string | null } | null = null;
    try { answer = await sidecar.previewBuildReserve({ projectId, chatId, holdId: hold }); } catch { answer = null; }
    if (answer?.holdId === hold) {
      // A release asked meanwhile (the start was called off) keeps going.
      if (this.#holds.has(hold)) this.#holds.set(hold, { chatId, state: "held" });
      return this.#holds.has(hold);
    }
    if (answer) this.#holds.delete(hold); else this.#releaseHold(hold, chatId);
    return false;
  }

  #releaseHold(hold: string, chatId?: string): void {
    const chat = chatId ?? this.#holds.get(hold)?.chatId;
    this.#holds.delete(hold);
    if (chat !== undefined) this.#sendRelease(hold, chat);
  }

  #sendRelease(hold: string, chatId: string): void {
    const sidecar = this.#options.sidecar();
    if (!sidecar) { this.#keepUnreleased(hold, chatId); return; }
    void sidecar.previewBuildRelease({ holdId: hold, chatId }).catch(() => this.#keepUnreleased(hold, chatId));
  }

  /** Kept for the next ready engine, and tried again shortly: a new engine
   * answers only once its storage check is done. */
  #keepUnreleased(hold: string, chatId: string): void {
    this.#unreleased.set(hold, chatId);
    this.#retryLater();
  }

  #retryLater(): void {
    if (this.#retry) return;
    this.#retry = setTimeout(() => { this.#retry = undefined; void this.engineReady(); }, PREVIEW_BUILD_RELEASE_RETRY_MS);
    (this.#retry as { unref?: () => void }).unref?.();
  }

  /** While the engine blocks for an earlier run's build, look again later
   * (the record read again, each process probed): once they are proven gone
   * the engine lets go. */
  #recheckLeftovers(): void {
    if (this.#recheck) return;
    this.#recheck = setTimeout(() => { this.#recheck = undefined; void this.engineReady(); }, PREVIEW_BUILD_LEFTOVER_RECHECK_MS);
    (this.#recheck as { unref?: () => void }).unref?.();
  }

  /** The person's way out when nothing can prove an earlier build ended (a
   * record lost, a process that cannot be probed): main's own box says what
   * may still write; on yes the earlier record is cleared and the engine is
   * told. */
  async #confirmLeftovers(): Promise<{ confirmed: boolean; unconfirmed: boolean }> {
    const asked = this.#options.confirmLeftovers ? await this.#options.confirmLeftovers() : false;
    if (asked) {
      // Looked at again first (PR #25 re-review round 4): a record that can
      // be read now is read, so the yes never stands in for what it names.
      if (this.#unreadable()) this.#recover();
      // What could not be known goes (a record lost or unreadable, a job
      // caught before its first record); a process or a group (its leader)
      // still recorded is looked at again, and one that lives keeps blocking.
      this.#orphans = this.#orphans.map(record => ({ ...record, processes: record.processes.filter(entry => entry.started !== UNREADABLE && entry.started !== UNLISTED && entry.started !== "starting") }))
        .filter(known);
      this.#recordMissing = false;
      this.#leftoversChecked = true;
      this.#saveRunning();
      this.#options.log("preview build leftovers confirmed gone by the person");
      await this.engineReady();
    }
    return { confirmed: asked, unconfirmed: this.#engineBlocking };
  }

  /** For tests and probes (never IPC): the hold a running job keeps. */
  jobHold(projectId: string, chatId: string): string | null {
    const job = this.#jobs.get(`${projectId}\u0000${chatId}`);
    return job?.state === "running" ? job.hold : null;
  }
  /** For tests and probes (never IPC): the live leaders' ids. */
  get runningPids(): number[] {
    return [...this.#jobs.values()].filter(job => job.state === "running" && job.pid !== undefined).map(job => job.pid!);
  }
  /** For probes (never IPC): every process a running job has shown. */
  seenProcesses(projectId: string, chatId: string): number[] {
    return [...(this.#jobs.get(`${projectId}\u0000${chatId}`)?.seen.keys() ?? [])];
  }

  /** The app starts: processes a job left when the app ended without
   * stopping them are ended, if they are still the same processes. */
  recoverLeftovers(): number {
    const ended = this.#recover();
    // An engine already running learns the outcome now (PR #25 review B2),
    // an unreadable one too: it keeps blocking, and main looks again.
    if (this.#options.sidecar()) void this.engineReady();
    return ended;
  }

  #recover(): number {
    let ended = 0;
    let records: PreviewRunningRecordV1[] | null;
    this.#leftoversChecked = true;
    // Processes already known from an earlier look are never forgotten by
    // looking again (PR #25 re-review B2): a record damaged or gone since
    // proves nothing about them.
    const earlier = this.#orphans.map(record => ({ ...record, processes: record.processes.filter(entry => entry.started !== UNREADABLE && entry.started !== UNLISTED) }))
      .filter(known);
    try { records = this.#options.loadRunning(); } catch {
      // A record that cannot be read may name processes still alive: no
      // build starts until it can be (re-review B3); it is read again on
      // each recheck (PR #25 re-review B2).
      this.#orphans = [...earlier, { leader: 0, processes: [{ pid: 0, started: UNREADABLE }] }];
      this.#options.log("preview build record unreadable");
      return 0;
    }
    // Not there: nothing proves an earlier build ended (PR #25 re-review B2).
    if (records === null) this.#recordMissing = true;
    // What was known and the record no longer names comes along (once).
    const named = new Set((records ?? []).flatMap(record => record.processes.map(entry => `${entry.pid}:${entry.started}`)));
    const leaders = new Set((records ?? []).map(record => record.leader));
    records = [...(records ?? []), ...earlier.map(record => ({ ...record, processes: record.processes.filter(entry => !named.has(`${entry.pid}:${entry.started}`)) }))
      .filter(record => record.processes.length || (record.leader > 1 && !leaders.has(record.leader)))];
    // Nothing to look for: the process list proves nothing either way, and
    // its failure is no sign of a build (PR #25 re-review round 4: no
    // suspicion without anything recorded).
    if (!records.length) {
      this.#orphans = [];
      try { this.#options.saveRunning([]); } catch { /* best effort */ }
      return 0;
    }
    let table: PreviewProcessV1[];
    try { table = this.#options.processes(); } catch {
      // The process list could not be read: nothing is proven gone, and the
      // processes the record names stay on it (PR #25 re-review B2), still
      // to be probed one by one; the list is read again on each look.
      this.#orphans = [...records, { leader: 0, processes: [{ pid: 0, started: UNLISTED }] }];
      this.#options.log("preview build processes unreadable");
      return 0;
    }
    const survivors: PreviewRunningRecordV1[] = [];
    for (const record of records) {
      // A job recorded before its program started, never updated (the app
      // ended in between): which processes it had is unknown.
      if (record.processes.some(entry => entry.started === "starting")) { survivors.push(record); continue; }
      // The group too: members created after the last look have its number.
      // Not when whose the group is cannot be told (no start time on record):
      // nothing of it is signalled (PR #25 re-review round 5).
      const members = this.#unidentified(table, record) ? [] : this.#groupMembers(table, record.leader, record.leaderStarted ?? null);
      const all = new Map(record.processes.map(entry => [entry.pid, entry.started]));
      for (const member of members) all.set(member.pid, member.started);
      const left: { pid: number; started: string }[] = [];
      for (const [pid, started] of all) {
        if (!this.#options.isAlive(pid, started)) continue;
        try { this.#options.killProcess(pid, started, "SIGKILL"); } catch { /* checked below */ }
        if (this.#options.isAlive(pid, started)) left.push({ pid, started }); else ended++;
      }
      // A leader with no start time on record whose number (or group) is in
      // the list now: whose it is cannot be told, so it stays (PR #25
      // re-review round 5), never ended and never taken as gone.
      if (left.length || this.#unidentified(table, record)) survivors.push({ leader: record.leader, ...(record.leaderStarted ? { leaderStarted: record.leaderStarted } : {}), processes: left });
    }
    this.#orphans = survivors;
    // What could not be ended stays on record (re-review B3).
    try { this.#options.saveRunning(survivors); } catch { /* best effort */ }
    if (ended) this.#options.log(`preview build leftovers ended: ${ended}`);
    if (survivors.length) this.#options.log(`preview build leftovers remain: ${survivors.reduce((sum, record) => sum + record.processes.length, 0)}`);
    return ended;
  }

  /** A record's leader has no start time (its first look failed) and that
   * number, or a group of it, is in the list: it may be the job's or a
   * reused number, and nothing tells which (PR #25 re-review round 5). */
  #unidentified(all: PreviewProcessV1[], record: PreviewRunningRecordV1): boolean {
    return record.leaderStarted === undefined && Number.isSafeInteger(record.leader) && record.leader > 1
      && all.some(entry => entry.pid === record.leader || entry.pgid === record.leader);
  }

  /** Processes in group `leader` that are this job's (re-review B3): when
   * the number belongs to another process now (a reused id), none. */
  #groupMembers(all: PreviewProcessV1[], leader: number, leaderStarted: string | null): { pid: number; started: string }[] {
    if (!Number.isSafeInteger(leader) || leader <= 1) return [];
    const owner = all.find(entry => entry.pid === leader);
    if (owner && (leaderStarted === null || owner.started !== leaderStarted)) return owner.started === leaderStarted ? all.filter(entry => entry.pgid === leader) : [];
    return all.filter(entry => entry.pgid === leader);
  }

  /** Orphans of an earlier run still alive (re-checked, record kept current). */
  #orphansAlive(): boolean {
    // Unreadable last time: read again now (PR #25 re-review B2), so a
    // record that became readable lets go without restarting the app.
    if (this.#unreadable()) this.#recover();
    if (!this.#orphans.length) return false;
    if (this.#unreadable() || this.#orphans.some(record => record.processes.some(entry => entry.started === "starting"))) return true;
    // A group is proven ended only from the process list (its members may
    // not be on record, or only its leader is): no list, nothing proven.
    let table: PreviewProcessV1[];
    try { table = this.#options.processes(); } catch { return true; }
    this.#orphans = this.#orphans.map(record => {
      const all = new Map(record.processes.map(entry => [entry.pid, entry.started]));
      // A group whose owner cannot be told keeps the record by its number
      // alone: its members are never put on record as this job's, where a
      // later start would end them (ADE stabilization A follow-up).
      const members = this.#unidentified(table, record) ? [] : this.#groupMembers(table, record.leader, record.leaderStarted ?? null);
      for (const member of members) all.set(member.pid, member.started);
      return { ...record, processes: [...all].filter(([pid, started]) => this.#options.isAlive(pid, started)).map(([pid, started]) => ({ pid, started })) };
    }).filter(record => record.processes.length || this.#unidentified(table, record));
    this.#saveRunning();
    return this.#orphans.length > 0;
  }

  async request(request: PreviewBuildIpcRequestV1): Promise<PreviewBuildIpcResultV1> {
    if (this.#quitting) throw new Error("preview build is closed while the app quits");
    // An earlier run's leftovers can block the engine whether or not this
    // app builds (PR #25 re-review round 4): the person's way out stays open.
    if (request.action === "leftovers") return { action: "leftovers", unconfirmed: this.#engineBlocking };
    if (request.action === "confirmLeftovers") return { action: "confirmLeftovers", ...(await this.#confirmLeftovers()) };
    if (!this.#options.enabled) throw new Error("preview build is not enabled");
    const key = `${request.projectId}\u0000${request.chatId}`;
    switch (request.action) {
      case "plan": return { action: "plan", plan: await this.#planView(request.projectId, request.chatId), job: this.#view(key, Number.MAX_SAFE_INTEGER) };
      case "status": return { action: "status", job: this.#view(key, request.cursor) };
      case "cancel": {
        const pending = this.#pending.get(key);
        if (pending) pending.aborted = true;
        const job = this.#jobs.get(key);
        if (job) this.#stop(job, "cancelled");
        return { action: "cancel", job: this.#view(key, Number.MAX_SAFE_INTEGER) };
      }
      case "start": return this.#start(key, request.projectId, request.chatId, request.step);
    }
  }

  /** The finished build of this task, for the preview (`source: "build"`). */
  buildOutput(projectId: string, chatId: string): { dir: string; workspaceIdentity: string } | null {
    const job = this.#jobs.get(`${projectId}\u0000${chatId}`);
    return job?.state === "succeeded" && job.step === "build" ? job.output : null;
  }

  /** The app page reloaded or its process ended, the window closed: nobody
   * watches the jobs any more, and a box still open is not the person's yes. */
  stopAll(): void {
    for (const pending of this.#pending.values()) pending.aborted = true;
    for (const job of this.#jobs.values()) this.#stop(job, "cancelled");
  }

  /** Quit preparation (an update, say): everything stops and nothing new
   * starts until it is called off (`resume`). */
  suspend(): void {
    this.#suspended = true;
    this.stopAll();
  }
  resume(): void { if (!this.#quitting) this.#suspended = false; }

  /** Quitting: every job's group and seen process is killed now. */
  shutdown(): void {
    this.#quitting = true;
    for (const pending of this.#pending.values()) pending.aborted = true;
    for (const job of this.#jobs.values()) {
      if (job.state !== "running") continue;
      job.stopping ??= "cancelled";
      this.#kill(job, "SIGKILL");
    }
  }

  async #plan(projectId: string, chatId: string): Promise<PreviewBuildPlanResultV1 | null> {
    const sidecar = this.#options.sidecar();
    if (!sidecar) return null;
    try { return await sidecar.previewBuildPlan({ projectId, chatId }); } catch { return null; }
  }

  async #planView(projectId: string, chatId: string): Promise<PreviewBuildPlanViewV1> {
    const plan = await this.#plan(projectId, chatId);
    if (!plan) return { refusal: "unavailable", installCommand: null, buildCommand: null, needsInstall: false, outputDir: null };
    if (plan.refusal !== null || !plan.packageManager) return { refusal: plan.refusal ?? "unavailable", installCommand: null, buildCommand: null, needsInstall: false, outputDir: null };
    const tools = this.#options.findTools(plan.packageManager);
    return {
      refusal: tools ? null : "toolMissing",
      installCommand: previewBuildCommandLine(plan.packageManager, "install", plan.lockfile, plan.yarnBerry),
      buildCommand: previewBuildCommandLine(plan.packageManager, "build", plan.lockfile, plan.yarnBerry),
      needsInstall: plan.needsInstall,
      outputDir: plan.outputDir,
    };
  }

  /** Everything the box shows, made from one plan and one tool lookup
   * (re-review B1): every input file and its hash (what the fingerprint
   * stands for), the folder and its identity, the commands and scripts, the
   * packages, the program, the person's settings files, and where the job
   * may write and what it may never touch (the sandbox's own lists). */
  #consent(step: PreviewBuildStepV1, shown: { plan: PreviewBuildPlanResultV1; tools: PreviewBuildToolsV1; places: PreviewBuildPlacesV1 }, changed: boolean): PreviewBuildConsentV1 {
    const { plan, tools, places } = shown;
    return {
      step, changed, command: previewBuildCommandLine(plan.packageManager!, step, plan.lockfile, plan.yarnBerry), program: tools.program,
      folder: plan.workspacePath!, folderIdentity: plan.folderIdentity ?? "", buildScript: step === "build" ? plan.buildScript : null,
      hooks: step === "build" ? plan.buildHooks ?? [] : [],
      dependencies: plan.dependencies ?? [], dependencyCount: plan.dependencyCount ?? 0,
      inputs: plan.inputs ?? [], userConfigs: tools.userConfigs, caches: places.caches, hidden: places.hidden,
    };
  }

  /** What the person saw is still what would run: the same box, word for
   * word (everything it shows), the same fingerprint and the same tools. */
  #same(step: PreviewBuildStepV1, a: { plan: PreviewBuildPlanResultV1; tools: PreviewBuildToolsV1; places: PreviewBuildPlacesV1 }, b: { plan: PreviewBuildPlanResultV1; tools: PreviewBuildToolsV1; places: PreviewBuildPlacesV1 }): boolean {
    return JSON.stringify(this.#consent(step, a, false)) === JSON.stringify(this.#consent(step, b, false))
      && a.plan.fingerprint === b.plan.fingerprint && a.plan.workspaceIdentity === b.plan.workspaceIdentity && a.plan.worktreeId === b.plan.worktreeId
      && a.plan.needsInstall === b.plan.needsInstall && a.tools.identity === b.tools.identity;
  }

  async #start(key: string, projectId: string, chatId: string, step: PreviewBuildStepV1): Promise<PreviewBuildIpcResultV1> {
    const answer = (outcome: PreviewBuildStartOutcomeV1, cursor = Number.MAX_SAFE_INTEGER) => ({ action: "start" as const, outcome, job: this.#view(key, cursor) });
    if (this.#suspended) return answer("refused");
    const busy = () => this.#pending.has(key) || this.#jobs.get(key)?.state === "running" || this.#running() >= PREVIEW_BUILD_MAX_RUNNING;
    if (busy()) return answer("busy");
    // An earlier job's processes still alive: this task waits for them.
    const earlier = this.#jobs.get(key);
    if (earlier && earlier.leftovers > 0) {
      earlier.leftovers = [...earlier.seen].filter(([pid, started]) => this.#options.isAlive(pid, started)).length;
      if (earlier.leftovers > 0) return answer("leftovers");
      this.#release(earlier);
      this.#saveRunning();
    }
    if (this.#orphansAlive()) return answer("leftovers");
    const pending: PendingStart = { aborted: false };
    this.#pending.set(key, pending);
    try {
      const read = async () => {
        const plan = await this.#plan(projectId, chatId);
        if (!plan || plan.refusal !== null || !plan.packageManager || !plan.workspacePath || !plan.outputDir || !plan.fingerprint) return null;
        // Building needs the packages first (the page offers installing).
        if (step === "build" && plan.needsInstall) return null;
        const tools = this.#options.findTools(plan.packageManager);
        if (!tools || !this.#options.isWorkspaceFolder(plan.workspacePath)) return null;
        return { plan, tools, places: this.#options.places(step, plan.packageManager, plan.yarnBerry) };
      };
      let shown = await read();
      if (pending.aborted) return answer("cancelled");
      if (!shown) return answer("refused");
      if (!(await this.#options.confirm(this.#consent(step, shown, false)))) return answer(pending.aborted ? "cancelled" : "declined");
      // The engine's write hold first (re-review: the team and the build
      // never write the workspace together), then, right before starting,
      // the same box as shown (B1). What changed is shown again; nothing
      // runs on the old yes.
      if (pending.aborted || this.#suspended || this.#quitting) return answer("cancelled");
      const sidecar = this.#options.sidecar();
      if (!sidecar) return answer("busy");
      // Main names the hold (PR #25 review B1): an answer lost on the way
      // back still leaves a name to release; held only on the engine's answer.
      const hold = this.#options.newHoldId?.() ?? `pbh_${randomUUID().replace(/-/g, "")}`;
      if (!(await this.#reserve(sidecar, projectId, chatId, hold))) return answer("busy");
      let handed = false;
      try {
        for (let asked = 1; ; asked++) {
          if (pending.aborted || this.#suspended || this.#quitting) return answer("cancelled");
          const now = await read();
          if (pending.aborted || this.#suspended || this.#quitting) return answer("cancelled");
          if (!now) return answer("refused");
          if (this.#same(step, shown, now)) { shown = now; break; }
          if (asked >= 3) return answer("changed");
          shown = now;
          if (!(await this.#options.confirm(this.#consent(step, shown, true)))) return answer(pending.aborted ? "cancelled" : "changed");
        }
        if (this.#jobs.get(key)?.state === "running" || this.#running() >= PREVIEW_BUILD_MAX_RUNNING) return answer("busy");
        const args = previewBuildArgs(shown.plan.packageManager!, step, shown.plan.lockfile, shown.plan.yarnBerry);
        let temp: string;
        try { temp = this.#options.makeTemp(); } catch { return answer("refused"); }
        const confined = this.#options.confine(step, shown.plan.workspacePath!, temp, shown.places, shown.tools.program, args);
        if (!confined) { this.#options.removeTemp(temp); return answer("refused"); }
        const base = this.#run(key, projectId, chatId, step, shown.tools, args, confined, shown.plan, hold, temp);
        handed = true;
        return answer("started", base);
      } finally {
        if (!handed) this.#releaseHold(hold, chatId);
      }
    } finally {
      if (this.#pending.get(key) === pending) this.#pending.delete(key);
    }
  }

  #running(): number { return [...this.#jobs.values()].filter(job => job.state === "running").length; }

  /** Starts the job; its first cursor (the command line). */
  #run(key: string, projectId: string, chatId: string, step: PreviewBuildStepV1, tools: PreviewBuildToolsV1, args: string[], confined: { program: string; args: string[] }, plan: PreviewBuildPlanResultV1, hold: string, temp: string): number {
    const now = this.#options.now ?? Date.now;
    const previous = this.#jobs.get(key);
    const job: Job = {
      key, projectId, chatId, step, state: "running", lines: [], base: (previous?.base ?? 0) + (previous?.lines.length ?? 0),
      exitCode: null, startedAt: now(), endedAt: null, child: undefined, pid: undefined, seen: new Map(), leaderExited: false,
      timers: [], tracker: undefined, output: null, stopping: null, leftovers: 0, hold, temp,
    };
    this.#jobs.set(key, job);
    this.#append(job, `$ ${[plan.packageManager, ...args].join(" ")}`);
    // On record before anything runs (PR #25 re-review B2); unrecorded, it does not run.
    if (!this.#saveRunning()) {
      this.#append(job, "could not record the build before starting it");
      this.#finish(job, null);
      return job.base;
    }
    let child: ChildProcess;
    try {
      child = this.#options.spawn(confined.program, confined.args, {
        cwd: plan.workspacePath!,
        // Its own temporary folder (re-review B2): the sandbox writes nowhere else outside the workspace and caches.
        env: { ...previewBuildEnvironment(this.#options.environment, tools.pathDirs), TMPDIR: temp, TMP: temp, TEMP: temp },
        // Its own session and process group: ending it ends what it started.
        detached: process.platform !== "win32",
        stdio: ["ignore", "pipe", "pipe"],
        shell: false,
        windowsHide: true,
      });
    } catch {
      this.#append(job, "could not start the build program");
      this.#finish(job, null);
      return job.base;
    }
    job.child = child;
    job.pid = child.pid;
    this.#options.log(`preview ${step} started`);
    this.#track(job);
    job.tracker = setInterval(() => this.#track(job), this.#options.trackMs ?? PREVIEW_BUILD_TRACK_MS);
    job.tracker.unref?.();
    const streams = [child.stdout, child.stderr].map(stream => ({ stream, split: new PreviewLineSplitter(), mask: new PreviewLogMasker() }));
    for (const { stream, split, mask } of streams) {
      stream?.setEncoding("utf8");
      stream?.on("data", (chunk: string) => { if (job.state === "running") for (const line of split.push(chunk)) this.#append(job, mask.line(line)); });
    }
    const flush = () => { for (const { split, mask } of streams) for (const line of split.flush()) this.#append(job, mask.line(line)); };
    child.on("error", () => {
      if (job.state !== "running" || job.leaderExited) return;
      job.leaderExited = true;
      this.#append(job, "could not start the build program");
      this.#finish(job, null);
    });
    let code: number | null = null;
    let closed = false;
    let settled = false;
    const settle = () => {
      if (job.state !== "running" || settled) return;
      settled = true;
      flush();
      // Whatever the leader left behind ends with it.
      this.#track(job);
      this.#kill(job, "SIGKILL");
      this.#later(job, 300, () => this.#done(job, code, plan));
    };
    child.on("exit", (exitCode: number | null) => {
      job.leaderExited = true;
      code = exitCode;
      // A descendant may keep the pipes open: the job ends without them.
      this.#later(job, this.#options.pipeGraceMs ?? PREVIEW_BUILD_PIPE_GRACE_MS, () => {
        if (closed) return;
        for (const { stream } of streams) stream?.destroy();
        settle();
      });
    });
    child.on("close", (exitCode: number | null) => {
      closed = true;
      job.leaderExited = true;
      code ??= exitCode;
      settle();
    });
    const limits = this.#options.timeoutMs ?? { install: PREVIEW_INSTALL_TIMEOUT_MS, build: PREVIEW_BUILD_TIMEOUT_MS };
    this.#later(job, step === "install" ? limits.install : limits.build, () => this.#stop(job, "timedOut"));
    return job.base;
  }

  #later(job: Job, ms: number, run: () => void): void {
    const timer = setTimeout(run, ms);
    timer.unref?.();
    job.timers.push(timer);
  }

  /** Looks for the job's processes: its group, and every descendant of a
   * process already seen (also one that left the group or session). */
  #track(job: Job): void {
    if (job.pid === undefined) return;
    let all: PreviewProcessV1[];
    try { all = this.#options.processes(); } catch { return; }
    const byPid = new Map(all.map(entry => [entry.pid, entry]));
    if (!job.seen.has(job.pid) && byPid.has(job.pid)) job.seen.set(job.pid, byPid.get(job.pid)!.started);
    let grew = true;
    while (grew) {
      grew = false;
      for (const entry of all) {
        if (job.seen.has(entry.pid)) continue;
        const parentSeen = job.seen.get(entry.ppid);
        const parent = byPid.get(entry.ppid);
        if (entry.pgid === job.pid || (parentSeen !== undefined && parent?.started === parentSeen)) {
          job.seen.set(entry.pid, entry.started);
          grew = true;
        }
      }
    }
    this.#saveRunning();
  }

  /** Writes the record; false when it could not be written. */
  #saveRunning(): boolean {
    // An earlier record that could not be read is never overwritten: it is
    // read again on each recheck (PR #25 re-review B2). No build starts meanwhile.
    if (this.#unreadable()) return false;
    const records = [...this.#jobs.values()].filter(job => job.state === "running" || job.leftovers > 0)
      .map(job => job.pid === undefined && job.state === "running"
        // Recorded before its program starts (PR #25 re-review B2): an app
        // that ends before the next record leaves proof of a job, not none.
        ? { leader: 0, processes: [{ pid: 0, started: "starting" }] }
        : { leader: job.pid ?? 0, ...(job.pid !== undefined && job.seen.has(job.pid) ? { leaderStarted: job.seen.get(job.pid)! } : {}),
          processes: [...job.seen].map(([pid, started]) => ({ pid, started })) });
    // Orphans of an earlier run stay on record until they are gone (re-review B3).
    try { this.#options.saveRunning([...this.#orphans, ...records]); return true; } catch { return false; }
  }

  /** The group number is still this job's (re-review B3): its leader is
   * the same process, or gone (then only the job's own members carry it). */
  #groupIsOurs(job: Job): boolean {
    if (job.pid === undefined) return false;
    let all: PreviewProcessV1[];
    try { all = this.#options.processes(); } catch { return false; }
    const owner = all.find(entry => entry.pid === job.pid);
    return !owner || owner.started === job.seen.get(job.pid);
  }

  /** The engine's hold and the job's temporary folder go once nothing of it lives. */
  #release(job: Job): void {
    if (job.hold) {
      const hold = job.hold;
      job.hold = null;
      this.#releaseHold(hold, job.chatId);
    }
    if (job.temp) {
      const temp = job.temp;
      job.temp = null;
      try { this.#options.removeTemp(temp); } catch { /* best effort */ }
    }
  }

  /** Signals the job's group and every process seen (still the same one). */
  #kill(job: Job, signal: NodeJS.Signals): void {
    if (job.pid !== undefined && this.#groupIsOurs(job)) { try { this.#options.killGroup(job.pid, signal); } catch { /* gone */ } }
    for (const [pid, started] of job.seen) {
      if (pid === job.pid && signal !== "SIGKILL") continue;
      try { this.#options.killProcess(pid, started, signal); } catch { /* gone */ }
    }
  }

  #stop(job: Job, why: "cancelled" | "timedOut"): void {
    if (job.state !== "running" || job.stopping) return;
    job.stopping = why;
    if (job.pid === undefined) { this.#finish(job, null); return; }
    this.#track(job);
    this.#kill(job, "SIGTERM");
    const grace = this.#options.killGraceMs ?? PREVIEW_BUILD_KILL_GRACE_MS;
    this.#later(job, grace, () => { this.#track(job); this.#kill(job, "SIGKILL"); });
    // However it ends, it is not "running" for ever: the leader was killed.
    this.#later(job, grace + (this.#options.pipeGraceMs ?? PREVIEW_BUILD_PIPE_GRACE_MS) + 1_000, () => {
      if (job.state !== "running") return;
      for (const stream of [job.child?.stdout, job.child?.stderr]) stream?.destroy();
      this.#done(job, null, null);
    });
  }

  /** The leader ended: was it a real result? */
  #done(job: Job, code: number | null, plan: PreviewBuildPlanResultV1 | null): void {
    if (job.state !== "running") return;
    if (code !== 0 || job.stopping || !plan) { this.#finish(job, code); return; }
    // Done only if it wrote what is shown and nothing Git would record (I1·I2).
    const startedAt = job.startedAt ?? 0;
    void this.#plan(job.projectId, job.chatId).then(after => {
      if (job.state !== "running") return;
      if (!after || after.refusal === "dependenciesNotIgnored" || after.refusal === "outputNotIgnored") {
        this.#append(job, "결과 일부가 작업 기록에 섞일 수 있어 결과로 쓰지 않았어요 (Git 무시 아님).");
        this.#finish(job, code, "failed");
        return;
      }
      if (job.step === "build" && (after.workspaceIdentity !== plan.workspaceIdentity || !this.#options.outputWritten(plan.workspacePath!, plan.outputDir!, startedAt - 2_000))) {
        this.#append(job, `빌드가 ${plan.outputDir}/index.html 을 새로 만들지 않았어요.`);
        this.#finish(job, code, "failed");
        return;
      }
      if (job.step === "build") job.output = { dir: plan.outputDir!, workspaceIdentity: plan.workspaceIdentity };
      this.#finish(job, code);
    });
  }

  #finish(job: Job, code: number | null, state?: PreviewBuildStateV1): void {
    if (job.state !== "running") return;
    for (const timer of job.timers) clearTimeout(timer);
    job.timers = [];
    clearInterval(job.tracker);
    job.tracker = undefined;
    job.exitCode = code;
    job.endedAt = (this.#options.now ?? Date.now)();
    job.state = state ?? job.stopping ?? (code === 0 ? "succeeded" : "failed");
    job.child = undefined;
    job.leftovers = [...job.seen].filter(([pid, started]) => this.#options.isAlive(pid, started)).length;
    if (job.leftovers > 0) {
      // One last try; what still lives is told and blocks this task (B3).
      this.#kill(job, "SIGKILL");
      job.leftovers = [...job.seen].filter(([pid, started]) => this.#options.isAlive(pid, started)).length;
      if (job.leftovers > 0) this.#append(job, `끝나지 않은 프로그램 ${job.leftovers}개가 남아 있어요. 다시 빌드하기 전에 앱을 다시 시작해 주세요.`);
    }
    // The workspace stays held (no team run, no save) while anything of the
    // job may still write there (re-review: reservation).
    if (job.leftovers === 0) this.#release(job);
    this.#saveRunning();
    this.#options.log(`preview ${job.step} ${job.state}`);
    try { this.#options.writeLog(previewBuildLogName(job.projectId, job.chatId), `${job.lines.join("\n")}\n`); } catch { /* best effort */ }
  }

  #append(job: Job, line: string): void {
    job.lines.push(line);
    if (job.lines.length > PREVIEW_BUILD_LOG_MAX_LINES_V1) {
      const drop = job.lines.length - PREVIEW_BUILD_LOG_MAX_LINES_V1;
      job.lines.splice(0, drop);
      job.base += drop;
    }
  }

  #view(key: string, cursor: number): PreviewBuildJobViewV1 {
    const job = this.#jobs.get(key);
    if (!job) return { ...IDLE_VIEW };
    const end = job.base + job.lines.length;
    const from = Math.max(job.base, Math.min(cursor, end));
    return {
      step: job.step, state: job.state, cursor: end, lines: job.lines.slice(from - job.base),
      exitCode: job.exitCode, outputReady: job.state === "succeeded" && job.step === "build" && job.output !== null,
      startedAt: job.startedAt, endedAt: job.endedAt, leftovers: job.leftovers,
    };
  }
}
