import { useEffect, useState } from "react";
import { useI18n } from "../i18n.tsx";
import { cliPin, validateProjectCatalogResult, type CliPaths } from "./contracts/project-catalog-v1.ts";
import { Setting, SettingsGroup } from "./settings-ui.tsx";

/**
 * Orca-style stage 1: which `claude` and `codex` the app runs — the person's
 * own, found the way their terminal finds them, or a path they pin here —
 * with the version each one reports. Nothing here reads a sign-in.
 * Codex shares the terminal's sign-in folder, so the person's own
 * `~/.codex/AGENTS.md` reaches its instructions (owner decision D1-B); the
 * screen says so instead of hiding it.
 */
export function CliPathSettings({ open }: { open: boolean }) {
  const { t } = useI18n();
  const [cli, setCli] = useState<CliPaths | null>(null);
  const [drafts, setDrafts] = useState<Record<keyof CliPaths, string>>({ codex: "", "claude-code": "" });
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const show = (paths: CliPaths) => {
    setCli(paths);
    setDrafts({ codex: paths.codex.pinned ?? "", "claude-code": paths["claude-code"].pinned ?? "" });
  };
  useEffect(() => {
    if (!open || !window.m5Projects) return;
    let live = true;
    const input = { action: "getCliPaths" as const };
    void window.m5Projects.request(input).then(raw => {
      const result = validateProjectCatalogResult(raw, input);
      if (live && (result.action === "getCliPaths" || result.action === "setCliPath")) show(result.cli);
    }).catch(() => { if (live) setFailed(true); });
    return () => { live = false; };
  }, [open]);
  const save = async (runtime: keyof CliPaths, path: string | null) => {
    if (!window.m5Projects || busy) return;
    if (path !== null && !cliPin(path)) { setFailed(true); return; }
    setFailed(false); setBusy(true);
    const input = { action: "setCliPath" as const, runtime, path };
    try {
      const result = validateProjectCatalogResult(await window.m5Projects.request(input), input);
      if (result.action === "getCliPaths" || result.action === "setCliPath") show(result.cli);
    } catch { setFailed(true); }
    finally { setBusy(false); }
  };
  const row = (runtime: keyof CliPaths, name: string) => {
    const entry = cli?.[runtime];
    const status = !entry ? t("m5.cliPaths.loading")
      : entry.found ? t("m5.cliPaths.found", { path: entry.found, version: entry.version ?? t("m5.cliPaths.noVersion") })
      : t("m5.cliPaths.missing");
    const draft = drafts[runtime].trim();
    return <Setting title={name} help={<bdi>{status}</bdi>}>
      <span className="m5-cli-path-control">
        <input type="text" data-testid={`cli-path-${runtime}`} aria-label={t("m5.cliPaths.inputNamed", { name })} placeholder={t("m5.cliPaths.placeholder")}
          spellCheck={false} autoComplete="off" maxLength={1024} disabled={!cli || busy} value={drafts[runtime]}
          onChange={event => setDrafts(previous => ({ ...previous, [runtime]: event.target.value }))} />
        <button type="button" className="m5-secondary" disabled={!cli || busy || !draft || draft === (entry?.pinned ?? "")} onClick={() => void save(runtime, draft)}>{t("m5.cliPaths.pin")}</button>
        {entry?.pinned && <button type="button" className="m5-btn-quiet" disabled={busy} onClick={() => void save(runtime, null)}>{t("m5.cliPaths.unpin")}</button>}
      </span>
    </Setting>;
  };
  return <>
    <SettingsGroup label={t("m5.cliPaths.title")} testId="cli-paths">
      {row("claude-code", "Claude Code")}
      {row("codex", "Codex")}
    </SettingsGroup>
    <p className="m5-settings-intro">{t("m5.cliPaths.help")}</p>
    <p className="m5-settings-intro" data-testid="cli-paths-codex-instructions">{t("m5.cliPaths.codexInstructions")}</p>
    {failed && <p role="alert">{t("m5.cliPaths.failed")}</p>}
  </>;
}
