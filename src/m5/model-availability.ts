import type { Connections } from "./provider-connections.ts";

/**
 * Whether a provider's model list can be asked for, and why a new task cannot
 * start. The engine refuses an agent that is not connected in the app
 * (sidecar `require_provider_connection`); the screens read the connections
 * first so they say so instead of asking for a list that must fail.
 */
export type Runtime = keyof Connections;
/** null while the connections are being read; "unavailable" when they could not be. */
export type ConnectionsView = Connections | "unavailable" | null;

/** null while unknown. Unreadable connections leave the decision to the engine (true). */
export function connectedOf(connections: ConnectionsView, runtime: Runtime): boolean | null {
  if (connections === null) return null;
  if (connections === "unavailable") return true;
  return connections[runtime] === true;
}

export type ModelListState = "checking" | "notConnected" | "loading" | "failed" | "empty" | "ready";
/** The one state the model field of the selected role shows. */
export function modelListState(input: { connected: boolean | null; loading: boolean; failed: boolean; models: readonly unknown[] | undefined }): ModelListState {
  if (input.connected === null) return "checking";
  if (!input.connected) return "notConnected";
  // While a list is shown, refreshing it keeps it in place.
  if (input.loading) return input.models?.length ? "ready" : "loading";
  if (input.failed) return "failed";
  if (!input.models) return "loading";
  return input.models.length ? "ready" : "empty";
}

type StartRole = { roleId: string; runtime: Runtime; modelSelector: string };
export type NewTaskStartCheck = {
  /**
   * Agents the team uses that are not connected. Blocking when a role without a
   * model needs one (no list to pick from, and a task needs every model). The
   * coordinator's agent alone does not block: the task and its workspace can be
   * made, but no one starts work until it is connected.
   */
  notConnected: { runtimes: Runtime[]; roleIds: string[]; blocking: boolean; coordinator: boolean } | null;
  /** Roles on connected agents without a usable model. Blocking once no recommendation could be found. */
  modelMissing: { roleIds: string[]; blocking: boolean } | null;
  blocked: boolean;
};
export function newTaskStartCheck<R extends StartRole>(roles: readonly R[], connections: ConnectionsView, usable: (role: R) => boolean, recommendationMissing: boolean): NewTaskStartCheck {
  const off = roles.filter(role => connectedOf(connections, role.runtime) === false);
  const notConnected = off.length ? {
    runtimes: [...new Set(off.map(role => role.runtime))],
    roleIds: off.map(role => role.roleId),
    blocking: off.some(role => !usable(role)),
    coordinator: off.some(role => role.roleId === "coordinator"),
  } : null;
  const missing = roles.filter(role => connectedOf(connections, role.runtime) !== false && !usable(role));
  const modelMissing = missing.length ? { roleIds: missing.map(role => role.roleId), blocking: recommendationMissing } : null;
  return { notConnected, modelMissing, blocked: Boolean(notConnected?.blocking || modelMissing?.blocking) };
}

/** The connection page's name for a runtime (provider-login.tsx). */
export function loginProviderOf(runtime: Runtime): "codex" | "claude" {
  return runtime === "codex" ? "codex" : "claude";
}
export function runtimeName(runtime: Runtime): string {
  return runtime === "codex" ? "Codex" : "Claude Code";
}
