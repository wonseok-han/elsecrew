// The read-latency bench's folder and judging rules (PR #28 review): it never
// deletes a folder it did not make, its seed processes get no inherited Git
// repository variables, paths are canonical, and a run that did not hold its
// load does not count.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import {
  SEED_MARK, canonicalTarget, finishSeed, judgeReport, prepareSeedTarget, readPristine, restoreSeed, seedChildEnv,
} from "../scripts/m5-read-latency-bench.mjs";

const scratch = () => fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "elsecrew-bench-test-")));
const plan = { schema: 1, rounds: 1, tasks: Array.from({ length: 5 }, (_, i) => ({ chatId: `chat_${i}` })), ledger: { events: 1 } };

function madeSeed(root: string) {
  const dir = prepareSeedTarget(path.join(root, "seed"));
  fs.writeFileSync(path.join(dir, "seed.json"), JSON.stringify(plan));
  fs.mkdirSync(path.join(dir, "engine"));
  fs.writeFileSync(path.join(dir, "engine", "db"), "pristine");
  finishSeed(dir);
  return dir;
}

test("review B1: a run never deletes a folder the tool did not mark, even beside a .pristine folder", () => {
  const root = scratch();
  const data = path.join(root, "data");
  fs.mkdirSync(path.join(data));
  fs.writeFileSync(path.join(data, "keep.txt"), "keep");
  fs.mkdirSync(`${data}.pristine`);
  fs.writeFileSync(path.join(`${data}.pristine`, "backup.txt"), "backup");
  assert.throws(() => restoreSeed(data), /not a seed this tool made/);
  assert.equal(fs.readFileSync(path.join(data, "keep.txt"), "utf8"), "keep");
  // A real pristine seed, but a target that is someone else's folder.
  const seed = madeSeed(root);
  fs.rmSync(seed, { recursive: true });
  fs.mkdirSync(seed);
  fs.writeFileSync(path.join(seed, "keep.txt"), "keep");
  assert.throws(() => restoreSeed(seed), /not this tool's seed; nothing was deleted/);
  assert.equal(fs.readFileSync(path.join(seed, "keep.txt"), "utf8"), "keep");
  fs.rmSync(root, { recursive: true });
});

test("review B1: --make-seed refuses a non-empty target and an existing .pristine without touching them", () => {
  const root = scratch();
  const target = path.join(root, "seed");
  fs.mkdirSync(`${target}.pristine`);
  fs.writeFileSync(path.join(`${target}.pristine`, "backup.txt"), "backup");
  assert.throws(() => prepareSeedTarget(target), /\.pristine exists/);
  assert.equal(fs.readFileSync(path.join(`${target}.pristine`, "backup.txt"), "utf8"), "backup");
  const full = path.join(root, "full");
  fs.mkdirSync(full);
  fs.writeFileSync(path.join(full, "keep.txt"), "keep");
  assert.throws(() => prepareSeedTarget(full), /must be empty or missing/);
  assert.ok(fs.existsSync(path.join(full, "keep.txt")));
  fs.rmSync(root, { recursive: true });
});

test("review B1: the tool's own seed is checked first and then restored from its pristine copy", () => {
  const root = scratch();
  const seed = madeSeed(root);
  fs.writeFileSync(path.join(seed, "engine", "db"), "changed by a run");
  const restored = restoreSeed(seed);
  assert.equal(restored.dir, seed);
  assert.deepEqual(restored.plan, plan);
  assert.equal(fs.readFileSync(path.join(seed, "engine", "db"), "utf8"), "pristine");
  assert.ok(fs.existsSync(path.join(seed, SEED_MARK)));
  // A pristine copy whose plan is not a seed plan is refused before deletion.
  fs.writeFileSync(path.join(`${seed}.pristine`, "seed.json"), JSON.stringify({ schema: 1, rounds: 2, tasks: [] }));
  assert.throws(() => readPristine(seed), /not a read-latency seed plan/);
  assert.equal(fs.readFileSync(path.join(seed, "engine", "db"), "utf8"), "pristine");
  fs.rmSync(root, { recursive: true });
});

test("review minor: seed paths are canonical (macOS /tmp is /private/tmp)", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "elsecrew-bench-link-"));
  const link = `${root}-link`;
  // A junction on Windows: a symbolic link there needs extra rights.
  fs.symlinkSync(root, link, process.platform === "win32" ? "junction" : "dir");
  assert.equal(canonicalTarget(path.join(link, "seed")), path.join(fs.realpathSync(root), "seed"));
  if (process.platform === "darwin") assert.equal(canonicalTarget("/tmp/elsecrew-seed"), "/private/tmp/elsecrew-seed");
  try { fs.unlinkSync(link); } catch { fs.rmdirSync(link); }
  fs.rmSync(root, { recursive: true });
});

