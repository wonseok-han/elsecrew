import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { isCodexPolicyMismatch } from "../src/m5/model-catalog.ts";

test("a refused Codex permission policy is told apart from other model list failures", () => {
  // What the role screen receives through Electron IPC (with and without the key-name detail).
  for (const message of [
    "Error invoking remote method 'm5:models:v1': Error: requestBlocked: Codex preflight failed at effective filesystem or network policy",
    "Error invoking remote method 'm5:models:v1': Error: requestBlocked: Codex preflight failed at effective filesystem or network policy (unexpected: credentials)",
    "Error invoking remote method 'm5:models:v1': Error: requestBlocked: Codex preflight failed at effective filesystem or network policy (unknown policy entries: 2)",
  ]) assert.equal(isCodexPolicyMismatch(new Error(message)), true);
  for (const message of [
    "requestBlocked: Codex preflight failed at model catalog schema or effort",
    "requestBlocked: another provider check currently owns this profile; retry after it finishes",
    "providerDisconnected: the agent is not connected",
  ]) assert.equal(isCodexPolicyMismatch(new Error(message)), false);
  assert.equal(isCodexPolicyMismatch(undefined), false);
});

test("the policy mismatch notice exists in both languages and the screens use it", () => {
  for (const locale of ["ko", "en"]) {
    assert.match(readFileSync(new URL(`../src/locales/${locale}.ts`, import.meta.url), "utf8"), /"m5\.provider\.codexPolicyMismatch": "/);
  }
  for (const screen of ["role-settings.tsx", "provider-usage.tsx"]) {
    const source = readFileSync(new URL(`../src/m5/${screen}`, import.meta.url), "utf8");
    assert.match(source, /isCodexPolicyMismatch\(error\)/);
    assert.match(source, /"m5\.provider\.codexPolicyMismatch"/);
  }
});
