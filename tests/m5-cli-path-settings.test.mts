import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { runInNewContext } from "node:vm";
import test from "node:test";
import ts from "typescript";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ko } from "../src/locales/ko.ts";
import { en } from "../src/locales/en.ts";
import * as catalog from "../src/m5/contracts/project-catalog-v1.ts";

const require = createRequire(import.meta.url);
const compiled = ts.transpileModule(readFileSync(new URL("../src/m5/cli-path-settings.tsx", import.meta.url), "utf8"), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2020 },
}).outputText;

/** Renders the "programs in use" settings with the hooks at their first-paint state. */
function renderSettings(dictionary: typeof ko): string {
  const context: any = { exports: {}, require(name: string) {
    if (name === "react") return { useEffect() {}, useState: (initial: unknown) => [typeof initial === "function" ? (initial as () => unknown)() : initial, () => {}] };
    if (name === "../i18n.tsx") return { useI18n: () => ({ t(key: keyof typeof ko, params: Record<string, unknown> = {}) {
      return dictionary[key].replace(/\{(\w+)\}/g, (_, key) => String(params[key]));
    } }) };
    if (name === "./contracts/project-catalog-v1.ts") return catalog;
    if (name === "./settings-ui.tsx") return {
      SettingsGroup: ({ label, children }: { label: unknown; children: unknown }) => createElement("section", null, createElement("h4", null, label), children),
      Setting: ({ title, help, children }: { title: unknown; help: unknown; children: unknown }) => createElement("div", null, title, help, children),
    };
    return require(name);
  } };
  runInNewContext(compiled, context);
  return renderToStaticMarkup(createElement(context.exports.CliPathSettings, { open: true }));
}

test("the programs settings tell people their own ~/.codex/AGENTS.md reaches Codex (owner decision D1-B)", () => {
  for (const dictionary of [ko, en]) {
    const notice = dictionary["m5.cliPaths.codexInstructions"];
    assert.ok(notice.includes("~/.codex/AGENTS.md"), "names the file people can check");
    assert.ok(notice.includes("Codex"));
    const html = renderSettings(dictionary);
    assert.ok(html.includes(renderToStaticMarkup(notice)), "the notice is on the screen");
    assert.match(html, /data-testid="cli-paths-codex-instructions"/);
    // It sits after the general help, below both program rows.
    assert.ok(html.indexOf(renderToStaticMarkup(dictionary["m5.cliPaths.help"])) < html.indexOf(renderToStaticMarkup(notice)));
  }
});