test("review B2: the seed's processes get no inherited Git repository variables", () => {
  const env = seedChildEnv({ PATH: "/usr/bin", HOME: "/home/x", GIT_DIR: "/other/.git", GIT_WORK_TREE: "/other", GIT_INDEX_FILE: "/other/.git/index", GIT_COMMON_DIR: "/other/.git", git_object_directory: "/o", GIT_CONFIG_GLOBAL: "/c" });
  assert.deepEqual(env, { PATH: "/usr/bin", HOME: "/home/x" });
});

test("review I2: a run whose starts were refused, whose warm run ended or with too few samples does not count", () => {
  const reads = (condition: string, n: number) => ["file:read", "approval:list", "getChat"].flatMap(label =>
    Array.from({ length: n }, () => ({ condition, label, loaded: true, ok: true, totalMs: 10 })));
  const good = () => ({
    status: "DONE",
    rounds: [{ warmHeld: true, warmStillRunning: true, starts: Array.from({ length: 4 }, () => ({ ok: true })) }],
    measurements: [...reads("warm", 5), ...reads("starting", 5), ...reads("running", 5)],
  });
  assert.deepEqual(judgeReport(good(), plan), []);
  const refused = good();
  refused.rounds[0].starts = Array.from({ length: 4 }, () => ({ ok: false }));
  assert.match(judgeReport(refused, plan).join(";"), /0 of 4 starts accepted/);
  const ended = good();
  ended.rounds[0].warmStillRunning = false;
  assert.match(judgeReport(ended, plan).join(";"), /warm run did not hold/);
  const thin = good();
  thin.measurements = [...reads("warm", 5), ...reads("starting", 2), ...reads("running", 5)];
  assert.match(judgeReport(thin, plan).join(";"), /starting file:read: 2 samples/);
  const missing = good();
  missing.rounds = [];
  assert.match(judgeReport(missing, plan).join(";"), /0 of 1 rounds/);
});

// PR #28 re-review: links never lead the tool to delete or copy someone else's folder.
const dirLink = (target: string, link: string) => fs.symlinkSync(target, link, process.platform === "win32" ? "junction" : "dir");

test("re-review 1: a .pristine that is a link to the seed itself is refused and the seed is kept", () => {
  const root = scratch();
  const seed = madeSeed(root);
  fs.writeFileSync(path.join(seed, "keep.txt"), "keep");
  fs.rmSync(`${seed}.pristine`, { recursive: true });
  dirLink(seed, `${seed}.pristine`);
  assert.throws(() => restoreSeed(seed), /symbolic link; refused/);
  assert.equal(fs.readFileSync(path.join(seed, "keep.txt"), "utf8"), "keep");
  assert.ok(fs.existsSync(path.join(seed, "seed.json")));
  fs.rmSync(root, { recursive: true });
});

test("re-review 2: a mark that is a link to another seed's mark does not make a folder deletable", { skip: process.platform === "win32" && "file links need extra rights on Windows" }, () => {
  const root = scratch();
  const seed = madeSeed(root);
  fs.rmSync(seed, { recursive: true });
  fs.mkdirSync(seed);
  fs.writeFileSync(path.join(seed, "keep.txt"), "keep");
  fs.symlinkSync(path.join(`${seed}.pristine`, SEED_MARK), path.join(seed, SEED_MARK));
  assert.throws(() => restoreSeed(seed), /not this tool's seed; nothing was deleted/);
  assert.equal(fs.readFileSync(path.join(seed, "keep.txt"), "utf8"), "keep");
  fs.rmSync(root, { recursive: true });
});

test("re-review 3: --make-seed refuses a seed path that is a link, so no backup is a copy of a link", () => {
  const root = scratch();
  const real = path.join(root, "real");
  fs.mkdirSync(real);
  dirLink(real, path.join(root, "seed"));
  assert.throws(() => prepareSeedTarget(path.join(root, "seed")), /symbolic link; refused/);
  assert.throws(() => finishSeed(path.join(root, "seed")), /symbolic link; refused/);
  assert.equal(fs.existsSync(path.join(root, "seed.pristine")), false);
  assert.deepEqual(fs.readdirSync(real), []);
  fs.rmSync(root, { recursive: true });
});
