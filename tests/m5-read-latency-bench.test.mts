// The read-latency bench's folder and judging rules (PR #28 reviews B1, r2,
// r3, B2, I2): a run never deletes or overwrites a path it was given (it works
// in a folder it makes with mkdtemp and deletes only that), the seed folder,
// its mark and the result files are only ever created new (an existing file
// or a planted link fails them), its seed processes get no inherited Git
// repository variables, and a run that did not hold its load does not count.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import {
  SEED_MARK, createSeedFolder, inWorkFolder, judgeReport, resultFiles, seedChildEnv, writeNew,
} from "../scripts/m5-read-latency-bench.mjs";

const scratch = () => fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "elsecrew-bench-test-")));
const plan = { schema: 1, rounds: 1, tasks: Array.from({ length: 5 }, (_, i) => ({ chatId: `chat_${i}` })), ledger: { events: 1 } };
const dirLink = (target: string, link: string) => fs.symlinkSync(target, link, process.platform === "win32" ? "junction" : "dir");
const fileLinks = process.platform === "win32" && "file links need extra rights on Windows";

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

test("review r3 (1): a folder swapped in at a user path while a run works is never deleted", async () => {
  const root = scratch();
  const user = path.join(root, "results");
  fs.mkdirSync(user);
  fs.writeFileSync(path.join(user, "keep.txt"), "keep");
  let work = "";
  await inWorkFolder(async folder => {
    work = folder;
    const seed = createSeedFolder(path.join(folder, "seed"));
    fs.writeFileSync(path.join(seed, "seed.json"), JSON.stringify(plan));
    // Meanwhile someone moves the user's folder away and puts another there.
    fs.renameSync(user, `${user}.moved`);
    fs.mkdirSync(user);
    fs.writeFileSync(path.join(user, "keep.txt"), "other keep");
    writeNew(path.join(user, "result.json"), "{}");
  }, root);
  assert.equal(fs.existsSync(work), false, "the run's own folder is gone");
  assert.equal(fs.readFileSync(path.join(user, "keep.txt"), "utf8"), "other keep");
  assert.equal(fs.readFileSync(path.join(`${user}.moved`, "keep.txt"), "utf8"), "keep");
  assert.deepEqual(fs.readdirSync(root).sort(), ["results", "results.moved"]);
  fs.rmSync(root, { recursive: true });
});

test("review r3 (2): a mark link planted between creating the seed folder and marking it is not written through", { skip: fileLinks }, () => {
  const root = scratch();
  const outside = path.join(root, "outside.txt");
  fs.writeFileSync(outside, "outside");
  const seed = createSeedFolder(path.join(root, "seed"));
  fs.symlinkSync(outside, path.join(seed, SEED_MARK));
  assert.throws(() => writeNew(path.join(seed, SEED_MARK), "mark"), /EEXIST/);
  assert.equal(fs.readFileSync(outside, "utf8"), "outside");
  // A dangling link is not followed either.
  fs.rmSync(outside);
  assert.throws(() => writeNew(path.join(seed, SEED_MARK), "mark"), /EEXIST/);
  assert.equal(fs.existsSync(outside), false);
  fs.rmSync(root, { recursive: true });
});

test("review r3: the seed folder is only ever created new: an existing folder, an empty one, a link or a missing parent fail", () => {
  const root = scratch();
  const full = path.join(root, "full");
  fs.mkdirSync(full);
  fs.writeFileSync(path.join(full, "keep.txt"), "keep");
  const empty = path.join(root, "empty");
  fs.mkdirSync(empty);
  const real = path.join(root, "real");
  fs.mkdirSync(real);
  dirLink(real, path.join(root, "link"));
  for (const target of [full, empty, path.join(root, "link")]) assert.throws(() => createSeedFolder(target), /EEXIST/);
  assert.throws(() => createSeedFolder(path.join(root, "missing", "seed")), /ENOENT/);
  assert.equal(fs.readFileSync(path.join(full, "keep.txt"), "utf8"), "keep");
  assert.deepEqual(fs.readdirSync(empty), []);
  assert.deepEqual(fs.readdirSync(real), []);
  fs.rmSync(root, { recursive: true });
});

test("review r3: result files are created new; an existing result or timing file stops the run before it starts", () => {
  const root = scratch();
  const out = path.join(root, "run.json");
  fs.writeFileSync(out, "earlier");
  assert.throws(() => resultFiles(out), /exists; choose a new --out/);
  fs.writeFileSync(path.join(root, "run2-timing.jsonl"), "earlier");
  assert.throws(() => resultFiles(path.join(root, "run2.json")), /exists/);
  assert.deepEqual(resultFiles(path.join(root, "run3.json")), { out: path.join(root, "run3.json"), timing: path.join(root, "run3-timing.jsonl") });
  assert.throws(() => writeNew(out, "new"), /EEXIST/);
  assert.equal(fs.readFileSync(out, "utf8"), "earlier");
  fs.rmSync(root, { recursive: true });
});

test("review r3: the work folder is deleted even when the run fails, and nothing beside it", async () => {
  const root = scratch();
  fs.writeFileSync(path.join(root, "keep.txt"), "keep");
  let work = "";
  await assert.rejects(inWorkFolder(async folder => { work = folder; fs.writeFileSync(path.join(folder, "x"), "x"); throw new Error("boom"); }, root), /boom/);
  assert.equal(fs.existsSync(work), false);
  assert.deepEqual(fs.readdirSync(root), ["keep.txt"]);
  fs.rmSync(root, { recursive: true });
});

test("review minor: seed paths are canonical (macOS /tmp is /private/tmp)", { skip: process.platform !== "darwin" && "macOS path" }, () => {
  const dir = `/tmp/elsecrew-bench-canonical-${process.pid}-${Date.now()}`;
  assert.equal(createSeedFolder(dir), `/private${dir}`);
  fs.rmdirSync(dir);
});
