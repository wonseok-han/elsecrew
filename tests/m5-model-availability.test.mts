import assert from "node:assert/strict";
import test from "node:test";

import { connectedOf, modelListState, newTaskStartCheck } from "../src/m5/model-availability.ts";
import { withRecommendedModels } from "../src/m5/model-catalog.ts";

const both = { codex: true, "claude-code": true } as const;
const none = { codex: false, "claude-code": false } as const;

test("a connection is unknown until read; an unreadable list leaves the decision to the engine", () => {
  assert.equal(connectedOf(null, "codex"), null);
  assert.equal(connectedOf(none, "codex"), false);
  assert.equal(connectedOf({ codex: true, "claude-code": false }, "claude-code"), false);
  assert.equal(connectedOf(both, "claude-code"), true);
  assert.equal(connectedOf("unavailable", "codex"), true);
});

test("the model list shows one state: not connected, loading, failed, empty or ready", () => {
  const models = [{ modelSelector: "a" }];
  assert.equal(modelListState({ connected: null, loading: false, failed: false, models: undefined }), "checking");
  // Not connected wins over anything a remembered list or an old failure says.
  assert.equal(modelListState({ connected: false, loading: false, failed: true, models }), "notConnected");
  assert.equal(modelListState({ connected: true, loading: true, failed: false, models: undefined }), "loading");
  assert.equal(modelListState({ connected: true, loading: false, failed: false, models: undefined }), "loading");
  assert.equal(modelListState({ connected: true, loading: false, failed: true, models: undefined }), "failed");
  // A failed refresh says so, and the list already shown stays usable.
  assert.equal(modelListState({ connected: true, loading: false, failed: true, models }), "failed");
  assert.equal(modelListState({ connected: true, loading: true, failed: true, models }), "ready");
  assert.equal(modelListState({ connected: true, loading: false, failed: false, models: [] }), "empty");
  assert.equal(modelListState({ connected: true, loading: false, failed: false, models }), "ready");
});

const team = [
  { roleId: "coordinator", runtime: "codex" as const, modelSelector: "gpt" },
  { roleId: "planning", runtime: "codex" as const, modelSelector: "" },
  { roleId: "coding", runtime: "claude-code" as const, modelSelector: "opus" },
];
const usable = (role: { modelSelector: string }) => Boolean(role.modelSelector);

test("a new task names the real reason it cannot start: an agent that is not connected", () => {
  const check = newTaskStartCheck(team, { codex: false, "claude-code": true }, usable, false);
  assert.deepEqual(check.notConnected, { runtimes: ["codex"], roleIds: ["coordinator", "planning"], blocking: true, coordinator: true });
  // The role without a model is the connection's problem, not a model to pick by hand.
  assert.equal(check.modelMissing, null);
  assert.equal(check.blocked, true);
});

test("a member whose agent is not connected is named without blocking the coordinator", () => {
  const check = newTaskStartCheck(team, { codex: true, "claude-code": false }, usable, false);
  assert.deepEqual(check.notConnected, { runtimes: ["claude-code"], roleIds: ["coding"], blocking: false, coordinator: false });
  assert.deepEqual(check.modelMissing, { roleIds: ["planning"], blocking: false });
  assert.equal(check.blocked, false);
});

test("the coordinator's agent alone is named prominently but a task with every model can still be made", () => {
  const ready = team.map(role => ({ ...role, modelSelector: role.modelSelector || "gpt" }));
  const check = newTaskStartCheck(ready, { codex: false, "claude-code": true }, usable, false);
  assert.deepEqual(check.notConnected, { runtimes: ["codex"], roleIds: ["coordinator", "planning"], blocking: false, coordinator: true });
  assert.equal(check.blocked, false);
});

test("with every agent connected only a missing model is left, blocking once no recommendation was found", () => {
  assert.deepEqual(newTaskStartCheck(team, both, usable, false), { notConnected: null, modelMissing: { roleIds: ["planning"], blocking: false }, blocked: false });
  assert.deepEqual(newTaskStartCheck(team, both, usable, true), { notConnected: null, modelMissing: { roleIds: ["planning"], blocking: true }, blocked: true });
  assert.deepEqual(newTaskStartCheck(team.filter(role => role.modelSelector), both, usable, false), { notConnected: null, modelMissing: null, blocked: false });
  // While the connections are still being read nothing is blamed on them.
  assert.equal(newTaskStartCheck(team, null, usable, false).notConnected, null);
});

test("recommendations skip a provider whose list was not read and keep its saved models", () => {
  const catalogs = new Map([["codex", [{ modelSelector: "gpt-x", reasoningEfforts: ["medium"], isDefault: true }]]] as const);
  const roles = [
    { roleId: "coordinator", runtime: "codex" as const, modelSelector: "", reasoningEffort: null },
    { roleId: "coding", runtime: "claude-code" as const, modelSelector: "opus", reasoningEffort: null },
  ];
  assert.deepEqual(withRecommendedModels(roles, catalogs), [
    { roleId: "coordinator", runtime: "codex", modelSelector: "gpt-x", reasoningEffort: "medium" },
    { roleId: "coding", runtime: "claude-code", modelSelector: "opus", reasoningEffort: null },
  ]);
  // A role with no model on an unread provider still has nothing to start on.
  assert.equal(withRecommendedModels([{ ...roles[1]!, modelSelector: "" }], catalogs), null);
});
