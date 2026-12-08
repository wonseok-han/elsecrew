const { probeRecoveryHistory } = require("./m5-recovery-history-ui-probe.cjs");
const recoveryHistoryFixture = JSON.parse(require("node:fs").readFileSync(require("node:path").resolve(__dirname, "fixtures/m5/agent-adapter-v1/g5c-identityless-recovery-cases.json"), "utf8")).valid.find(item => item.name === "identityless-recovery-chat-detail").value;
const { app, BrowserWindow, ipcMain, net, protocol, session } = require("electron");
const { resolve, sep } = require("node:path");
const { pathToFileURL } = require("node:url");
const { mkdtempSync, writeFileSync } = require("node:fs");
const { measureMessagePaint } = require("../scripts/m5-message-paint-probe.cjs");
// Messages show as the person's bubbles and story cards (1차-나): `.m5-message` is gone.
const { probeInstallConsent } = require("./m5-install-ui-probe.cjs");
const { probeCleanupConsent } = require("./m5-cleanup-ui-probe.cjs");
const { tmpdir } = require("node:os");

// The normal parent test owns this root and removes it after confirmed exit.
// Standalone diagnostic runs retain their evidence in the default temp root.
const userData = mkdtempSync(resolve(process.env.M5_SMOKE_TEMP_ROOT || tmpdir(), "elsecrew-renderer-smoke-"));
app.setPath("userData", userData);

const rendererDirectory = resolve(process.env.M5_RENDERER_DIR || "");
const preload = resolve(__dirname, "m5-renderer-smoke-preload.cjs");
// Optional screen captures for before/after comparison (ADE screen unification U0·U1):
// M5_SMOKE_CAPTURE_DIR=<dir> writes a PNG at each ${capture(...)} point; M5_SMOKE_THEME=light|dark
// starts the app with that brightness choice. Without the variables the smoke is unchanged.
const captureDirectory = process.env.M5_SMOKE_CAPTURE_DIR ? resolve(process.env.M5_SMOKE_CAPTURE_DIR) : "";
// Every capture point also measures the rendered contrast (PR #10 review I4); the
// theme comes from M5_SMOKE_THEME (the mount smoke runs dark and light).
const capture = name => `await window.m5SmokeMeasure(${JSON.stringify(name)}, { focus: ${name === "00-settings-general"} });` + (captureDirectory ? `await window.m5SmokeCapture(${JSON.stringify(name)});` : "");
const contrastResults = [];

protocol.registerSchemesAsPrivileged([{ scheme: "m5smoke", privileges: { standard: true, secure: true, supportFetchAPI: true } }]);

function fail(error) {
  process.stderr.write(`${error instanceof Error ? error.stack || error.message : String(error)}\n`);
  app.exit(1);
}

function waitFor(script, label) {
  return `new Promise((resolve, reject) => {
    const deadline = Date.now() + 7000;
    const timer = setInterval(() => {
      try { if (${script}) { clearInterval(timer); resolve(true); }
      else if (Date.now() > deadline) { clearInterval(timer); reject(new Error(\`renderer smoke timed out: ${label}; body=\${document.body?.innerText?.trim().slice(0, 1000) || "<empty>"}; controls=\${JSON.stringify([...document.querySelectorAll("button")].map((button) => ({ text: button.textContent?.trim(), ariaLabel: button.getAttribute("aria-label"), disabled: button.disabled }))) }\`)); }
      } catch (error) { clearInterval(timer); reject(error); }
    }, 25);
  })`;
}

// The smoke reads Korean screens first; CI runners default to English.
// Chromium takes "ko" here ("ko-KR" falls back to English).
app.commandLine.appendSwitch("lang", "ko");
app.whenReady().then(async () => {
  if (!rendererDirectory || rendererDirectory === resolve("")) throw new Error("M5_RENDERER_DIR is required");
  await session.fromPartition("m5-renderer-smoke").protocol.handle("m5smoke", (request) => {
    const url = new URL(request.url);
    const relative = decodeURIComponent(url.pathname).replace(/^\/+/, "") || "index.html";
    const asset = resolve(rendererDirectory, relative);
    if (asset !== rendererDirectory && !asset.startsWith(`${rendererDirectory}${sep}`)) return new Response("not found", { status: 404 });
    return net.fetch(pathToFileURL(asset).toString());
  });
  // CI screens can be smaller than the layout's 1280×768: keep the size exact.
  const window = new BrowserWindow({ width: 1280, height: 768, useContentSize: true, enableLargerThanScreen: true, show: false, webPreferences: { preload, partition: "m5-renderer-smoke", contextIsolation: false, sandbox: false, nodeIntegration: false } });
  ipcMain.handle("m5-smoke-contrast", (_event, result) => { contrastResults.push(result); });
  if (captureDirectory) {
    require("node:fs").mkdirSync(captureDirectory, { recursive: true });
    ipcMain.handle("m5-smoke-capture", async (_event, name) => {
      await new Promise(done => setTimeout(done, 250));
      writeFileSync(resolve(captureDirectory, `${String(name).replace(/[^a-z0-9-]/gi, "")}.png`), (await window.webContents.capturePage()).toPNG());
    });
  }
  window.webContents.on("console-message", (event) => process.stderr.write(`renderer: ${event.message}\n`));
  window.webContents.on("render-process-gone", (_event, details) => fail(new Error(`renderer exited: ${details.reason}`)));
  await window.loadURL("m5smoke://m5/index.html");
  const mountScript = `(async () => {
    ${process.env.M5_MEASURE_RELEASE_LIFETIME === "1" ? `
    // Count native worker lifetime without keeping worker/model/DOM references.
    const NativeWorker = globalThis.Worker;
    globalThis.workerLifetime = {created:0,terminated:0};
    globalThis.Worker = class extends NativeWorker {
      #ended = false;
      constructor(...args) { super(...args); workerLifetime.created++; }
      terminate() {
        if (!this.#ended) { this.#ended = true; workerLifetime.terminated++; }
        return super.terminate();
      }
    };
    ` : ""}
    delete globalThis.MonacoEnvironment;
    if (typeof globalThis.MonacoEnvironment !== "undefined" || Object.hasOwn(globalThis, "MonacoEnvironment")) {
      throw new Error("MonacoEnvironment should be created by the product renderer");
    }
    const controlLabel = "프로젝트 선택";
    await ${waitFor("document.querySelector('.m5-open-preferences')", "settings entry")};
    // ADE U2: the home screen has no rail; settings is the gear in the top bar, as on the task screen.
    if (!document.querySelector('.m5-topbar .m5-open-preferences svg') || document.querySelector('.m5-project-rail')) throw new Error('settings must be the top bar gear and the home rail gone');
    // Orca-style stage 1 (1d): the status bar sums up Codex usage only; Claude usage is not read.
    await ${waitFor("document.querySelector('.m5-usage-trigger').textContent.includes('Codex') && document.querySelector('.m5-usage-trigger').textContent.includes('연결 안 됨')", "Codex disconnected summary")};
    if (document.querySelector('.m5-usage-trigger').textContent.includes('Claude') || document.querySelectorAll('.m5-usage-summary').length !== 1) throw new Error('status bar must sum up Codex usage only');

    const usageHeight = document.querySelector('.m5-provider-usage').getBoundingClientRect().height;
    const statusTop = document.querySelector('.m5-app-statusbar').getBoundingClientRect().top;
    const settingsRect = document.querySelector('.m5-open-preferences').getBoundingClientRect();
    if (settingsRect.bottom > statusTop || !document.elementFromPoint(settingsRect.x + settingsRect.width / 2, settingsRect.y + settingsRect.height / 2)?.closest('.m5-open-preferences')) throw new Error('settings gear not reachable');
    document.querySelector('.m5-usage-trigger').click();
    await ${waitFor("document.querySelector('.m5-provider-usage-content').matches(':popover-open')", "usage top layer")};
    if (document.querySelector('.m5-provider-usage').getBoundingClientRect().height !== usageHeight) throw new Error('usage popup shifted sidebar');
    const usageRefresh = document.querySelector('.m5-usage-refresh');
    if (usageRefresh.textContent.trim() || !usageRefresh.querySelector('svg') || usageRefresh.getAttribute('aria-label') !== '새로고침' || usageRefresh.getBoundingClientRect().width > 32) throw new Error('refresh must be a compact labelled icon');
    document.querySelector('.m5-usage-trigger').click();
    document.querySelector('.m5-open-preferences').click();
    await ${waitFor("!document.querySelector('.m5-app-settings').hidden", "settings dialog visible")};
    ${capture("00-settings-general")}
    if (document.querySelector('.m5-app-settings').tagName !== 'SECTION' || getComputedStyle(document.querySelector('.m5-toolbar')).display !== 'none') throw new Error('settings is not a full page');
    const settingsPage = document.querySelector('.m5-app-settings');
    if (getComputedStyle(settingsPage).backgroundColor !== getComputedStyle(document.querySelector('.m5-workbench')).backgroundColor) throw new Error('settings theme differs from workbench');
    if (settingsPage.querySelector('header').getBoundingClientRect().height > 56) throw new Error('settings header consumes workspace');
    const settingsNav = settingsPage.querySelector('nav').getBoundingClientRect();
    const settingsContent = settingsPage.querySelector('.m5-preferences-content').getBoundingClientRect();
    if (settingsNav.right > settingsContent.left + 1 || settingsNav.width > 230) throw new Error('settings navigation is not a compact sidebar');
    if (document.title !== 'Elsecrew') throw new Error('development title leaked');
    if (document.querySelector('.m5-toolbar-actions select')) throw new Error('language still outside settings');

    await ${waitFor("document.querySelector('.m5-preferences-row select')", "language control")};
    const storageRequest = window.m5Projects.request;
    window.m5Projects.request = async input => input.action === 'backupStorageUsage' ? {schemaVersion:1, action:input.action, usage:{usedBytes:0,limitBytes:5*1024**3,remainingBytes:5*1024**3}} : storageRequest(input);
    document.querySelectorAll('.m5-preferences-layout nav button')[4].click();
    await ${waitFor("!document.querySelector('.m5-storage-settings .m5-setting-control > button').disabled", "storage ready")};
    document.querySelector('.m5-storage-settings .m5-setting-control > button').click();
    await ${waitFor("document.querySelector('.m5-storage-consent')", "storage controls")};
    ${capture("01-settings-storage")}
    const budget = document.querySelector('.m5-storage-limit').getBoundingClientRect();
    const consent = document.querySelector('.m5-storage-consent').getBoundingClientRect();
    const saveBudget = document.querySelector('.m5-storage-actions');
    if (consent.top < budget.bottom || saveBudget.getBoundingClientRect().top < consent.bottom || !saveBudget.querySelector('button').disabled) throw new Error('budget controls overlap or consent bypassed');
    window.m5Projects.request = storageRequest;
    document.querySelectorAll('.m5-preferences-layout nav button')[5].click();
    await ${waitFor("document.querySelector('.m5-management-projects li > button')", "settings project list")};
    document.querySelectorAll('.m5-preferences-layout nav button')[0].click();
    const chooseLanguage = value => {
      const select = document.querySelector('.m5-preferences-row select');
      select.value = value;
      select.dispatchEvent(new Event('change', {bubbles:true}));
    };
    document.querySelectorAll('.m5-preferences-layout nav button')[3].click();
    await ${waitFor("document.querySelector('.m5-preferences-content .m5-notice details')", "defaults failure")};
    if (document.querySelector('.m5-preferences-content .m5-notice').querySelectorAll('button').length !== 1) throw new Error('defaults error duplicates navigation');
    if (document.querySelector('.m5-app-settings > header button').disabled) throw new Error('failed defaults traps settings');
    await ${waitFor("!document.querySelector('.m5-preferences-content .m5-notice button').disabled", "defaults retry available")};
    window.m5SmokeDefaultsReady = true;
    document.querySelector('.m5-preferences-content .m5-notice button').click();
    // Both agents are still not connected: the list is not asked for (the
    // engine would refuse it), and the screen says why and where to connect.
    const modelState = () => document.querySelector('#m5-role-editor .m5-role-models')?.dataset.state;
    const roleConnect = () => document.querySelector('#m5-role-editor .m5-role-models .m5-role-connect');
    const refreshModels = () => [...document.querySelectorAll('.m5-role-team-tools button')].find(button => button.textContent === '모델 목록 새로고침' || button.textContent === '처리 중…');
    const connectAgent = window.m5SmokeConnect;
    // A connected agent's sign-in is checked by itself; the checks the connections
    // below cause are set aside afterwards (the agents page asserts on its own).
    const loginsBeforeModels = window.m5SmokeLoginRequests.length;
    await ${waitFor("document.querySelector('.m5-settings-inline') && document.querySelector('#m5-role-editor select') && modelState() === 'notConnected'", "role models wait for a connection")};
    if (window.m5SmokeModelQueries.length) throw new Error('model list requested for an agent that is not connected: ' + window.m5SmokeModelQueries.join());
    if (!roleConnect() || roleConnect().textContent !== '연결하기' || roleConnect().disabled) throw new Error('not-connected models offer no way to connect');
    if (!document.querySelector('#m5-role-editor .m5-role-models').textContent.includes('Codex')) throw new Error('not-connected notice does not name the agent');
    if (!document.querySelectorAll('#m5-role-editor select')[1].disabled || !refreshModels()?.disabled) throw new Error('a list that must fail can still be asked for');
    ${capture("01a-roles-not-connected")}
    await connectAgent('codex', true);
    await ${waitFor("window.m5SmokeModelQueries.includes('codex') && modelState() === 'ready'", "automatic catalog once connected, without project or chat")};
    await ${waitFor("[...document.querySelectorAll('#m5-role-editor select')][1]?.options.length === 3", "model choices populated")};
    if (roleConnect()) throw new Error('connected agent still offers to connect');
    if ([...document.querySelectorAll('.m5-preferences-layout nav button')].some(button => button.disabled) || document.querySelector('.m5-settings-inline > header button')) throw new Error('role editor traps navigation');
    if (document.querySelectorAll('.m5-team-select').length !== 5) throw new Error('default team is missing coordinator or four members');
    const initialModel = document.querySelectorAll('#m5-role-editor select')[1];
    if (initialModel.value !== 'test-model' || initialModel.disabled) throw new Error('catalog replaced or disabled saved model');
    ${capture("01b-roles-ready")}
    // A failed refresh shows its cause and a retry; the list already shown stays usable.
    window.m5SmokeModelFailure = 'synthetic catalog failure';
    refreshModels().click();
    await ${waitFor("modelState() === 'failed'", "failed model list")};
    const failedNotice = document.querySelector('#m5-role-editor .m5-role-models');
    if (failedNotice.getAttribute('role') !== 'alert' || !failedNotice.querySelector('details pre')?.textContent.includes('synthetic catalog failure')) throw new Error('model list failure hides its cause');
    if (document.querySelectorAll('#m5-role-editor select')[1].disabled) throw new Error('a failed refresh took away the list already shown');
    ${capture("01c-roles-failed")}
    // Codex reports a permission policy this app cannot verify (a newer Codex):
    // the same failed state, saying it is a version mismatch, with retry and details.
    window.m5SmokeModelFailure = 'requestBlocked: Codex preflight failed at effective filesystem or network policy (unknown policy entries: 1)';
    refreshModels().click();
    await ${waitFor("modelState() === 'failed' && document.querySelector('#m5-role-editor .m5-role-models details pre')?.textContent.includes('effective filesystem or network policy')", "policy mismatch failure")};
    const policyNotice = document.querySelector('#m5-role-editor .m5-role-models');
    if (policyNotice.getAttribute('role') !== 'alert' || !policyNotice.querySelector('p').textContent.includes('Codex 버전') || policyNotice.querySelector('p').textContent.includes('잠시 뒤 다시 시도')) throw new Error('a Codex version mismatch reads as a generic failure');
    if (![...policyNotice.querySelectorAll('button')].some(button => button.textContent === '다시 시도') || [...policyNotice.querySelectorAll('button')].some(button => button.textContent.includes('Codex'))) throw new Error('the version mismatch lost its plain retry');
    if (document.querySelectorAll('#m5-role-editor select')[1].disabled) throw new Error('a refused refresh took away the list already shown');
    ${capture("01c2-roles-codex-policy")}
    window.m5SmokeModelFailure = null;
    const retries = window.m5SmokeModelQueries.length;
    [...failedNotice.querySelectorAll('button')].find(button => button.textContent === '다시 시도').click();
    await ${waitFor("modelState() === 'ready' && window.m5SmokeModelQueries.length > retries", "retry after a failed model list")};
    // QA F1: disconnected again, the list shown before is not offered: no pointer or
    // keyboard choice (a disabled control takes no focus), and the saved model stays.
    await connectAgent('codex', false);
    await ${waitFor("modelState() === 'notConnected'", "list hidden once disconnected")};
    const [, cachedModel, cachedEffort] = document.querySelectorAll('#m5-role-editor select');
    if (!cachedModel.disabled || !cachedEffort.disabled) throw new Error('QA F1: a remembered model list stays usable while its agent is not connected');
    cachedModel.focus();
    if (document.activeElement === cachedModel) throw new Error('QA F1: the disconnected model list still takes keyboard focus');
    if (cachedModel.value !== 'test-model' || cachedEffort.value !== 'medium' || !document.querySelector('.m5-team-row-text small').textContent.includes('test-model')) throw new Error('QA F1: the saved model was not kept while disconnected');
    ${capture("01d-roles-disconnected-cached")}
    await connectAgent('codex', true);
    await ${waitFor("modelState() === 'ready' && !document.querySelectorAll('#m5-role-editor select')[1].disabled && document.querySelectorAll('#m5-role-editor select')[1].value === 'test-model'", "list usable again once connected, saved model kept")};
    // The Claude Code member: its agent is not connected yet, so nothing is asked for.
    document.querySelectorAll('.m5-team-select')[3].click();
    await ${waitFor("modelState() === 'notConnected' && document.querySelector('#m5-role-editor .m5-role-models').textContent.includes('Claude Code')", "Claude member waits for a connection")};
    if (window.m5SmokeModelQueries.includes('claude-code')) throw new Error('Claude list requested before it was connected');
    // '연결하기' opens the agents page on that agent; the team page asks nothing (no edits).
    roleConnect().click();
    await ${waitFor("!document.querySelector('.m5-settings-inline') && document.querySelector('[aria-label=\"Claude Code 연결\"]')?.getClientRects().length > 0", "connect opens the agents page")};
    document.querySelectorAll('.m5-preferences-layout nav button')[3].click();
    await ${waitFor("document.querySelectorAll('.m5-team-select').length === 5", "back to team roles")};
    await connectAgent('claude-code', true);
    document.querySelectorAll('.m5-team-select')[3].click();
    await ${waitFor("window.m5SmokeModelQueries.includes('claude-code') && modelState() === 'ready'", "Claude automatic catalog")};
    document.querySelectorAll('.m5-preferences-layout nav button')[0].click();
    await ${waitFor("!document.querySelector('.m5-settings-inline')", "close model settings")};
    window.m5SmokeDefaultsRevision = 1;
    document.querySelectorAll('.m5-preferences-layout nav button')[3].click();
    await ${waitFor("document.querySelectorAll('#m5-role-editor select')[1]?.value === 'new-default'", "initial defaults use provider recommendation")};
    document.querySelectorAll('.m5-preferences-layout nav button')[0].click();
    // A default the screen suggests is not an unsaved edit (1차-가 D12,
    // settings-draft.ts): leaving asks nothing.
    await ${waitFor("!document.querySelector('.m5-settings-inline')", "a suggested default leaves without asking")};
    if (document.querySelector('.m5-settings [role=alertdialog]')) throw new Error('a suggested default was counted as an unsaved edit');
    // The agents page below starts from no connection, as before this check.
    await connectAgent('codex', false);
    await connectAgent('claude-code', false);
    window.m5SmokeLoginRequests.splice(loginsBeforeModels, Infinity, ...window.m5SmokeLoginRequests.slice(loginsBeforeModels).filter(r => r.action !== 'check'));
    window.m5SmokeDefaultsRevision = 2;
    document.querySelector('.m5-app-settings > header button').click();
    await ${waitFor("document.querySelector('.m5-app-settings').hidden", "leave failed settings")};
    document.querySelector('.m5-open-preferences').click();
    document.querySelectorAll('.m5-preferences-layout nav button')[0].click();
    chooseLanguage('en');
    await ${waitFor("document.querySelector('main').lang === 'en' && document.querySelector('#app-settings-title').textContent === 'Settings'", "English shell")};
    document.querySelectorAll('.m5-preferences-layout nav button')[2].click();
    // Settings lists every agent with its own Connect button; the guided
    // selection step belongs to first setup only.
    await ${waitFor("document.querySelector('[aria-label=\"Codex connection\"]')?.getClientRects().length > 0", "agent settings visible")};
    if (document.querySelector('.m5-app-settings .m5-provider-selection')) throw new Error('settings repeated the first-setup agent selection');
    if (document.querySelector('.m5-app-settings .m5-device-check')) throw new Error('settings repeated the first-setup device check');
    if (window.m5SmokeLoginRequests.some(r => !["diagnose", "status"].includes(r.action))) throw new Error('agents were checked before an explicit connect: ' + JSON.stringify(window.m5SmokeLoginRequests));
    await ${waitFor("[...document.querySelectorAll('[aria-label=\"Codex connection\"] button')].some(b=>b.textContent==='Connect' && !b.disabled)", "explicit connect available")};
    if (window.m5SmokePrematureInstallReads !== 0) throw new Error('installation queried before initial storage admission');
    [...document.querySelectorAll('[aria-label="Codex connection"] button')].find(b=>b.textContent==='Connect').click();
    await ${waitFor("document.querySelector('[aria-label=\"Codex connection\"]')?.textContent.includes('Signed in to Codex')", "selected provider diagnosed and checked")};
    if (window.m5SmokeLoginRequests.some(r => r.provider === 'claude' && !['diagnose','status'].includes(r.action))) throw new Error('unrequested Claude was checked');
    if (!document.querySelector('[aria-label="Codex connection"]') || !document.querySelector('[aria-label="Claude Code connection"]')) throw new Error('provider connection labels are not translated');
    await ${waitFor("[...document.querySelectorAll('[aria-label=\"Claude Code connection\"] button')].some(b=>b.textContent==='Connect' && !b.disabled)", "Claude explicit connect")};
    [...document.querySelectorAll('[aria-label="Claude Code connection"] button')].find(b=>b.textContent==='Connect').click();
    if (localStorage.getItem('elsecrew.lang') !== 'en') throw new Error('language choice was not saved');
    chooseLanguage('ko');
    await ${waitFor("document.querySelector('main').lang === 'ko' && document.querySelector('h1').textContent === '이어서 작업하기'", "Korean shell")};
    await ${waitFor("(document.querySelector('[aria-label=\"진행 및 복구 상태\"] .m5-recover-details pre')?.textContent ?? '').split(String.fromCharCode(10)).includes('lock:before_chat')", "pre-chat lock notice")};
    const getStatus = window.m5.getSystemStatus;
    window.m5.getSystemStatus = async () => { throw new Error('synthetic status failure'); };
    document.querySelector('[aria-label="진행 및 복구 상태"] button').click();
    await ${waitFor("document.querySelector('[aria-label=\"진행 및 복구 상태\"]').textContent.includes('이전 조회')", "stale status labeled")};
    window.m5.getSystemStatus = getStatus;
    window.m5SmokeBlockers = [];
    document.querySelector('[aria-label="진행 및 복구 상태"] button').click();
    await ${waitFor("!document.querySelector('[aria-label=\"진행 및 복구 상태\"]')", "cleared status notice")};
    if (window.m5SmokeUpdateCheck() !== true) throw new Error('clean screen refused update readiness');
    if (!document.querySelector('main').inert || !document.querySelector('.m5-app-settings').inert) throw new Error('readiness returned before input lock committed');
    document.querySelector('.m5-preferences-layout > nav button').focus();
    if (document.activeElement === document.querySelector('.m5-preferences-layout > nav button')) throw new Error('update lock allowed settings focus');
    window.m5SmokeUpdateResume();
    await ${waitFor("!document.querySelector('main').inert && !document.querySelector('.m5-app-settings').inert", "failed update restores input")};
    const codexSection = () => document.querySelector('[aria-label="Codex 연결"]');
    const codexButton = text => [...codexSection().querySelectorAll('button')].find(b => (b.textContent === text || b.getAttribute('aria-label') === text));
    await ${waitFor("document.querySelector('[aria-label=\"Codex 연결\"]').textContent.includes('Codex에 로그인되어 있어요')", "automatic saved-login restoration")};
    if (document.getElementById('codex-connection-details').hidden) throw new Error('settings connection controls must stay visible');
    await ${waitFor("!document.getElementById('codex-connection-details').hidden", "connection settings expanded")};
    ${capture("02-settings-agents-expanded")}
    // ADE multi-project P3′: how many runs of each agent may work at once (1–6, default 3).
    await ${waitFor("document.querySelector('[data-testid=run-limit-codex]') && !document.querySelector('[data-testid=run-limit-codex]').disabled", "run limits loaded")};
    if (document.querySelector('[data-testid=run-limit-codex]').value !== '3' || document.querySelector('[data-testid=run-limit-codex]').options.length !== 6) throw new Error('run limits must offer 1 to 6 with the default 3');
    document.querySelector('[data-testid=run-limits]').scrollIntoView({ block: 'center' });
    ${capture("36-run-limits")}
    document.querySelector('.m5-preferences-layout > nav button').scrollIntoView({ block: 'start' });
    await new Promise(resolve => setTimeout(resolve, 600));
    if (document.getElementById('codex-connection-details').hidden) throw new Error('status polling collapsed explicit settings');
    codexButton('연결 상태 다시 확인').click();
    await ${waitFor("window.m5SmokeLoginRequests.filter(r=>r.action==='recover').length === 1 && !document.querySelector('[aria-label=\"연결 상태 다시 확인\"]').disabled", "verified recovery fails closed")};
    if ((codexButton('Codex 로그인') && !codexButton('Codex 로그인').disabled) || codexButton('연결 잠금 복구')) throw new Error('failed recovery bypass or exposed internal action');
    // ADE U5: the failure is an F11 guide — what happened, one thing to do now, help details folded.
    const loginGuide = document.querySelector('[data-testid=login-guide-codex]');
    if (!loginGuide?.textContent.includes('Codex 로그인 정리를 기다리고 있어요') || loginGuide.querySelectorAll('.m5-btn-primary').length !== 1 || loginGuide.querySelector('details')?.open) throw new Error('login failure must be a guide with one main action and folded help details');
    if (loginGuide.querySelector('.m5-recover-what').textContent.includes('providerLoginRecoveryRequired')) throw new Error('the raw error key belongs only in the help details');
    ${capture("28-agents-login-guide")}
    await new Promise(resolve => setTimeout(resolve, 650));
    if (window.m5SmokeLoginRequests.filter(r=>r.action==='recover').length !== 1) throw new Error('recovery automatically retried');
    codexButton('연결 상태 다시 확인').click();
    await ${waitFor("document.querySelector('[aria-label=\"Codex 연결\"]').textContent.includes('Codex에 로그인되어 있어요')", "verified cleanup resumes credential check")};
    if (window.m5SmokeLoginRequests.filter(r=>r.action==='recover').length !== 2 || window.m5SmokeLoginRequests.some(r=>r.provider==='codex' && r.action==='start')) throw new Error('recovery retried or started OAuth');
    // Connecting an agent that is not signed in starts its login right away;
    // the login button only remains for a later retry.
    await ${waitFor("[...document.querySelectorAll('button')].some(b => (b.getAttribute('aria-label') === 'Claude Code 로그인' || b.textContent === '로그인 취소') && !b.disabled)", "Claude login started or offered")};
    [...document.querySelectorAll('button')].find(b => b.getAttribute('aria-label') === 'Claude Code 로그인' && !b.disabled)?.click();
    await ${waitFor("[...document.querySelectorAll('button')].some(b => b.textContent === '로그인 취소' && !b.disabled)", "login waiting and cancellation")};
    [...document.querySelectorAll('button')].find(b => b.textContent === '로그인 취소').click();
    await ${waitFor("document.querySelector('[aria-label=\"Claude Code 연결\"]').textContent.includes('로그인을 취소했어요')", "canceled Claude login feedback")};
    if (!document.querySelector('[aria-label="Codex 연결"]').textContent.includes('Codex에 로그인되어 있어요')) throw new Error("Claude cancellation changed Codex status");
    await ${waitFor("[...document.querySelectorAll('button')].some(b => b.getAttribute('aria-label') === 'Claude Code 로그인' && !b.disabled)", "retry Claude login")};
    [...document.querySelectorAll('button')].find(b => b.getAttribute('aria-label') === 'Claude Code 로그인').click();
    await ${waitFor("document.querySelector('#claude-connection-code')", "connection code input")};
    const codeInput = document.querySelector('#claude-connection-code');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(codeInput,'synthetic#state');
    codeInput.dispatchEvent(new Event('input',{bubbles:true}));
    chooseLanguage('en');
    await ${waitFor("document.querySelector('#claude-code-help')?.textContent.includes('not the email verification code')", "English code guidance")};
    if (document.querySelector('#claude-connection-code') !== codeInput || codeInput.value !== 'synthetic#state' || codeInput.type !== 'password') throw new Error('language change replaced or exposed the connection code');
    chooseLanguage('ko');
    await ${waitFor("document.querySelector('#claude-code-help')?.textContent.includes('이메일 확인 번호가 아니에요')", "Korean code guidance")};
    await ${waitFor("[...document.querySelectorAll('button')].some(b => b.textContent === '연결 확인' && !b.disabled)", "code submit enabled")};
    [...document.querySelectorAll('button')].find(b => b.textContent === '연결 확인').click();
    await ${waitFor("document.querySelector('[aria-label=\"Claude Code 연결\"]').textContent.includes('Claude Code에 로그인되어 있어요')", "Claude code accepted")};
    if (document.querySelector('#claude-connection-code')) throw new Error('submitted code input was retained');
    // Orca-style stage 1: Claude usage is not read (no app access to a Claude sign-in).
    if (window.m5ClaudeUsage !== undefined) throw new Error('Claude usage bridge must be gone');
    await ${waitFor("!document.getElementById('codex-connection-details').hidden && !document.getElementById('claude-connection-details').hidden", "both signed-in controls visible")};
    await new Promise(resolve => setTimeout(resolve, 600));
    const idleReads = window.m5SmokeLoginRequests.length;
    await new Promise(resolve => setTimeout(resolve, 1100));
    if (window.m5SmokeLoginRequests.length !== idleReads) throw new Error('connected login keeps polling at rest');
    window.m5SmokeLoginStatusFailure = true;
    const idleCodexSection = document.querySelector('[aria-label="Codex 연결"]');
    [...idleCodexSection.querySelectorAll('button')].find(b => b.getAttribute('aria-label') === '연결 상태 다시 확인').click();
    await ${waitFor("!document.getElementById('codex-connection-details').hidden && document.querySelector('[aria-label=\"Codex 연결\"] [role=alert]')", "poll failure reveals connection controls")};
    if (document.getElementById('claude-connection-details').hidden) throw new Error('Claude controls hidden by unrelated error');
    window.m5SmokeLoginStatusFailure = false;
    await ${waitFor("!document.querySelector('[aria-label=\"Codex 연결\"] [role=alert]')", "status retry clears transport failure")};
    await ${waitFor("!document.getElementById('codex-connection-details').hidden", "inspected connection stays visible")};
    await ${waitFor("document.querySelector('#codex-installation-slot button')", "installation step visible")};
    await (${probeInstallConsent.toString()})();
    // ADE U2: one list on the home screen — the most recently opened project leads
    // with "continue"; folder paths are only the rows' tooltip and data-path.
    await ${waitFor("document.querySelector('.m5-home .m5-project-add') && !document.querySelector('.m5-home .m5-project-add').disabled", "enabled project add on home")};
    await ${waitFor("document.querySelector('.m5-home .m5-project-catalog-list li button') && !document.querySelector('.m5-home .m5-project-catalog-list li button').disabled", "saved project catalog loaded")};
    if (document.querySelector('.m5-home .m5-project-catalog-list li').dataset.path !== '/work/earlier') throw new Error('catalog first page missing');
    document.querySelector('.m5-app-settings > header button').click();
    await ${waitFor("document.querySelector('.m5-app-settings').hidden", "settings page closed")};
    ${capture("03-home-catalog")}
    if ([...document.querySelectorAll('.m5-project-catalog')].filter(list => list.getClientRects().length).length !== 1) throw new Error('home shows more than one project list');
    if (document.querySelector('.m5-home').innerText.includes('/work/')) throw new Error('home shows folder paths');
    const hero = document.querySelector('.m5-home-hero');
    if (!hero?.querySelector('.m5-home-continue') || document.querySelectorAll('.m5-home .m5-home-continue').length !== 1) throw new Error('home must lead with one continue');
    const overflow = hero.querySelector('.m5-project-overflow');
    overflow.querySelector('summary').click();
    await ${waitFor("document.querySelector('.m5-project-context-popup:popover-open')", "top-layer project menu")};
    ${capture("04-project-menu")}
    const menuSurface = overflow.querySelector('div');
    const menuBounds = menuSurface.getBoundingClientRect();
    const menuAnchor = overflow.querySelector('summary').getBoundingClientRect();
    if ((menuBounds.left < menuAnchor.right && menuBounds.right > menuAnchor.left) || Math.abs(menuBounds.top - menuAnchor.top) > 1) throw new Error('project context must open beside its trigger');
    if (menuBounds.left < 0 || menuBounds.right > innerWidth || menuBounds.bottom > innerHeight || document.elementFromPoint(menuBounds.right - 12, menuBounds.top + 12)?.closest('.m5-project-context-popup') !== menuSurface) throw new Error('project menu clipped');
    if (menuSurface.getBoundingClientRect().width < 200 || !getComputedStyle(menuSurface).backgroundColor.startsWith('rgb(') || getComputedStyle(menuSurface).backgroundColor === getComputedStyle(document.querySelector('.m5-workbench')).backgroundColor || !menuSurface.querySelector('button svg')) throw new Error('context menu needs an opaque distinct surface and icons');
    if (getComputedStyle(document.querySelector('.m5-home')).userSelect !== 'none') throw new Error('app chrome text is selectable');
    overflow.querySelector('div').dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
    if (!overflow.open) throw new Error('inside menu pointer closed popup');
    const outsideTarget = document.querySelector('.m5-home h1');
    outsideTarget.addEventListener('pointerdown', event => event.stopPropagation(), { once: true });
    outsideTarget.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
    if (overflow.open) throw new Error('outside pointer did not close project popup');
    overflow.querySelector('summary').click();
    hero.querySelector('.m5-project-manage').click();
    await ${waitFor("!document.querySelector('.m5-app-settings').hidden && document.querySelector('.m5-maintenance-group')", "project management page")};
    if (document.querySelector('.m5-troubleshooting').open) throw new Error('troubleshooting should start folded');
    document.querySelector('.m5-troubleshooting > summary').click();
    await ${waitFor("document.querySelector('.m5-maintenance-group')?.getClientRects().length > 0", "troubleshooting expanded")};
    ${capture("05-settings-project-troubleshoot")}
    await (${probeRecoveryHistory.toString()})(${JSON.stringify(recoveryHistoryFixture)});
    const recoveryButton = text => [...document.querySelectorAll('[aria-label="프로젝트 시작 실패 복구"] button')].find(b => b.textContent === text);
    // The page checks for an interrupted start by itself.
    await ${waitFor("document.querySelector('[aria-label=\"실패한 준비 종료 확인\"]')", "automatic preparation inspection")};
    document.querySelectorAll('.m5-preferences-layout > nav button')[0].click();
    await ${waitFor("document.querySelector('.m5-preferences-row').getClientRects().length > 0", "leave project management")};
    document.querySelectorAll('.m5-preferences-layout > nav button')[5].click();
    await ${waitFor("document.querySelector('[aria-label=\"실패한 준비 종료 확인\"]')?.getClientRects().length > 0", "project recovery inspection survives navigation")};
    recoveryButton('멈춘 준비 정리하기').click();
    await ${waitFor("document.querySelector('[aria-label=\"프로젝트 시작 실패 복구\"]').textContent.includes('정리됐는지 확인하지 못했어요')", "lost preparation response")};
    const pendingPreparation = document.querySelector('[aria-label="실패한 준비 종료 확인"]');
    const pendingId = pendingPreparation.querySelector('code').textContent;
    chooseLanguage('en');
    await ${waitFor("document.querySelector('[aria-label=\\\"Project startup failure recovery\\\"]')?.textContent.includes('Could not confirm it was cleared.')", "English unknown preparation outcome")};
    if (pendingPreparation !== document.querySelector('[aria-label="Confirm closing failed preparation"]') || pendingPreparation.querySelector('code').textContent !== pendingId) throw new Error('language switch reset preparation confirmation');
    if (document.querySelector('.m5-project-catalog').getAttribute('aria-label') !== 'Projects' || document.querySelector('.m5-project-catalog-list li').dataset.path !== '/work/earlier') throw new Error('language switch lost saved project');
    chooseLanguage('ko');
    await ${waitFor("document.querySelector('[aria-label=\\\"프로젝트 시작 실패 복구\\\"]')?.textContent.includes('정리됐는지 확인하지 못했어요')", "Korean preparation outcome restored")};
    recoveryButton('멈춘 준비 정리하기').click();
    await ${waitFor("document.querySelector('[aria-label=\"프로젝트 시작 실패 복구\"]').textContent.includes('멈춘 준비를 정리했어요')", "preparation retry acknowledgment")};
    if (document.querySelector('[aria-label="실패한 준비 종료 확인"]')) throw new Error('completed preparation confirmation retained');
    globalThis.cleanupConsentReport = await (${probeCleanupConsent.toString()})();
    document.querySelector('.m5-app-settings > header button').click();
    // The home reads the engine's further pages itself, so a recent project on a later page still leads (PR #12 review minor 3).
    await ${waitFor("[...document.querySelectorAll('.m5-home .m5-project-catalog-list li')].some(item => item.dataset.path === '/work/smoke')", "later catalog page on the home")};
    if (document.querySelector('.m5-home .m5-project-pagination')) throw new Error('home pages a short list');
    window.m5SmokeCatalogListsCurrent = true;
    [...document.querySelectorAll('.m5-home .m5-project-catalog-list li')].find(item => item.dataset.path === '/work/smoke').querySelector('button').click();
    // The file tree lives in the results panel's Files tab (1차-나 layout).
    await ${waitFor("document.querySelector('[data-testid=right-tab-files]')", "task layout")};
    ${capture("06-task-layout")}
    document.querySelector('[data-testid=right-tab-files]').click();
    await ${waitFor("document.querySelector('.m5-file-row')", "project tree")};
    if (document.querySelector('.m5-project-menu') || document.querySelector('.m5-workbench > .m5-project-permissions')) throw new Error('project controls clutter the header');
    // The rail reloads after opening a project; manage the open project once listed.
    await ${waitFor("[...document.querySelectorAll('.m5-project-catalog-list li')].some(item => item.dataset.path === '/work/smoke' && item.querySelector('.m5-project-manage'))", "open project listed in the switcher")};
    [...document.querySelectorAll('.m5-project-catalog-list li')].find(item => item.dataset.path === '/work/smoke').querySelector('.m5-project-manage').click();
    await ${waitFor("document.querySelector('.m5-app-settings .m5-permission-options input:not(:disabled)')", "project permissions in settings")};
    if (Object.keys(window.m5SmokePermissions).length) throw new Error('permissions silently enabled');
    if (document.querySelectorAll('.m5-app-settings .m5-project-permissions').length !== 1) throw new Error('project permissions rendered more than once');
    if (!document.querySelector('.m5-app-settings .m5-project-permissions button').disabled) throw new Error('unchanged consent save enabled');
    document.querySelectorAll('.m5-app-settings .m5-permission-options input').forEach(input => input.click());
    document.querySelector('.m5-app-settings .m5-project-permissions button').click();
    await ${waitFor("Object.values(window.m5SmokePermissions).some(p => p.files && p.commands) && document.querySelector('.m5-app-settings .m5-project-permissions button').disabled", "explicit saved project consent")};
    document.querySelectorAll('.m5-app-settings .m5-permission-options input').forEach(input => input.click());
    document.querySelector('.m5-app-settings .m5-project-permissions button').click();
    await ${waitFor("Object.values(window.m5SmokePermissions).some(p => p.files === false && p.commands === false) && document.querySelector('.m5-app-settings .m5-project-permissions button').disabled", "explicit project permission revoke")};
    document.querySelectorAll('.m5-preferences-layout > nav button')[4].click();
    document.querySelector('.m5-cleanup-settings .m5-setting-control > button').click();
    await ${waitFor("document.querySelectorAll('.m5-workspace-cleanup input').length === 2", "cleanup items")};
    if (!document.querySelectorAll('.m5-workspace-cleanup input')[1].disabled) throw new Error('recovery cleanup selectable');
    document.querySelector('.m5-workspace-cleanup input').click();
    document.querySelector('.m5-workspace-cleanup > .m5-danger').click();
    if (window.m5CleanupCalls.length) throw new Error('cleanup ran before final consent');
    await ${waitFor("document.querySelector('.m5-workspace-cleanup .m5-cleanup-confirm .m5-danger')", "cleanup confirmation")};
    ${capture("07-cleanup-confirmation")}
    document.querySelector('.m5-workspace-cleanup .m5-cleanup-confirm .m5-danger').click();
    await ${waitFor("window.m5CleanupCalls.length === 1 && document.querySelectorAll('.m5-workspace-cleanup input').length === 1", "selected cleanup receipt")};
    ${process.env.M5_PERMISSIONS_ONLY === "1" ? "return {permissionsVerified:true};" : ""}

    document.querySelector('.m5-open-preferences').click(); document.querySelectorAll('.m5-preferences-layout > nav button')[2].click();
    await ${waitFor("!document.querySelector('.m5-app-settings').hidden", "agent settings reopened")};
    await ${waitFor("document.getElementById('codex-installation-slot')?.querySelector('button')", "installation controls in settings")};
    await (${probeInstallConsent.toString()})();
    document.querySelector('.m5-app-settings > header button').click();
    await ${waitFor("document.querySelector('.m5-app-settings').hidden", "settings dismissed")};
    if (!document.querySelector('.m5-editor-welcome') || document.querySelector('.m5-editor-head').getClientRects().length) throw new Error('empty editor repeats header');
    const reloadTree = async () => {
      window.m5SmokeRescan();
      await ${waitFor("document.querySelector('.m5-rescan button')", "tree reload offered")};
      document.querySelector('.m5-rescan button').click();
      await ${waitFor("!document.querySelector('.m5-rescan')", "tree reloaded")};
    };
    window.m5SmokeHiddenTree = true;
    await reloadTree();
    await new Promise(resolve => setTimeout(resolve, 100));
    if (document.querySelector('.m5-file-row[title=".git"]')) throw new Error('hidden directory visible by default');
    document.querySelector('.m5-hidden-files input').click();
    await ${waitFor("document.querySelector('.m5-file-row[title=\".git\"]')", "hidden directory shown")};
    document.querySelector('.m5-hidden-files input').click();
    await ${waitFor("!document.querySelector('.m5-file-row[title=\".git\"]')", "hidden directory hidden")};
    window.m5SmokeHiddenTree = false;
    document.querySelector('.m5-file-row').click();
    await ${waitFor("document.querySelector('.m5-file-row[data-kind=directory]')?.getAttribute('aria-expanded') === 'true' && [...document.querySelectorAll('.m5-file-row')].some(row => row.textContent.includes('example.ts'))", "folder expanded inline")};
    if (document.querySelector('.m5-breadcrumbs [aria-current=location]')) throw new Error('folder click navigated away');
    [...document.querySelectorAll('.m5-file-row')].find(row => row.title === 'src/nested').click();
    await ${waitFor("[...document.querySelectorAll('.m5-file-row')].some(row => row.title === 'src/nested/child.ts')", "nested folder expanded")};
    document.querySelector('.m5-file-row[title=src]').click();
    await ${waitFor("document.querySelector('.m5-file-row[title=src]').getAttribute('aria-expanded') === 'false' && !document.querySelector('.m5-file-row[title=\"src/nested/child.ts\"]')", "collapse hides descendants")};
    document.querySelector('.m5-file-row[title=src]').click();
    await ${waitFor("[...document.querySelectorAll('.m5-file-row')].some(row => row.title === 'src/nested/child.ts')", "reopen preserves child expansion")};
    await reloadTree();
    await ${waitFor("document.querySelector('.m5-file-row .m5-tree-name')?.textContent === 'src' && !document.querySelector('.m5-breadcrumbs [aria-current]')", "root breadcrumb")};
    document.querySelector('[data-testid=right-tab-files]').click();
    await ${waitFor("document.querySelector('.m5-virtual-file-list').clientHeight > 0", "file pane visible for scrolling")};
    const filePane = document.querySelector('.m5-files');
    const fileViewport = document.querySelector('.m5-virtual-file-list');
    const paneBottom = filePane.getBoundingClientRect().bottom;
    if (Math.abs(paneBottom - fileViewport.getBoundingClientRect().bottom) > 3) throw new Error('file viewport leaves unused panel height');
    window.m5SmokeLongTree = true; window.m5SmokeTreeReads = 0;
    await reloadTree();
    await ${waitFor("document.querySelector('.m5-file-row .m5-tree-name')?.textContent === 'file-0000.ts'", "long tree first batch")};
    if (document.querySelector('.m5-tree-pages')) throw new Error('file pagination remains');
    const scrollingTree = document.querySelector('.m5-virtual-file-list');
    scrollingTree.scrollTop = scrollingTree.scrollHeight;
    scrollingTree.dispatchEvent(new Event('scroll'));
    await ${waitFor("window.m5SmokeTreeReads === 2 && !document.querySelector('.m5-virtual-file-list').matches('[aria-busy=true]')", "scroll loads next batch")};
    if (scrollingTree !== document.querySelector('.m5-virtual-file-list') || scrollingTree.scrollTop < 1000) throw new Error('append reset scroll position');
    scrollingTree.scrollTop = scrollingTree.scrollHeight; scrollingTree.dispatchEvent(new Event('scroll'));
    await ${waitFor("[...document.querySelectorAll('.m5-file-row')].some(row => row.textContent.includes('file-0500.ts'))", "appended file visible")};
    if (document.querySelectorAll('.m5-file-row').length > 120) throw new Error('tree virtualization lost');
    scrollingTree.scrollTop = 0; scrollingTree.dispatchEvent(new Event('scroll'));
    await ${waitFor("document.querySelector('.m5-file-row .m5-tree-name')?.textContent === 'file-0000.ts'", "previous files retained")};
    window.m5SmokeLongTree = false;
    await reloadTree();
    await ${waitFor("document.querySelector('.m5-file-row .m5-tree-name')?.textContent === 'src'", "restore tree fixture")};
    const fileSearch = document.querySelector('[aria-label="파일 이름 또는 경로 찾기"]');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(fileSearch, 'EXAMPLE.TS');
    fileSearch.dispatchEvent(new Event('input', { bubbles: true }));
    await ${waitFor("!document.querySelector('[data-testid=right-panel-files] .m5-file-search button[type=submit]').disabled", "file search enabled")};
    document.querySelector('[data-testid=right-panel-files] .m5-file-search button[type=submit]').click();
    await ${waitFor("document.querySelector('.m5-search-results button')?.textContent === 'src/example.ts'", "recursive file search result")};
    if (document.querySelector('.m5-file-row .m5-tree-name').textContent !== 'src') throw new Error('search changed folder navigation');
    const searchLanguage = document.querySelector('.m5-preferences-row select');
    searchLanguage.value = 'en'; searchLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('[data-testid=right-panel-files] .m5-file-search input')?.getAttribute('aria-label') === 'Find by file name or path'", "English file search")};
    if (fileSearch !== document.querySelector('[data-testid=right-panel-files] .m5-file-search input') || fileSearch.value !== 'EXAMPLE.TS' || document.querySelector('.m5-search-results button').textContent !== 'src/example.ts') throw new Error('language switch lost search');
    searchLanguage.value = 'ko'; searchLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('[data-testid=right-panel-files] .m5-file-search input')?.getAttribute('aria-label') === '파일 이름 또는 경로 찾기'", "Korean search restored")};
    document.querySelector('.m5-search-results button').click();
    await ${waitFor("!document.querySelector('[data-testid=review-sheet]').hidden && document.querySelector('.monaco-editor') && Object.hasOwn(globalThis, 'MonacoEnvironment') && typeof globalThis.MonacoEnvironment.getWorker === 'function'", "Monaco mount and reveal")};
    ${capture("08-editor-sheet-monaco")}
    await ${waitFor("document.querySelector('.m5-project-guide')?.open === false", "guide collapses when file work starts")};
    document.querySelector('.m5-project-guide summary').click();
    await ${waitFor("document.querySelector('.m5-project-guide')?.open === true", "guide can be reopened during work")};
    const localWorker = globalThis.MonacoEnvironment.getWorker("smoke", "editor");
    localWorker.terminate();
    const editorNode = document.querySelector('.monaco-editor');
    document.querySelector('.m5-search-results button').click();
    await ${waitFor("!document.querySelector('[data-testid=review-sheet]').hidden", "reveal already-open file")};
    if (document.querySelector('.monaco-editor') !== editorNode) throw new Error('file navigation remounted Monaco');
    if (!document.querySelector('.m5-project-guide').open) throw new Error('file navigation closed explicitly reopened guide');
    document.querySelector('.m5-project-guide summary').click();
    [...document.querySelectorAll('button')].find(button => ['이 프로젝트의 팀 역할 바꾸기', '팀 역할'].some(name => button.textContent === name || button.getAttribute('aria-label') === name) && !button.disabled).click();
    await ${waitFor("document.querySelectorAll('.m5-team-row').length === 5", "role settings")};
    ${capture("09-role-settings")}
    const modelField = document.querySelector('#m5-role-editor details input');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(modelField,'draft-model');
    modelField.dispatchEvent(new Event('input',{bubbles:true}));
    await ${waitFor("document.querySelector('#m5-role-editor details input').value === 'draft-model'", "model draft")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '새 작업 설정 저장').click();
    await ${waitFor("document.body.textContent.includes('설정을 저장하지 못했어요') && document.querySelector('#m5-role-editor details input').value === 'draft-model'", "settings failure preserves draft")};
    const failedSettingsDetails = [...document.querySelectorAll('[role=alert] pre')].map(node => node.textContent).join('|');
    const settingsLanguage = document.querySelector('.m5-preferences-row select');
    settingsLanguage.value = 'en'; settingsLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("[...document.querySelectorAll('.m5-notice-toast > span')].some(node => node.textContent === 'Finish role and model settings to continue working with files.')", "English file-operation block notice")};
    await ${waitFor("document.body.textContent.includes('Could not save settings. Your input is preserved.')", "English persisted settings error")};
    if (modelField !== document.querySelector('#m5-role-editor details input') || modelField.value !== 'draft-model' || failedSettingsDetails !== [...document.querySelectorAll('[role=alert] pre')].map(node => node.textContent).join('|')) throw new Error('error translation changed draft or technical details');
    settingsLanguage.value = 'ko'; settingsLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.body.textContent.includes('설정을 저장하지 못했어요')", "Korean persisted settings error")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '저장된 설정 다시 불러오기').click();
    await ${waitFor("document.querySelector('.m5-settings [role=alertdialog]')", "failed-save draft reload confirmation")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '설정 변경 버리고 다시 불러오기').click();
    await ${waitFor("document.querySelector('#m5-role-editor details input').value === 'test-model'", "explicit settings reload")};
    // While settings are open the notice shows inside them, not as a toast (1차-가 D4⑥).
    if (document.querySelector('.m5-settings .m5-notice')?.textContent !== '저장된 역할과 모델을 다시 불러왔어요.') throw new Error('chat status notice missing');
    settingsLanguage.value = 'en'; settingsLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('.m5-settings .m5-notice')?.textContent === 'Reloaded saved roles and models.'", "English chat status notice")};
    if (document.querySelector('#m5-role-editor details input').value !== 'test-model') throw new Error('notice language changed role value');
    settingsLanguage.value = 'ko'; settingsLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('.m5-settings .m5-notice')?.textContent === '저장된 역할과 모델을 다시 불러왔어요.'", "Korean chat status notice restored")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '프로젝트로 돌아가기').click();
    if (document.querySelector('.monaco-editor') !== editorNode) throw new Error('settings reload remounted editor');
    if (document.querySelector('.m5-layout-settings, .m5-dock-options, .m5-dock-visibility') || document.querySelector('[role=tab][draggable=true]')) throw new Error('removed layout controls remain');
    if (!document.querySelector('[data-testid=layout-left]') || !document.querySelector('[data-testid=layout-center]') || !document.querySelector('[data-testid=layout-right]')) throw new Error('three task areas missing');
    document.querySelector('[data-testid=right-tab-changes]').click();
    await ${waitFor("!document.querySelector('[data-testid=right-panel-changes]').hidden", "changes tab")};
    ${capture("10-changes-tab")}
    document.querySelector('[data-testid=right-tab-files]').click();
    await ${waitFor("!document.querySelector('[data-testid=right-panel-files]').hidden", "files tab")};
    const separator = document.querySelector('.m5-layout-resize');
    const before = Number(separator.getAttribute('aria-valuenow'));
    separator.dispatchEvent(new KeyboardEvent('keydown', {key:'ArrowLeft', bubbles:true}));
    await ${waitFor("Number(document.querySelector('.m5-layout-resize').getAttribute('aria-valuenow')) > before", "keyboard resize")};
    if (document.querySelector('.monaco-editor') !== editorNode) throw new Error('tabs or resizing remounted editor');
    // Project actions live in the project switcher's per-project overflow (⋯) menu.
    document.querySelector('[data-testid=project-switcher]').open = true;
    const menu = document.querySelector('.m5-project-overflow');
    menu.querySelector('summary').click();
    if (!menu.open || menu.querySelector('summary').textContent.trim() !== '⋯' || !menu.querySelector('summary').getAttribute('aria-label')) throw new Error('project menu not compact');
    menu.dispatchEvent(new KeyboardEvent('keydown', {key:'Escape',bubbles:true}));
    if (menu.open) throw new Error('project menu Escape failed');
    document.querySelector('.m5-usage-trigger').click();
    await ${waitFor("document.querySelector('.m5-usage-trigger').textContent.includes('Codex') && document.querySelector('.m5-usage-trigger').textContent.includes('31%')", "Codex connected usage windows")};
    if (document.querySelector('.m5-usage-trigger').textContent.includes('Claude') || document.querySelector('.m5-provider-usage-content').textContent.includes('Claude')) throw new Error('Claude usage must stay hidden');
    ${capture("11-usage-statusbar")}
    document.querySelector('.m5-usage-trigger').click();
    return { workerCreated: true, dockVerified: true, text: document.body.textContent };
  })()`;
  const result = await window.webContents.executeJavaScript(mountScript).catch(error => {
    const line = /<anonymous>:(\d+):/.exec(error.stack || '')?.[1];
    if (line) process.stderr.write(`Synthetic mount statement: ${mountScript.split('\n')[Number(line) - 1]}\n`);
    throw error;
  });
  if (process.env.M5_PERMISSIONS_ONLY === "1") {
    process.stdout.write(JSON.stringify(result) + '\n');
    if (!result.permissionsVerified) throw new Error('permission UI was not verified');
    window.webContents.debugger.detach(); await window.close(); app.exit(0); return;
  }
  if (!result.workerCreated || !result.text.includes("example.ts")) throw new Error("Monaco editor or local worker did not mount");
  if (!result.dockVerified) throw new Error("panel layout was not verified");
  if (process.env.M5_MEASURE_RELEASE_LIFETIME === "1") {
    const lifetime = await window.webContents.executeJavaScript(`(async () => {
      const before = {...workerLifetime, connectedElements:document.querySelectorAll('*').length};
      [...document.querySelectorAll('button')].find(button => button.textContent.trim() === '프로젝트 화면 닫기').click();
      await ${waitFor("document.querySelector('.m5-start-action') && !document.querySelector('.monaco-editor') && !document.querySelector('.m5-diff-details')", "normal project release")};
      return {before, after:{...workerLifetime, connectedElements:document.querySelectorAll('*').length},
        editorRemoved:!document.querySelector('.monaco-editor'), diagnostic:true, gateEligible:false};
    })()`);
    process.stdout.write(JSON.stringify({userData,releaseLifetime:lifetime}) + "\n");
    await window.close(); app.exit(0); return;
  }

  // Keep the synthetic window hidden: foregrounding it captures the user's real
  // keyboard/IME input and can alter the draft while a confirmation is pending.
  window.webContents.debugger.attach("1.3");
  await window.webContents.debugger.sendCommand("Emulation.setFocusEmulationEnabled", { enabled: true });
  await window.webContents.executeJavaScript(`(async () => {
    // The editor lives in the review sheet (1차-나): reopen it from its tab.
    if (document.querySelector('[data-testid=review-sheet]').hidden) document.querySelector('.m5-editor-tab [role=tab]').click();
    await ${waitFor("!document.querySelector('[data-testid=review-sheet]').hidden", "editor sheet open")};
    document.querySelector('.monaco-editor').scrollIntoView({block:'center'});
    document.querySelector('.monaco-editor textarea').focus();
    await ${waitFor("document.activeElement === document.querySelector('.monaco-editor textarea')", "focused editor input")};
  })()`);
  await window.webContents.debugger.sendCommand("Input.insertText", { text: "Z" });
  await window.webContents.executeJavaScript(`(async () => {
    await ${waitFor("document.querySelector('[aria-label=\"저장되지 않은 변경\"]')", "draft before responsive transition")};
    globalThis.narrowEditor = document.querySelector('.monaco-editor');
    globalThis.wideLayout = localStorage.getItem('elsecrew.m5.layout.rightWidth.v1');
  })()`);
  window.setContentSize(760, 640);
  await window.webContents.executeJavaScript(`(async () => {
    await ${waitFor("document.querySelector('[data-testid=task-layout]').dataset.band === 'compact'", "narrow layout band")};
    ${capture("12-narrow-band")}
    if (document.querySelector('[data-testid=review-sheet]').hidden) throw new Error('narrow window closed the review sheet');
    if (globalThis.narrowEditor !== document.querySelector('.monaco-editor') || !document.querySelector('[aria-label="저장되지 않은 변경"]')) throw new Error('responsive layout lost draft or editor');
    if (localStorage.getItem('elsecrew.m5.layout.rightWidth.v1') !== globalThis.wideLayout) throw new Error('narrow layout overwrote the results width');
  })()`);
  window.setContentSize(1280, 768);
  await window.webContents.executeJavaScript(`(async () => {
    await ${waitFor("document.querySelector('[data-testid=task-layout]').dataset.band === 'regular'", "wide layout restored")};
    if (globalThis.narrowEditor !== document.querySelector('.monaco-editor') || localStorage.getItem('elsecrew.m5.layout.rightWidth.v1') !== globalThis.wideLayout || !document.querySelector('[aria-label="저장되지 않은 변경"]')) throw new Error('wide restoration lost layout or draft');
    delete globalThis.narrowEditor; delete globalThis.wideLayout;
  })()`);
  if (window.isVisible() || window.isFocused()) throw new Error("synthetic input must not capture desktop focus");
  await window.webContents.executeJavaScript(`(async () => {
    await ${waitFor("document.querySelector('[aria-label=\"저장되지 않은 변경\"]')", "edited draft")};
    if (window.m5SmokeUpdateCheck() !== false) throw new Error('update restart accepted an unsaved editor draft');
    const reloadButton = () => [...document.querySelectorAll('button')].find(button => button.textContent === '저장된 내용 다시 불러오기');
    reloadButton().click();
    await ${waitFor("document.querySelector('[role=alertdialog]')", "reload confirmation")};
    const confirmation = document.querySelector('[role=alertdialog]');
    const editorBeforeLanguage = document.querySelector('.monaco-editor');
    const draftBeforeLanguage = editorBeforeLanguage.textContent;
    const editorLanguage = document.querySelector('.m5-preferences-row select');
    editorLanguage.value = 'en'; editorLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('[role=alertdialog]')?.getAttribute('aria-label') === 'Confirm discarding edits'", "English editor confirmation")};
    if (confirmation !== document.querySelector('[role=alertdialog]') || editorBeforeLanguage !== document.querySelector('.monaco-editor') || editorBeforeLanguage.textContent !== draftBeforeLanguage) throw new Error('language switch lost editor or confirmation');
    if (!document.querySelector('[aria-label="Unsaved changes"]') || !confirmation.textContent.includes('Copy anything you need first.')) throw new Error('missing English draft warning');
    editorLanguage.value = 'ko'; editorLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('[role=alertdialog]')?.getAttribute('aria-label') === '편집 내용 버리기 확인'", "Korean editor confirmation restored")};
    [...document.querySelectorAll('[role=alertdialog] button')].find(button => button.textContent === '취소').click();
    await ${waitFor("!document.querySelector('[role=alertdialog]')", "cancel reload")};
    if (!document.querySelector('[aria-label=\"저장되지 않은 변경\"]')) throw new Error('cancel discarded draft');
    reloadButton().click();
    await ${waitFor("document.querySelector('[role=alertdialog]')", "confirm reload again")};
    [...document.querySelectorAll('[role=alertdialog] button')].find(button => button.textContent === '편집 내용 버리고 다시 불러오기').click();
    await ${waitFor("!document.querySelector('[role=alertdialog]') && !document.querySelector('[aria-label=\"저장되지 않은 변경\"]')", "saved text restored")};
  })()`);
  await window.webContents.executeJavaScript(`(async () => {
    globalThis.shortcutSaves = 0;
    const commit = window.m5.commitFileSave;
    window.m5.commitFileSave = async (...args) => { globalThis.shortcutSaves++; return commit(...args); };
    document.querySelector('.monaco-editor textarea').focus();
  })()`);
  await window.webContents.debugger.sendCommand("Input.insertText", { text: "S" });
  await window.webContents.executeJavaScript(`(async () => {
    await ${waitFor("document.querySelector('[aria-label=\"저장되지 않은 변경\"]')", "shortcut dirty draft")};
    const originalEditor = document.querySelector('.monaco-editor');
    const savedLayout = localStorage.getItem('elsecrew.m5.layout.rightWidth.v1');
    const panelStates = () => [...document.querySelectorAll('[data-testid^=right-panel-], [data-testid=review-sheet]')].map(node => [node.dataset.testid, node.hidden]);
    const originalPanels = JSON.stringify(panelStates());
    for (const language of ['en', 'ko']) {
      const select = document.querySelector('.m5-preferences-row select');
      select.value = language;
      select.dispatchEvent(new Event('change', {bubbles:true}));
      await new Promise(resolve => setTimeout(resolve, 30));
      const dirtyLabel = language === 'en' ? 'Unsaved changes' : '저장되지 않은 변경';
      if (localStorage.getItem('elsecrew.m5.layout.rightWidth.v1') !== savedLayout || JSON.stringify(panelStates()) !== originalPanels) throw new Error('language switch changed the layout');
      if (document.querySelector('main').lang !== language || document.querySelector('.monaco-editor') !== originalEditor || ![...document.querySelectorAll('[aria-label]')].some(node => node.getAttribute('aria-label') === dirtyLabel)) throw new Error('language switch lost the active editor draft');
    }
    document.querySelector('.monaco-editor textarea').focus();
  })()`);
  for (const type of ["keyDown", "keyUp"]) {
    await window.webContents.debugger.sendCommand("Input.dispatchKeyEvent", {
      type, key: "s", code: "KeyS", windowsVirtualKeyCode: 83,
      modifiers: process.platform === "darwin" ? 4 : 2,
    });
  }
  await window.webContents.executeJavaScript(`(async () => {
    await ${waitFor("globalThis.shortcutSaves === 1 && !document.querySelector('[aria-label=\"저장되지 않은 변경\"]')", "keyboard save commits the snapshot draft")};
    document.querySelector('.m5-file-row').click();
    await ${waitFor("[...document.querySelectorAll('.m5-file-row')].some(b => b.textContent.includes('sample.rs'))", "language fixture files")};
    for (const [name, language] of [['sample.rs','rust'], ['sample.py','python'], ['sample.json','json']]) {
      [...document.querySelectorAll('.m5-file-row')].find(b => b.textContent.includes(name)).click();
      await new Promise((resolve, reject) => {
        const deadline = Date.now() + 3000;
        const timer = setInterval(() => {
          if (document.querySelector('.m5-monaco')?.getAttribute('data-mode-id') === language) { clearInterval(timer); resolve(); }
          else if (Date.now() > deadline) { clearInterval(timer); reject(new Error('language mode not selected: ' + language + '; ' + document.body.innerText.slice(-1800))); }
        }, 25);
      });
    }
    const fileTabs = () => [...document.querySelectorAll('.m5-tab-list [role=tab]')];
    for (const [key, index] of [['Home',0], ['ArrowLeft',3], ['ArrowRight',0], ['End',3]]) {
      const selected = fileTabs().find(tab => tab.getAttribute('aria-selected') === 'true');
      selected.focus();
      selected.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
      await new Promise((resolve, reject) => {
        const deadline = Date.now() + 3000;
        const timer = setInterval(() => {
          const tabs = fileTabs();
          if (tabs[index]?.getAttribute('aria-selected') === 'true' && document.activeElement === tabs[index]) {
            clearInterval(timer);
            if (tabs.filter(tab => tab.tabIndex === 0).length !== 1) reject(new Error('file tabs have multiple keyboard entry points'));
            else resolve();
          } else if (Date.now() > deadline) { clearInterval(timer); reject(new Error('file tab keyboard selection failed: ' + key)); }
        }, 25);
      });
    }
    await ${waitFor("document.querySelector('.m5-monaco')?.getAttribute('data-mode-id') === 'json'", "JSON tab ready for draft")};
    document.querySelector('.monaco-editor textarea').focus();
  })()`);
  await window.webContents.debugger.sendCommand("Input.insertText", { text: "unsaved-tab-draft" });
  await window.webContents.executeJavaScript(`(async () => {
    await ${waitFor("document.querySelector('.m5-editor-tab [aria-label=\"저장되지 않은 변경\"]') && document.querySelector('.view-lines')?.textContent.includes('unsaved-tab-draft')", "unsaved JSON draft")};
    const draft = document.querySelector('.view-lines').textContent;
    const selectedFile = () => document.querySelector('.m5-tab-list [aria-selected=true]');
    selectedFile().dispatchEvent(new KeyboardEvent('keydown', { key: 'Home', bubbles: true, cancelable: true }));
    await ${waitFor("document.querySelector('.m5-monaco')?.getAttribute('data-mode-id') === 'typescript'", "leave unsaved JSON tab")};
    if (!document.querySelector('.m5-editor-tab [aria-label="저장되지 않은 변경"]')) throw new Error('tab switch lost dirty marker');
    selectedFile().dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true, cancelable: true }));
    await ${waitFor("document.querySelector('.m5-monaco')?.getAttribute('data-mode-id') === 'json' && document.querySelector('.view-lines')?.textContent.includes('unsaved-tab-draft')", "return to unsaved JSON draft")};
    if (document.querySelector('.view-lines').textContent !== draft) throw new Error('tab switch changed draft content');
    [...document.querySelectorAll('.m5-editor-head button')].find(button => button.textContent === '저장').click();
    await ${waitFor("!document.querySelector('.m5-editor-tab [aria-label=\"저장되지 않은 변경\"]')", "save preserved draft")};
    const jsonWorker = globalThis.MonacoEnvironment.getWorker('smoke', 'json');
    jsonWorker.terminate();
    const preservedEditor = document.querySelector('.monaco-editor');
    // The changes list sits behind the open sheet (inert): close it first, as a person would.
    if (!document.querySelector('[data-testid=review-sheet]').hidden) document.querySelector('[data-testid=sheet-close]').click();
    document.querySelector('[data-testid=right-panel-changes] .m5-change-row').click();
    await ${waitFor("document.querySelectorAll('.m5-diff-lines tbody tr').length === (document.querySelector('.m5-diff-split') ? 199 : 200)", "bounded diff page")};
    ${capture("13-diff-sheet")}
    if (!document.querySelector('[data-testid=review-sheet] .m5-diff-details') || document.querySelector('[data-testid=review-sheet]').hidden) throw new Error('diff did not open in the review sheet');
    if (!document.querySelector('.m5-editor-surface').hidden || document.querySelector('.monaco-editor') !== preservedEditor) throw new Error('review disposed the existing editor');
    document.querySelector('.m5-diff-options').open = true;
    [...document.querySelectorAll('.m5-diff-actions button')].find(button => button.textContent === '이전 편집기로 돌아가기').click();
    await ${waitFor("!document.querySelector('.m5-editor-surface').hidden && !document.querySelector('.m5-diff-details')", "return from review")};
    if (document.querySelector('.monaco-editor') !== preservedEditor) throw new Error('return from review recreated the editor');
    // The changes list sits behind the open sheet (inert): close it first, as a person would.
    if (!document.querySelector('[data-testid=review-sheet]').hidden) document.querySelector('[data-testid=sheet-close]').click();
    document.querySelector('[data-testid=right-panel-changes] .m5-change-row').click();
    await ${waitFor("document.querySelectorAll('.m5-diff-lines tbody tr').length === (document.querySelector('.m5-diff-split') ? 199 : 200)", "reopened diff")};
    if (!document.querySelector('.m5-diff-deleted') || !document.querySelector('.m5-diff-added')) throw new Error('missing distinct change rows');
    // The plain-table comparison (a diff too large for Monaco's sides) keeps its per-line follow-up
    // buttons; the native smoke checks Monaco's own view (PR #24 review I3).
    {
      const references = [...document.querySelectorAll('.m5-diff-lines .m5-diff-line-reference')];
      const composer = document.querySelector('#m5-followup-text');
      if (references.length === 0 || !composer) throw new Error('table comparison lost its per-line follow-up buttons');
      const draft = composer.value;
      const path = document.querySelector('.m5-diff-identity strong').textContent;
      const label = references[0].getAttribute('aria-label').replace('을 후속 요청 초안에 추가', '');
      if (!label || !path) throw new Error('line reference without its place');
      references[0].click();
      await ${waitFor("(document.querySelector('#m5-followup-text')?.value ?? '').includes('검토할 변경 위치: ' + path + ' — ' + label)", "per-line follow-up in the draft")};
      const input = document.querySelector('#m5-followup-text');
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(input, draft);
      input.dispatchEvent(new Event('input', { bubbles: true }));
      await ${waitFor("document.querySelector('#m5-followup-text').value === draft", "draft restored after the line reference")};
      // Writing the follow-up may have moved to the story: open the comparison again.
      if (document.querySelector('[data-testid=review-sheet]').hidden || !document.querySelector('.m5-diff-lines')) {
        if (!document.querySelector('[data-testid=review-sheet]').hidden) document.querySelector('[data-testid=sheet-close]').click();
        document.querySelector('[data-testid=right-tab-changes]')?.click();
        await ${waitFor("document.querySelector('[data-testid=right-panel-changes] .m5-change-row')", "changes list back")};
        document.querySelector('[data-testid=right-panel-changes] .m5-change-row').click();
        await ${waitFor("document.querySelectorAll('.m5-diff-lines tbody tr').length === (document.querySelector('.m5-diff-split') ? 199 : 200)", "diff after the line reference")};
      }
    }
    if (document.querySelector('.m5-diff-header').getBoundingClientRect().height > 42) throw new Error('comparison header is too tall');
    document.querySelector('.m5-diff-options').open = true;
    const wrapToggle = document.querySelector('.m5-diff-wrap input');
    const diffBox = document.querySelector('.m5-diff-lines');
    if (diffBox.textContent.includes('@@ -')) throw new Error('raw hunk header leaked into comparison');
    if (!document.querySelector('.m5-diff-source pre').textContent.includes('@@ -')) throw new Error('raw comparison evidence missing');
    if (document.querySelector('.m5-diff-mode button').getBoundingClientRect().height > 32) throw new Error('comparison toolbar is oversized');
    const changeBadge = document.querySelector('[data-testid=right-tab-changes] .m5-layout-count');
    if (!changeBadge || !/^\\d+$/.test(changeBadge.textContent)) throw new Error('change tab count missing');
    if (!wrapToggle?.checked) throw new Error('diff should wrap by default');
    const wrapText = diffBox.textContent;
    const originalDiffStyle = diffBox.getAttribute('style');
    diffBox.style.width = '240px';
    const probeCode = diffBox.querySelector('code');
    const originalProbeText = probeCode.textContent;
    probeCode.textContent = '+' + 'long-unbroken-diff-content'.repeat(30);
    if (getComputedStyle(probeCode).whiteSpace !== 'pre-wrap' || getComputedStyle(probeCode).overflowWrap !== 'anywhere') throw new Error('diff wrap rules missing');
    if (diffBox.clientWidth === 0 || diffBox.scrollWidth > diffBox.clientWidth + 1) throw new Error('wrapped diff overflows narrow viewport');
    probeCode.textContent = originalProbeText;
    wrapToggle.click();
    await ${waitFor("!document.querySelector('.m5-diff-lines-wrapped')", "diff wrapping disabled")};
    if (diffBox.textContent !== wrapText || getComputedStyle(probeCode).whiteSpace !== 'pre') throw new Error('wrap toggle changed diff source');
    wrapToggle.click();
    await ${waitFor("document.querySelector('.m5-diff-lines-wrapped')", "diff wrapping restored")};
    if (originalDiffStyle === null) diffBox.removeAttribute('style'); else diffBox.setAttribute('style', originalDiffStyle);
    // Later lines load while scrolling; the marker button requests the same block.
    if (document.querySelector('.m5-diff-lines').textContent.includes('+line 401')) throw new Error('diff loaded every block up front');
    const more = () => document.querySelector('.m5-diff-lines .m5-load-more button');
    if (!more()?.textContent.includes('변경 더 보기')) throw new Error('diff load marker missing');
    // A still-visible marker may append the next block by itself; load every
    // block first so the language check compares a settled table.
    while (more()) { const count = document.querySelectorAll('.m5-diff-lines tbody tr').length; more().click(); await new Promise(resolve => { const tick = () => document.querySelectorAll('.m5-diff-lines tbody tr').length > count ? resolve() : setTimeout(tick, 20); tick(); }); }
    const diffLanguage = document.querySelector('.m5-preferences-row select');
    // Section headers are translated labels; the code rows must stay identical.
    const diffCode = () => [...document.querySelectorAll('.m5-diff-lines tbody tr:not(.m5-diff-metadata)')].map(row => row.textContent).join('|');
    const diffContents = diffCode();
    diffLanguage.value = 'en'; diffLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('.m5-diff-wrap').textContent.includes('Wrap long lines')", "English diff labels")};
    if (diffCode() !== diffContents) throw new Error('language switch changed diff contents');
    diffLanguage.value = 'ko'; diffLanguage.dispatchEvent(new Event('change', { bubbles: true }));
    await ${waitFor("document.querySelector('.m5-diff-wrap').textContent.includes('긴 줄')", "Korean diff restored")};
    if (!document.querySelector('.m5-diff-lines').textContent.includes('+line 401')) throw new Error('last diff lines missing');
    // The changes list sits behind the open sheet (inert): close it first, as a person would.
    if (!document.querySelector('[data-testid=review-sheet]').hidden) document.querySelector('[data-testid=sheet-close]').click();
    document.querySelector('[data-testid=right-panel-changes] .m5-change-row').click();
    await ${waitFor("!document.querySelector('.m5-diff-lines').textContent.includes('+line 401')", "reopened diff starts at the top block")};
    document.querySelector('.m5-chat-chip').click();
    await ${waitFor("document.querySelector('.m5-followup button:not(:disabled)') || document.querySelector('#m5-followup-text')", "follow-up composer")};
    // The old apply-review panel (.m5-chat-review) left the screen on 2026-11-17 (one-step apply);
    // its response-loss probe no longer has a panel to drive.
    const input = document.querySelector('#m5-followup-text');
    if (!document.querySelector('[data-testid=review-sheet]').hidden) document.querySelector('[data-testid=sheet-close]').click();
    await ${waitFor("document.querySelector('[data-testid=review-sheet]').hidden", "conversation visible for geometry")};
    ${capture("14-conversation")}
    const conversation = document.querySelector('.m5-conversation');
    const savedConversationStyle = conversation.getAttribute('style');
    try {
      for (const height of [280, 500]) {
        conversation.style.cssText = 'flex: none; height: ' + height + 'px';
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        const bounds = conversation.getBoundingClientRect();
        const composer = document.querySelector('.m5-followup').getBoundingClientRect();
        const history = document.querySelector('.m5-conversation-scroll');
        const historyBounds = history.getBoundingClientRect();
        if (historyBounds.height < 1 || composer.height > bounds.height / 2 + 1 || composer.bottom > bounds.bottom + 1 || historyBounds.bottom > composer.top + 1) throw new Error('composer geometry: ' + JSON.stringify({height, bounds: bounds.toJSON(), composer: composer.toJSON(), history: historyBounds.toJSON()}));
        const messages = document.querySelector('.m5-timeline-list');
        if (getComputedStyle(messages).overflowY !== 'visible' || getComputedStyle(messages).maxHeight !== 'none') throw new Error('nested message scroll remains');
        if (getComputedStyle(input).userSelect !== 'text') throw new Error('composer selection was disabled');
        const growth = document.createElement('div');
        growth.style.height = '2000px';
        messages.append(growth);
        const settleScroll = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        try {
          await settleScroll();
          history.scrollTop = history.scrollHeight;
          history.dispatchEvent(new Event('scroll'));
          await settleScroll();
          history.dispatchEvent(new WheelEvent('wheel', {deltaY: -300}));
          history.scrollTop = Math.max(0, history.scrollTop - 300);
          history.dispatchEvent(new Event('scroll'));
          await settleScroll();
          const readingTop = history.scrollTop;
          growth.style.height = '2300px';
          await settleScroll();
          if (Math.abs(history.scrollTop - readingTop) > 2) throw new Error('new output interrupted history reading');
          history.dispatchEvent(new WheelEvent('wheel', {deltaY: 3000}));
          history.scrollTop = history.scrollHeight;
          history.dispatchEvent(new Event('scroll'));
          await settleScroll();
          growth.style.height = '2600px';
          await settleScroll();
          if (history.scrollHeight - history.scrollTop - history.clientHeight > 32) throw new Error('bottom return did not resume live output following');
          if (document.querySelector('.m5-new-messages')) throw new Error('latest button remains while following');
        } finally { growth.remove(); }

        history.scrollTop = history.scrollHeight;
        if (Math.abs(document.querySelector('.m5-followup').getBoundingClientRect().bottom - composer.bottom) > 1) throw new Error('history scrolling moved the composer');
      }
    } finally {
      if (savedConversationStyle === null) conversation.removeAttribute('style');
      else conversation.setAttribute('style', savedConversationStyle);
    }
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(input, '설명을 추가해 주세요.');
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await ${waitFor("!document.querySelector('.m5-followup button[type=submit]').disabled", "enabled follow-up submit")};
    const previousMessages = [...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].map(node => node.textContent);
    const goalInput = document.querySelector('.m5-new-chat-form input');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(goalInput, '새 목표 초안');
    goalInput.dispatchEvent(new Event('input', { bubbles: true }));
    document.querySelector('.m5-new-chat-button').click();
    await ${waitFor("document.querySelector('.m5-new-chat-dialog').open", "new chat draft dialog")};
    ${capture("15-new-task-dialog")}
    // The coordinator's agent is not connected: the window says the team cannot
    // start work, with a way to connect (not "pick a model", which cannot help).
    // Every role has a model, so the task and its workspace can still be made.
    const startSubmit = document.querySelector('.m5-new-chat-dialog [type=submit]');
    if (startSubmit.disabled) throw new Error('new task blocked while every agent is connected');
    const startConnect = () => document.querySelector('.m5-new-chat-dialog .m5-new-task-connect');
    await window.m5SmokeConnect('codex', false);
    await ${waitFor("startConnect()?.textContent.includes('Codex') && startConnect().textContent.includes('총괄')", "new task names the agent to connect")};
    if (startSubmit.disabled) throw new Error('a task whose roles all have models was blocked by the connection alone');
    if (startConnect().getAttribute('role') !== 'alert' || [...startConnect().querySelectorAll('button')].map(button => button.textContent).join() !== '연결하기') throw new Error('new task connection notice has no single connect action');
    if (document.querySelector('.m5-new-chat-dialog .m5-team-unselected')) throw new Error('new task blames a model while the agent is not connected');
    ${capture("15b-new-task-not-connected")}
    await window.m5SmokeConnect('codex', true);
    await ${waitFor("!startConnect()", "new task notice gone once connected")};
    [...document.querySelectorAll('.m5-new-chat-dialog button')].find(button => button.getAttribute('aria-label') === '이 프로젝트의 팀 역할 바꾸기').click();
    await ${waitFor("document.querySelector('.m5-settings-dialog')?.open && !document.querySelector('.m5-new-chat-dialog').open", "draft to project settings without overlapping modals")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '작성 중인 새 작업으로 돌아가기').click();
    await ${waitFor("document.querySelector('.m5-new-chat-dialog').open && !document.querySelector('.m5-settings-dialog')", "return to preserved draft")};
    if (goalInput.value !== '새 목표 초안' || document.activeElement !== goalInput) throw new Error('role settings lost goal draft or focus');
    document.querySelector('.m5-new-chat-dialog header button').click();
    await ${waitFor("!document.querySelector('.m5-new-chat-dialog').open", "close preserved draft")};
    const selectedChat = document.querySelector('.m5-chat-chip.selected');
    const languageSelect = document.querySelector('.m5-preferences-row select');
    languageSelect.value = 'en';
    languageSelect.dispatchEvent(new Event('change', {bubbles:true}));
    await ${waitFor("document.querySelector('.m5-followup button[type=submit]')?.textContent === 'Send' && document.querySelector('.m5-timeline')?.getAttribute('aria-label') === 'Team conversation'", "English team conversation")};
    if (input !== document.querySelector('#m5-followup-text') || input.value !== '설명을 추가해 주세요.') throw new Error('language change lost follow-up draft');
    if (goalInput !== document.querySelector('.m5-new-chat-form input') || goalInput.value !== '새 목표 초안' || goalInput.getAttribute('aria-label') !== 'New task goal') throw new Error('language change lost goal draft or label');
    if (selectedChat !== document.querySelector('.m5-chat-chip.selected')) throw new Error('language change changed selected chat');
    window.m5SmokeFailHistoryRefresh();
    await ${waitFor("[...document.querySelectorAll('.m5-notice-toast-error button')].some(button => button.textContent === 'Reload task history')", "history refresh error retry")};
    [...document.querySelectorAll('.m5-notice-toast-error button')].find(button => button.textContent === 'Reload task history').click();
    await ${waitFor("![...document.querySelectorAll('.m5-notice-toast-error button')].some(button => button.textContent === 'Reload task history')", "history refresh recovered")};
    if (window.m5SmokeContextStarts.length !== 0 || input.value !== '설명을 추가해 주세요.') throw new Error('history retry started an agent or lost draft');
    // Layout-only fixture: exercise a long title at the product minimum window
    // size without changing stored chat data or the selected conversation.
    const goalLabel = selectedChat.querySelector('.m5-chat-goal');
    const savedLabel = goalLabel.textContent;
    try {
      goalLabel.textContent = 'A very long project conversation title '.repeat(12);
      const chip = selectedChat.getBoundingClientRect();
      const goal = goalLabel.getBoundingClientRect();
      const status = selectedChat.querySelector('.m5-chat-status, .m5-chat-update').getBoundingClientRect();
      if (goal.width <= 0 || status.width <= 0 || goal.bottom > status.top + 1 || goal.right > chip.right + 1 || status.right > chip.right + 1) throw new Error('long chat title obscures status');
      selectedChat.focus();
      if (document.activeElement !== selectedChat) throw new Error('chat chip cannot receive keyboard focus');
    } finally { goalLabel.textContent = savedLabel; }
    if (document.querySelector('.m5-files').getAttribute('aria-label') !== 'Files' || document.querySelector('.m5-tree-pages')) throw new Error('file navigation not translated');
    if (JSON.stringify(previousMessages) !== JSON.stringify([...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].map(node => node.textContent))) throw new Error('language change translated user messages');
    // QA F3: the coordinator's agent is not connected, so its pre-run check is refused.
    // The notice says so with 'Connect' (no request reaches the engine); back from the
    // agents page the same task and the drafted goal are there, and 'Start again' starts it.
    await window.m5SmokeConnect('codex', false);
    const capabilityChecks = window.m5SmokeCapabilityChecks.length;
    const noticeButton = name => document.querySelector('.m5-notice-toast ' + name);
    const taskTitle = document.querySelector('.m5-chat-chip.selected .m5-chat-goal')?.textContent;
    document.querySelector('.m5-followup button[type=submit]').click();
    await ${waitFor("noticeButton('.m5-notice-connect')?.textContent === 'Connect'", "QA F3: refused start offers to connect")};
    const refused = noticeButton('.m5-notice-connect').closest('.m5-notice-toast');
    if (!refused.textContent.includes('Codex') || !refused.textContent.includes("isn't connected in the app")) throw new Error('QA F3: the refusal does not name the agent and the cause: ' + refused.textContent);
    if (window.m5SmokeShortStarts.length !== 0 || window.m5SmokeCapabilityChecks.length !== capabilityChecks) throw new Error('QA F3: a start or pre-run check was sent for an agent that is not connected');
    ${capture("16a-task-not-connected")}
    noticeButton('.m5-notice-connect').click();
    await ${waitFor("!document.querySelector('.m5-app-settings').hidden && document.querySelector('[aria-label=\"Codex connection\"]')?.getClientRects().length > 0", "QA F3: connect opens the agents page from the task")};
    await window.m5SmokeConnect('codex', true);
    document.querySelector('.m5-app-settings > header button').click();
    await ${waitFor("document.querySelector('.m5-app-settings').hidden && noticeButton('.m5-notice-retry-start')?.textContent === 'Start again'", "QA F3: back on the task, ready to start again")};
    if (!taskTitle || document.querySelector('.m5-chat-chip.selected .m5-chat-goal')?.textContent !== taskTitle || goalInput.value !== '새 목표 초안') throw new Error('QA F3: returning from the agents page lost the task or the drafted goal');
    ${capture("16b-task-reconnected")}
    noticeButton('.m5-notice-retry-start').click();
    await ${waitFor("[...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].some(node => node.textContent === '설명을 추가해 주세요.') && document.querySelector('#m5-followup-text').value === ''", "persisted follow-up visible and input cleared")};
    ${capture("16-team-conversation")}
    await ${waitFor("window.m5SmokeShortStarts.length === 1", "followup sends coordinator without role selection")};
    if ([...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].filter(node => node.textContent === '설명을 추가해 주세요.').length !== 1) throw new Error('duplicate follow-up message');
    languageSelect.value = 'ko';
    languageSelect.dispatchEvent(new Event('change', {bubbles:true}));
    await ${waitFor("document.querySelector('.m5-followup button[type=submit]')?.textContent === '보내기'", "Korean team conversation restored")};
    // Closing now lives in the current project's ⋯ menu in the rail; the
    // synthetic catalog lists the current project on its second page.
    const findLeave = () => [...document.querySelectorAll('button')].find(button => button.textContent.trim() === '프로젝트 화면 닫기');
    await ${waitFor("[...document.querySelectorAll('button')].some(button => button.textContent.trim() === '프로젝트 화면 닫기')", "current project menu listed")};
    const leave = findLeave();
    if (!leave || leave.disabled) throw new Error('cannot leave idle project');
    // The open project's menu in the switcher offers its team roles (ADE U2).
    const menuButtons = () => [...document.querySelectorAll('.m5-switcher-projects li.m5-project-open .m5-project-context-popup button')];
    const rolesButton = menuButtons().find(button => button.textContent.trim() === '팀 역할' && !button.disabled);
    if (!rolesButton) throw new Error('roles not offered in the open project menu: ' + JSON.stringify(menuButtons().map(button => [button.textContent.trim(), button.disabled])));
    rolesButton.click();
    await ${waitFor("document.querySelector('.m5-settings')", "role settings open")};
    if (!leave.disabled) throw new Error('leaving must protect open role settings');
    const modelInput = document.querySelector('#m5-role-editor details input');
    const originalModel = modelInput.value;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(modelInput, 'unsaved-model');
    modelInput.dispatchEvent(new Event('input', {bubbles: true}));
    await ${waitFor("document.querySelector('.m5-team-unsaved')?.textContent", "role draft dirty")};
    const changeSettingsLanguage = language => {
      const select = document.querySelector('.m5-preferences-row select');
      select.value = language;
      select.dispatchEvent(new Event('change', {bubbles:true}));
    };
    changeSettingsLanguage('en');
    await ${waitFor("document.querySelector('.m5-settings h2')?.textContent === 'Team roles'", "English role settings")};
    if (document.querySelector('#m5-role-editor details input') !== modelInput || modelInput.value !== 'unsaved-model' || !leave.disabled) throw new Error('language switch lost or unlocked role settings draft');
    if (document.querySelector('#m5-role-editor h3').textContent !== 'Coordinator') throw new Error('role name is not translated');
    changeSettingsLanguage('ko');
    await ${waitFor("document.querySelector('.m5-settings h2')?.textContent === '팀 역할'", "Korean role settings")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '프로젝트로 돌아가기').click();
    await ${waitFor("document.querySelector('[aria-label=\"저장하지 않은 설정 확인\"]')", "role close confirmation")};
    changeSettingsLanguage('en');
    await ${waitFor("document.querySelector('.m5-settings [role=alertdialog]')?.textContent.includes('Discard your unsaved role and model settings?')", "English discard confirmation")};
    if (modelInput.value !== 'unsaved-model') throw new Error('translating discard confirmation changed draft');
    changeSettingsLanguage('ko');
    await ${waitFor("document.querySelector('[aria-label=\"저장하지 않은 설정 확인\"]')", "Korean discard confirmation retained")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '설정 계속 편집').click();
    await ${waitFor("!document.querySelector('.m5-settings [role=alertdialog]')", "role draft retained")};
    if (document.querySelector('#m5-role-editor details input').value !== 'unsaved-model') throw new Error('cancel lost role draft');
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '저장된 설정 다시 불러오기').click();
    await ${waitFor("document.querySelector('.m5-settings [role=alertdialog]')", "role reload confirmation")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '설정 변경 버리고 다시 불러오기').click();
    await ${waitFor("!document.querySelector('.m5-team-unsaved')?.textContent && !document.querySelector('.m5-settings [role=alertdialog]')", "role settings restored")};
    if (document.querySelector('#m5-role-editor details input').value !== originalModel) throw new Error('role reload did not restore saved model');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(document.querySelector('#m5-role-editor details input'), 'discard-this-model');
    document.querySelector('#m5-role-editor details input').dispatchEvent(new Event('input', {bubbles: true}));
    await ${waitFor("document.querySelector('.m5-team-unsaved')?.textContent", "new role draft before explicit discard")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '프로젝트로 돌아가기').click();
    await ${waitFor("document.querySelector('.m5-settings [role=alertdialog]')", "explicit role discard confirmation")};
    [...document.querySelectorAll('.m5-settings button')].find(button => button.textContent === '설정 변경 버리고 닫기').click();
    await ${waitFor("!document.querySelector('.m5-settings')", "role settings closed")};
    const guide = document.querySelector('.m5-project-guide');
    if (!guide.open) guide.querySelector('summary').click();
    await ${waitFor("document.querySelector('.m5-guide-next strong')?.textContent === '진행 확인'", "guide follows actual draft chat")};
    if (JSON.parse(localStorage.getItem('elsecrew.m5.guide.v1:smoke_project')).chatId !== 'smoke_chat') throw new Error('guide did not pin first chat');
    [...guide.querySelectorAll('button')].find(button => button.textContent === '안내 접고 직접 진행').click();
    await ${waitFor("!document.querySelector('.m5-project-guide').open && JSON.parse(localStorage.getItem('elsecrew.m5.guide.v1:smoke_project')).dismissed", "guide dismissal persisted")};
    leave.click();
    await ${waitFor("!document.querySelector('#m5-followup-text') && document.querySelector('h1').textContent === '이어서 작업하기'", "project and chat view cleared")};
    [...document.querySelectorAll('.m5-project-catalog-list button')].find(b => b.textContent === '처음부터 다시 확인')?.click(); // the home list rereads its first page when it comes back
    await ${waitFor("[...document.querySelectorAll('.m5-home .m5-project-catalog-list li')].some(item => item.dataset.path === '/work/earlier')", "catalog reopened")};
    // Q1: the project opened last leads the home list.
    if (document.querySelector('.m5-home-hero')?.dataset.path !== '/work/smoke') throw new Error('home must lead with the project opened last');
    // The synthetic first page now also lists the saved project (see preload).
    await ${waitFor("[...document.querySelectorAll('.m5-project-catalog-list li')].some(item => item.dataset.path === '/work/smoke')", "saved project available again")};
    [...document.querySelectorAll('.m5-project-catalog-list li')].find(item => item.dataset.path === '/work/smoke').querySelector('button').click();
    await ${waitFor("document.querySelector('.m5-chat-chip')", "saved chat available again")};
    if (document.querySelector('.m5-project-guide').open) throw new Error('dismissed guide reopened automatically');
    document.querySelector('.m5-project-guide > summary').click();
    // Reopening the project resumes its last task (2026-11-17), so the guide
    // follows that task at once instead of offering to reopen it.
    await ${waitFor("[...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].some(node => node.textContent === '설명을 추가해 주세요.')", "chat history preserved after reopening")};
    await ${waitFor("document.querySelector('.m5-guide-next strong')?.textContent === '진행 확인'", "resumed guide follows chat state")};
    window.m5SmokeAppendMessages(450);
    await ${waitFor("document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message)').length === 200 && [...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].at(-1)?.textContent === 'history message 450'", "bounded latest conversation page")};
    const historyButton = label => [...document.querySelectorAll('.m5-timeline nav button')].find(button => button.textContent === label);
    historyButton('이전 메시지').click();
    await ${waitFor("[...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].at(-1)?.textContent === 'history message 250'", "older conversation page")};
    const oldPage = [...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].map(node => node.textContent);
    window.m5SmokeAppendMessages(1);
    await ${waitFor("document.querySelector('.m5-new-messages')", "new message notice while reading history")};
    if (JSON.stringify(oldPage) !== JSON.stringify([...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].map(node => node.textContent))) throw new Error('new message moved the older page');
    historyButton('이전 메시지').click();
    await ${waitFor("document.querySelector('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')?.textContent === '처음 요청'", "first conversation page still reachable")};
    historyButton('최신 메시지').click();
    await ${waitFor("document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message)').length === 200 && [...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].at(-1)?.textContent === 'history message 451' && !document.querySelector('.m5-new-messages')", "return to latest conversation page")};
    ${process.env.M5_MEASURE_MESSAGE_PAINT === "1" ? `globalThis.messagePaintReport = await (${measureMessagePaint.toString()})({ emit: () => window.m5SmokeAppendMessages(1)[0], visible: () => [...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].map(node => node.textContent) });` : ""}
    const originalConfirm = window.confirm;
    let contextPrompt = '';
    window.confirm = text => { contextPrompt = text; return false; };
    const contextLanguage = document.querySelector('.m5-preferences-row select');
    contextLanguage.value = 'en'; contextLanguage.dispatchEvent(new Event('change', {bubbles:true}));
    await ${waitFor("document.querySelector('.m5-followup button[type=submit]')?.textContent === 'Send'", "English context run action")};
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(document.querySelector('#m5-followup-text'), 'Continue reviewing the project');
    document.querySelector('#m5-followup-text').dispatchEvent(new Event('input', {bubbles:true}));
    await ${waitFor("!document.querySelector('.m5-followup button[type=submit]').disabled", "context message enabled")};
    document.querySelector('.m5-followup button[type=submit]').click();
    await ${waitFor("contextPrompt.includes('latest 99 messages')", "English context confirmation")};
    await ${waitFor("document.querySelector('#m5-followup-text')?.value === ''", "canceled context run settled")};
    if (window.m5SmokeContextStarts.length !== 0) throw new Error('canceled context started an agent');
    contextLanguage.value = 'ko'; contextLanguage.dispatchEvent(new Event('change', {bubbles:true}));
    await ${waitFor("document.querySelector('.m5-followup button[type=submit]')?.textContent === '보내기'", "Korean context run action")};
    window.confirm = text => { contextPrompt = text; return true; };
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(document.querySelector('#m5-followup-text'), '이어서 설명해 주세요');
    document.querySelector('#m5-followup-text').dispatchEvent(new Event('input', {bubbles:true}));
    await ${waitFor("!document.querySelector('.m5-followup button[type=submit]').disabled", "Korean context message enabled")};
    document.querySelector('.m5-followup button[type=submit]').click();
    await ${waitFor("window.m5SmokeContextStarts.length === 1", "approved bounded context")};
    await ${waitFor("document.querySelector('#m5-followup-text')?.value === ''", "approved context run settled")};
    if (!contextPrompt.includes('처음 요청과 최근 99개') || window.m5SmokeContextStarts[0].inputMessageIds.length !== 100) throw new Error('context scope or language mismatch');
    historyButton('이전 메시지').click();
    await ${waitFor("[...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].at(-1)?.textContent === 'history message 253'", "context run older history page")};
    historyButton('이전 메시지').click();
    await ${waitFor("document.querySelector('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')?.textContent === '처음 요청'", "full history retained after bounded run")};
    historyButton('최신 메시지').click();
    window.confirm = originalConfirm;
    window.m5SmokeTeamMessages();
    await ${waitFor("[...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].some(node => node.textContent === '확인한 내용을 정리해 드릴게요.')", "orchestrator synthesized answer")};
    ${capture("17-orchestrator-answer")}
    if (document.querySelector('.m5-timeline-list').textContent.includes('"action":"delegate"')) throw new Error('raw orchestration decision leaked into normal conversation');
    if (![...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].some(node => node.textContent === '개발 담당과 구조를 확인할게요.')) throw new Error('delegation summary missing');
    window.m5SmokeVisualChatState('running');
    await ${waitFor("[...document.querySelectorAll('button.m5-stop-team')].some(button => button.textContent === '작업 중단')", "stop task between team steps")};
    // Between steps the stage bar's current cell says what happens now (1차-나 L4a).
    await ${waitFor("document.querySelector('[data-testid=stage-bar] [aria-current=step]')", "team activity between steps")};
    if (!/계획을 세우는 중|다음 담당을 정하는 중/.test(document.querySelector('[data-testid=stage-bar] [aria-current=step]').textContent)) throw new Error('team activity indicator missing between steps');
    if (!document.querySelector('.m5-followup button[type=submit]').disabled) throw new Error('queued workflow permits a competing send');
    [...document.querySelectorAll('button.m5-stop-team')].find(button => button.textContent === '작업 중단').click();
    await ${waitFor("window.m5SmokeTeamStops.length === 1 && ![...document.querySelectorAll('button.m5-stop-team')].some(button => button.textContent === '작업 중단')", "queued team cancellation applied")};
    window.m5SmokeVisualChatState('draft');
    window.m5SmokeFailedClaude();
    // Run details live in the results panel's History tab (1차-나 L5).
    document.querySelector('[data-testid=right-tab-history]').click();
    await ${waitFor("document.querySelector('[data-testid=right-panel-history] .m5-agent-runs details')", "failed Claude run details")};
    ${capture("18-failed-run-details")}
    // ADE multi-project: every stage of a long task. Folded, "+N" counts the
    // earlier stages; opened, they sit in one row that scrolls sideways and
    // ends on the newest; a stage takes the story to its member's card.
    window.m5SmokeManyStages(9);
    await ${waitFor("document.querySelector('[data-testid=stage-bar] .m5-stage-more[aria-expanded=false]')", "folded earlier stages")};
    { const more = document.querySelector('[data-testid=stage-bar] .m5-stage-more').textContent.trim(); const shown = document.querySelectorAll('[data-testid=stage-bar] [data-stage=run]').length; if (more !== '+' + (10 - shown)) throw new Error('folded stage count ' + more + ' with ' + shown + ' shown'); }
    ${capture("33-stage-bar-folded")}
    document.querySelector('[data-testid=stage-bar] .m5-stage-more').click();
    await ${waitFor("document.querySelector('[data-testid=stage-bar].m5-stage-bar-all')", "every stage shown")};
    await ${waitFor("document.querySelectorAll('[data-testid=stage-bar] [data-stage=run]').length === 10", "all ten runs as stages")};
    {
      const row = document.querySelector('[data-testid=stage-bar] .m5-stage-row');
      if (getComputedStyle(row).overflowX !== 'auto') throw new Error('stage row does not scroll sideways');
      if (row.scrollWidth > row.clientWidth && row.scrollLeft + row.clientWidth < row.scrollWidth - 2) throw new Error('opened stage row does not end on the newest stage');
      if (document.querySelector('[data-testid=stage-bar]').getBoundingClientRect().height > 90) throw new Error('opened stage bar grew into a tall block');
    }
    ${capture("34-stage-bar-all")}
    document.querySelector('[data-testid=stage-bar] .m5-stage-jump').click();
    document.querySelector('[data-testid=stage-bar] .m5-stage-fold').click();
    await ${waitFor("!document.querySelector('[data-testid=stage-bar].m5-stage-bar-all') && document.querySelector('[data-testid=stage-bar] .m5-stage-more[aria-expanded=false]')", "stages folded again")};
    window.m5SmokeClearStages();
    document.querySelector('.m5-agent-runs details summary').click();
    const diagnosticButton = () => [...document.querySelectorAll('.m5-agent-runs button')].find(button => button.textContent === '이번 앱 세션의 연결 진단 보기');
    await ${waitFor("diagnosticButton()", "session diagnostic action")};
    diagnosticButton().click();
    await ${waitFor("document.querySelector('.m5-agent-runs pre')?.textContent === 'init model'", "fixed diagnostic checkpoint")};
    if (!document.querySelector('.m5-agent-runs').textContent.includes('이 실행의 확정 원인은 아니에요')) throw new Error('session diagnostics attributed to a run');
    diagnosticButton().click();
    await ${waitFor("document.querySelector('.m5-agent-runs [role=alert]') && !document.querySelector('.m5-agent-runs pre')", "failed diagnostic clears old value")};
    diagnosticButton().click();
    await ${waitFor("document.querySelector('.m5-agent-runs').textContent.includes('문제가 없다는 뜻은 아니에요')", "empty diagnostic is inconclusive")};
    if (window.m5SmokeContextStarts.length !== 1) throw new Error('diagnostic inspection started an agent');
    const originalRequest = window.m5Projects.request;
    if (document.querySelector('.m5-chat-restore')) throw new Error('deleted tasks must not offer a restore');

    ${process.env.M5_MEASURE_PARALLEL_PAINT === "1" ? `
    window.m5Projects.request = originalRequest;
    [...document.querySelectorAll('button')].find(button => button.textContent.trim() === '프로젝트 화면 닫기').click();
    await ${waitFor("!document.querySelector('#m5-followup-text')", "parallel project closed")};
    window.m5SmokeEnableParallelChats();
    [...document.querySelectorAll('.m5-project-catalog-list button')].find(b => b.textContent === '처음부터 다시 확인')?.click(); // the home list rereads its first page when it comes back
    await ${waitFor("[...document.querySelectorAll('.m5-home .m5-project-catalog-list li')].some(item => item.dataset.path === '/work/earlier')", "parallel catalog reset")};
    await ${waitFor("[...document.querySelectorAll('.m5-project-catalog-list li')].some(item => item.dataset.path === '/work/smoke')", "parallel project available")};
    [...document.querySelectorAll('.m5-project-catalog-list li')].find(item => item.dataset.path === '/work/smoke').querySelector('button').click();
    await ${waitFor("document.querySelectorAll('.m5-chat-chip').length === 4", "four chats listed")};
    document.querySelector('.m5-chat-chip').click();
    await ${waitFor("document.querySelector('#m5-followup-text')", "parallel chat selected")};
    ${capture("19-parallel-chats")}
    globalThis.parallelPaintReport = await (${measureMessagePaint.toString()})({
      emit: () => window.m5SmokeEmitParallelRound()[0].text,
      visible: () => [...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].map(node => node.textContent),
    });
    parallelPaintReport.sourceCounts = window.m5SmokeParallelCounts();
    parallelPaintReport.restoredChats = [];
    for (let index = 0; index < 4; index++) {
      document.querySelectorAll('.m5-chat-chip')[index].click();
      await new Promise((resolve, reject) => {
        const deadline = Date.now() + 7000;
        const timer = setInterval(() => {
          const messages = [...document.querySelectorAll('.m5-story-flow :is(.m5-user-bubble, .m5-story-message, .m5-member-report) p')].map(node => node.textContent);
          if (messages.length === 200 && messages.every((text, offset) => text === 'paint_chat_' + index + ' message ' + (2801 + offset))) {
            clearInterval(timer); resolve();
          } else if (Date.now() > deadline) { clearInterval(timer); reject(new Error('parallel chat restore failed: ' + index)); }
        }, 25);
      });
      parallelPaintReport.restoredChats.push('paint_chat_' + index);
    }
    parallelPaintReport.limitations = ['Four synthetic sources; only chat 0 timed. Background chats checked after selection, not painted during input.', 'Two animation frames are a presentation proxy, not a compositor timestamp. No native sidecar transport, packaged startup, or complete G6 gate.'];
    ` : ""}
    const listBeforeRemoval = window.m5.listChats;
    let removalAccepted = false;
    let removedChatId = null;
    window.m5Projects.request = async input => {
      if (input.action === 'deleteChat') {
        if (input.confirmed !== true) throw new Error('chat deletion without confirmation');
        if (!removalAccepted) throw new Error('synthetic rejection');
        removedChatId = input.chatId;
        return {schemaVersion:1,action:input.action,projectId:input.projectId,chatId:input.chatId,projectClosed:true};
      }
      return originalRequest(input);
    };
    window.m5.listChats = async input => { const page = await listBeforeRemoval(input); return {...page,items:page.items.filter(item => item.chatId !== removedChatId)}; };
    const preservedConversation = document.querySelector('#m5-followup-text');
    const removalEditor = document.querySelector('.monaco-editor');
    document.querySelector('.m5-chat-remove').click();
    await ${waitFor("document.querySelector('#m5-remove-title')?.closest('dialog').open", "removal confirmation")};
    ${capture("20-task-removal-confirmation")}
    document.querySelector('#m5-remove-title ~ .m5-dialog-actions .m5-danger').click();
    await ${waitFor("document.querySelector('#m5-remove-title ~ [role=alert]')", "removal failure stays in project")};
    if (document.querySelector('#m5-followup-text') !== preservedConversation || document.querySelector('.m5-switcher-name')?.textContent !== 'smoke') throw new Error('rejected removal navigated away');
    removalAccepted = true;
    document.querySelector('#m5-remove-title ~ .m5-dialog-actions .m5-danger').click();
    await ${waitFor("!document.querySelector('#m5-remove-title').closest('dialog').open && !document.querySelector('.m5-chat-remove') && document.querySelector('.m5-switcher-name')?.textContent === 'smoke'", "deleted chat disappears and its project stays open")};
    if (!removedChatId) throw new Error('chat deletion not persisted');
  })()`);
  process.stdout.write(`${JSON.stringify(result)}\n`);


  process.stdout.write(JSON.stringify({ cleanupConsent: await window.webContents.executeJavaScript('globalThis.cleanupConsentReport') }) + '\n');
  if (process.env.M5_MEASURE_PARALLEL_PAINT === "1") {
    const measurement = await window.webContents.executeJavaScript('globalThis.parallelPaintReport');
    const evidencePath = resolve(userData, 'parallel-message-paint.json');
    writeFileSync(evidencePath, JSON.stringify(measurement, null, 2));
    process.stdout.write(JSON.stringify({ evidencePath, diagnostic: true, maxPaintMs: measurement.maxPaintMs, sourceCounts: measurement.sourceCounts, restoredChats: measurement.restoredChats }) + '\n');
    if (measurement.observationError || measurement.unobserved.length || measurement.maxPaintMs > 100) throw new Error('diagnostic parallel message paint limit failed');
  }
  if (process.env.M5_MEASURE_MESSAGE_PAINT === "1") {
    const measurement = await window.webContents.executeJavaScript('globalThis.messagePaintReport');
    const evidencePath = resolve(userData, 'message-paint.json');
    writeFileSync(evidencePath, JSON.stringify(measurement, null, 2));
    process.stdout.write(JSON.stringify({ evidencePath, diagnostic: true, maxPaintMs: measurement.maxPaintMs, unobserved: measurement.unobserved.length }) + '\n');
    if (measurement.observationError || measurement.unobserved.length || measurement.maxPaintMs > 100) throw new Error('diagnostic message paint limit failed');
  }
  // This part starts on the home screen: the open project would come back by itself after the reload (last session).
  await window.webContents.executeJavaScript("localStorage.removeItem('elsecrew.m5.lastProject.v1')");
  // QA F2 (below): no remembered model list after the reload, so a list that cannot be read is not hidden by one.
  await window.webContents.executeJavaScript("localStorage.removeItem('elsecrew.m5.models.v1:codex'); localStorage.removeItem('elsecrew.m5.models.v1:claude-code')");
  // ADE U6: notifications from two projects, one task with two open requests and three settled ones.
  await window.webContents.executeJavaScript(`(() => {
    const now = Date.now(), at = minutes => new Date(now - minutes * 60000).toISOString();
    const line = (id, kind, projectId, chatId, goal, text, minutes, resolved) => ({ id, kind, projectId, chatId, goal, text, at: at(minutes), read: Boolean(resolved), ...(resolved ? { resolved: true, resolvedAt: at(1) } : {}) });
    const goal = '메뉴 페이지에 오늘의 빵 세 가지를 추가해 줘';
    localStorage.setItem('elsecrew.m5.notifications.v1', JSON.stringify([
      line('approval:a', 'attention', 'smoke_project', 'smoke_chat', goal, '검증 담당이 명령 실행 허락을 기다려요', 3),
      line('approval:b', 'attention', 'smoke_project', 'smoke_chat', goal, '개발 담당이 파일 쓰기 허락을 기다려요', 5),
      line('approval:c', 'attention', 'smoke_project', 'smoke_chat', goal, '허락 요청', 30, true),
      line('approval:d', 'attention', 'smoke_project', 'smoke_chat', goal, '허락 요청', 40, true),
      line('approval:e', 'attention', 'smoke_project', 'smoke_chat', goal, '허락 요청', 50, true),
      line('done:e1', 'done', 'earlier_project', 'earlier_chat', '할 일 목록 맨 아래에 오늘 날짜 넣기', '팀이 일을 마쳤어요', 12),
    ]));
  })()`);
  await window.loadURL("m5smoke://m5/index.html");
  await window.webContents.executeJavaScript(`(async () => {
    // QA F2: Codex's list cannot be read for now (a busy provider), from its connection on.
    window.m5SmokeModelFailures = { codex: 'synthetic provider busy' };
    await ${waitFor("[...document.querySelectorAll('[aria-label=\"Codex 연결\"] button')].some(button => button.textContent === '연결하기' && !button.disabled)", "connection preference fixture after reload")};
    [...document.querySelectorAll('[aria-label="Codex 연결"] button')].find(button => button.textContent === '연결하기').click();
    await ${waitFor("document.querySelector('[aria-label=\"Codex 연결\"]')?.textContent.includes('Codex에 로그인되어 있어요')", "saved login after reconnect")};
    if (document.querySelector('.m5-provider-selection form')) throw new Error('saved agent choice was lost');
    if (!document.querySelector('[aria-label="Claude Code 연결"]')) throw new Error('added agent lost after reload');
    await ${waitFor("document.querySelector('.m5-home:not([hidden]) .m5-project-overflow')", "project removal on home")};
    // ADE U6 (D10): the badge counts only what waits for the person; the panel opens on it, grouped by project and task.
    const bell = document.querySelector('.m5-notification-bell');
    if (bell.querySelector('.m5-notification-count:not(.m5-notification-alert)')?.textContent !== '2') throw new Error('bell badge must count only open requests');
    bell.querySelector('summary').click();
    await ${waitFor("document.querySelector('.m5-notification-tabs button[aria-pressed=true]')?.textContent.startsWith('확인 필요')", "panel opens on what needs you")};
    if (bell.querySelectorAll('.m5-notification-item').length !== 2 || bell.querySelectorAll('.m5-notification-goal').length !== 1) throw new Error('attention tab: two open lines under one task goal');
    [...bell.querySelectorAll('.m5-notification-tabs button')].find(button => button.textContent === '전체').click();
    await ${waitFor("[...document.querySelectorAll('.m5-notification-project h4 > span')].map(h => h.textContent).join('|') === 'smoke|earlier'", "projects named in the panel")};
    if (bell.querySelectorAll('.m5-notification-goal').length !== 2 || bell.querySelector('.m5-notification-settled')?.open !== false || !bell.querySelector('.m5-notification-settled summary').textContent.includes('3')) throw new Error('all tab: one goal per task, settled lines folded');
    if (bell.textContent.split('메뉴 페이지에 오늘의 빵').length !== 2) throw new Error('a task goal is said once');
    ${capture("30-notifications")}
    bell.open = false;
    // ADE U8 (Q7): main's update state shows as a banner; the page only asks (main confirms a restart itself).
    window.m5SmokeSetUpdateState('ready');
    await ${waitFor("document.querySelector('[data-testid=update-banner]')", "update banner")};
    const restart = [...document.querySelectorAll('[data-testid=update-banner] button')].find(button => button.textContent === '다시 시작해 바꾸기');
    if (!restart || restart.disabled || [...document.querySelectorAll('.m5-btn-primary:not(:disabled)')].filter(button => button.checkVisibility()).length > 1) throw new Error('a ready update offers its restart without a second main action on the screen');
    ${capture("32-update-banner")}
    restart.click();
    await ${waitFor("window.m5SmokeUpdateRequests.join() === 'restart'", "restart asked of main")};
    window.m5SmokeSetUpdateState('unavailable');
    await ${waitFor("!document.querySelector('[data-testid=update-banner]')", "banner follows main's state")};
    // PR #16 review I2: a closed failure banner shows again when a later check fails again.
    window.m5SmokeSetUpdateState('error');
    await ${waitFor("document.querySelector('[data-testid=update-banner]')", "update failure banner")};
    document.querySelector('.m5-update-banner-close').click();
    await ${waitFor("!document.querySelector('[data-testid=update-banner]')", "failure banner closed")};
    window.m5SmokeSetUpdateState('checking');
    window.m5SmokeSetUpdateState('error');
    await ${waitFor("[...document.querySelectorAll('[data-testid=update-banner] button')].some(button => button.textContent === '다시 확인')", "a new failure shows again with its retry")};
    window.m5SmokeSetUpdateState('unavailable');
    const earlierRow = () => [...document.querySelectorAll('.m5-home li[data-path]')].find(item => item.dataset.path === '/work/earlier');
    const catalogRequest = window.m5Projects.request;
    let removed = false;
    window.m5Projects.request = async input => {
      if (input.action === 'deleteProject') { if (input.projectId !== 'earlier_project' || input.confirmed !== true) throw new Error('wrong deletion target'); removed = true; window.m5SmokeCatalogEmpty = true; return {schemaVersion:1, action:input.action, projectId:input.projectId}; }
      return catalogRequest(input);
    };
    // The home now lists every page, most recent first: pick the earlier project by its folder.
    earlierRow().querySelector('.m5-project-overflow summary').click();
    [...earlierRow().querySelectorAll('.m5-project-overflow button')].find(button => button.textContent === '삭제').click();
    await ${waitFor("document.querySelector('#m5-remove-title')?.closest('dialog').open", "remove project confirmation")};
    ${capture("21-project-removal-confirmation")}
    if (document.querySelector('[data-testid=remove-target] code')?.textContent !== '/work/earlier') throw new Error('project removal must show the whole folder (PR #12 review I5)');
    if (document.activeElement?.textContent !== '취소') throw new Error('project removal must focus Cancel first');
    const dialog = document.querySelector('#m5-remove-title').closest('dialog');
    if (parseFloat(getComputedStyle(dialog.querySelector('.m5-dialog-actions')).gap) < 8) throw new Error('removal buttons need spacing');
    [...dialog.querySelectorAll('button')].find(button => button.textContent === '취소').click();
    if (removed) throw new Error('cancelled project removal mutated catalog');
    // The home now lists every page, most recent first: pick the earlier project by its folder.
    earlierRow().querySelector('.m5-project-overflow summary').click();
    [...earlierRow().querySelectorAll('.m5-project-overflow button')].find(button => button.textContent === '삭제').click();
    await ${waitFor("document.querySelector('#m5-remove-title')?.closest('dialog').open", "reopen removal confirmation")};
    [...dialog.querySelectorAll('button')].find(button => button.textContent === '삭제').click();
    await ${waitFor("!document.querySelector('.m5-home .m5-project-overflow')", "project removed from catalog")};
    if (!removed) throw new Error('project removal not persisted');

    // ADE U2·U3·U4 screens, each measured for rendered contrast in this run's theme.
    // (1) A list that cannot be read keeps the home with its error and retry; it is not the first run (PR #12 review I3).
    window.m5SmokeCatalogEmpty = false; window.m5SmokeCatalogFail = true; window.m5SmokeOpenCancel = true;
    document.querySelector('.m5-home .m5-project-add').click();
    await ${waitFor("document.querySelector('.m5-home:not([hidden]) .m5-project-catalog-list [role=alert]')", "catalog read failure on the home")};
    ${capture("22-home-catalog-error")}
    if (document.querySelector('[data-testid=first-run]')) throw new Error('a failed list read shows the first run');
    window.m5SmokeCatalogFail = false; window.m5SmokeCatalogEmpty = true;
    [...document.querySelectorAll('.m5-home .m5-project-pagination button')].find(button => !button.disabled).click();
    // Read again: the list is empty now (the earlier project was deleted above), so the first run follows.
    await ${waitFor("document.querySelector('[data-testid=first-run]') && !document.querySelector('.m5-home .m5-project-catalog-list [role=alert]')", "catalog read again")};
    // (2) No saved project: the first-run checklist, one action-colored button (the step to do now).
    window.m5SmokeCatalogEmpty = true; window.m5SmokeOpenCancel = true;
    document.querySelector('.m5-home .m5-project-add').click();
    await ${waitFor("document.querySelector('[data-testid=first-run]')", "first-run checklist")};
    ${capture("23-first-run")}
    const actionColor = getComputedStyle(document.documentElement).getPropertyValue('--action-bg').trim();
    const toRgb = hex => 'rgb(' + [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16)).join(', ') + ')';
    const actionButtons = [...document.querySelectorAll('[data-testid=first-run] button')].filter(button => getComputedStyle(button).backgroundColor === toRgb(actionColor));
    if (actionButtons.length !== 1) throw new Error('first run needs exactly one action-colored button, found ' + actionButtons.length);
    if (document.querySelectorAll('[data-testid=first-run] .m5-start-agents li').length !== 2) throw new Error('first run must show both agents with their state');
    // Connection report: the first run's button only opens Settings on that agent, and says so.
    // There that agent's card stands out, its real 'Connect' takes the focus, and one line says
    // that pressing it connects and a browser sign-in may follow. Nothing is connected here.
    const startConnect = document.querySelector('[data-testid=first-run] .m5-start-agents li[data-provider=claude] button');
    if (startConnect?.textContent !== '설정에서 연결' || startConnect.getAttribute('aria-label') !== 'Claude Code: 설정에서 연결') throw new Error('first-run connect must say it opens Settings: ' + startConnect?.textContent);
    const connectionWrites = window.m5SmokeLoginRequests.length;
    startConnect.click();
    const claudeCard = () => document.querySelector('.m5-app-settings .m5-provider-login[data-provider=claude]');
    await ${waitFor("!document.querySelector('.m5-app-settings').hidden && claudeCard()?.classList.contains('m5-provider-login-revealed')", "first run opens Settings on the Claude card")};
    await ${waitFor("document.activeElement === claudeCard().querySelector('.m5-connection-toggle')", "the card's own Connect takes the focus")};
    const revealedToggle = claudeCard().querySelector('.m5-connection-toggle');
    if (revealedToggle.textContent !== '연결하기' || !revealedToggle.classList.contains('m5-btn-primary') || !claudeCard().querySelector('.m5-connection-reveal-help')?.textContent.includes('브라우저')) throw new Error('the asked-for card must show its Connect and what pressing it does');
    if (document.querySelector('.m5-app-settings .m5-provider-login[data-provider=codex]').classList.contains('m5-provider-login-revealed') || document.querySelectorAll('.m5-connection-reveal-help').length !== 1) throw new Error('only the asked-for card stands out');
    if (window.m5SmokeLoginRequests.slice(connectionWrites).some(request => !['diagnose', 'status'].includes(request.action))) throw new Error('opening Settings connected or signed in by itself');
    ${capture("23b-settings-connect-card")}
    document.querySelector('.m5-app-settings > header button').click();
    await ${waitFor("document.querySelector('.m5-app-settings').hidden && document.querySelector('[data-testid=first-run]')", "back to the first run")};
    // Back home without connecting, then Settings > agents the usual way: the request was for
    // that visit only, so no card stands out, no request banner and no extra line remain.
    const revealLeftovers = () => ({
      outlined: document.querySelectorAll('.m5-app-settings .m5-provider-login-revealed').length,
      lines: document.querySelectorAll('.m5-app-settings .m5-connection-reveal-help').length,
      banner: document.querySelector('.m5-app-settings')?.textContent.includes('의 설치와 로그인을 확인하세요') ?? false,
    });
    document.querySelector('.m5-open-preferences').click();
    await ${waitFor("!document.querySelector('.m5-app-settings').hidden", "settings opened the usual way")};
    document.querySelectorAll('.m5-preferences-layout nav button')[2].click();
    await ${waitFor("claudeCard()?.getClientRects().length > 0", "agents page opened the usual way")};
    if (JSON.stringify(revealLeftovers()) !== JSON.stringify({ outlined: 0, lines: 0, banner: false })) throw new Error('an earlier connect request stayed on the agents page: ' + JSON.stringify(revealLeftovers()));
    if (claudeCard().querySelector('.m5-connection-toggle').classList.contains('m5-btn-primary')) throw new Error('an earlier connect request kept the primary Connect');
    ${capture("23c-settings-agents-plain")}
    document.querySelector('.m5-app-settings > header button').click();
    await ${waitFor("document.querySelector('.m5-app-settings').hidden && document.querySelector('[data-testid=first-run]')", "back to the first run again")};
    // The explicit way still asks for the card each time.
    document.querySelector('[data-testid=first-run] .m5-start-agents li[data-provider=claude] button').click();
    await ${waitFor("!document.querySelector('.m5-app-settings').hidden && claudeCard()?.classList.contains('m5-provider-login-revealed') && document.activeElement === claudeCard().querySelector('.m5-connection-toggle')", "the explicit way asks for the card again")};
    document.querySelector('.m5-app-settings > header button').click();
    await ${waitFor("document.querySelector('.m5-app-settings').hidden && document.querySelector('[data-testid=first-run]')", "back to the first run, last time")};
    // (3) The first task of a project: Send stays off until the separate yes (Q9), and the window fits without scrolling.
    window.m5SmokeCatalogEmpty = false; window.m5SmokeOpenCancel = false; window.m5SmokeNoChats = true;
    [...document.querySelectorAll('[data-testid=first-run] button')].find(button => button.textContent === '프로젝트 선택').click();
    await ${waitFor("document.querySelector('.m5-new-task') && !document.querySelector('.m5-new-task').disabled", "project with no task yet")};
    // ADE U7 (rule 7): an empty project — one frame for "nothing yet", one main action, examples as rows.
    document.querySelector('[data-testid=right-tab-changes]')?.click();
    await ${waitFor("document.querySelector('.m5-first-chat.m5-empty-state') && document.querySelector('.m5-task-list-empty')", "empty project")};
    if (document.querySelectorAll('.m5-first-chat .m5-btn-primary').length !== 1 || !document.querySelector('.m5-first-chat .m5-empty-mark')) throw new Error('an empty state has its mark and one main action');
    ${capture("31-empty-project")}
    // PR #16 review M2: the kept rules still style the live screen (computed, not just named in code).
    const tokenColor = name => { const probe = document.createElement('i'); probe.style.color = 'var(' + name + ')'; document.body.append(probe); const value = getComputedStyle(probe).color; probe.remove(); return value; };
    const firstChat = getComputedStyle(document.querySelector('.m5-first-chat'));
    if (firstChat.display !== 'flex' || firstChat.flexDirection !== 'column') throw new Error('the empty project frame lost its layout');
    if (getComputedStyle(document.querySelector('.m5-first-chat-write')).backgroundColor !== tokenColor('--action-bg')) throw new Error('the empty project main action lost its color');
    if (getComputedStyle(document.querySelector('.m5-goal-examples button')).backgroundColor !== tokenColor('--bg-raised')) throw new Error('example rows lost their face');
    if (getComputedStyle(document.querySelector('.m5-task-list-empty')).textAlign !== 'center') throw new Error('the empty task list note lost its layout');
    document.querySelector('.m5-new-task').click();
    await ${waitFor("document.querySelector('.m5-new-chat-dialog')?.open && document.querySelector('.m5-first-chat-confirm')", "first-task window")};
    const firstGoal = document.querySelector('.m5-new-chat-form input');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(firstGoal, 'README를 다듬어 줘');
    firstGoal.dispatchEvent(new Event('input', { bubbles: true }));
    ${capture("24-new-task-first")}
    // Claude Code is not connected after the reload: its member is named on the
    // team, with a way to connect, without blocking the coordinator's task.
    if (!document.querySelector('.m5-new-chat-dialog .m5-role-chip-off') || document.querySelector('.m5-new-chat-dialog .m5-new-task-member-connect')?.textContent !== '연결하기' || document.querySelector('.m5-new-chat-dialog .m5-new-task-connect')) throw new Error('a member whose agent is not connected must be named without blocking the task');
    const send = document.querySelector('.m5-new-chat-dialog [type=submit]');
    const confirmBox = document.querySelector('.m5-first-chat-confirm');
    if (send.getBoundingClientRect().bottom > innerHeight || confirmBox.getBoundingClientRect().bottom > send.getBoundingClientRect().top) throw new Error('send or the first-task yes is out of view');
    if (!send.disabled) throw new Error('send must wait for the first-task yes (Q9)');
    // The yes opens once the project's permissions are read; a click before that is
    // lost (a slow CI runner timed out here, run 45854467204). Wait, then answer.
    await ${waitFor("!document.querySelector('.m5-first-chat-confirm input').disabled", "first-task yes ready")};
    if (!document.querySelector('.m5-new-chat-dialog [type=submit]').disabled) throw new Error('send must wait for the first-task yes (Q9)');
    document.querySelector('.m5-first-chat-confirm input').click();
    await ${waitFor("!document.querySelector('.m5-new-chat-dialog [type=submit]').disabled", "send after the first-task yes")};
    // QA F2: the project's team as stored now has a planning role without a model (a fresh
    // team). Read again from the team page; back on the draft the separate yes is asked again.
    window.m5SmokeBlankModelRoles = ['planning'];
    [...document.querySelectorAll('.m5-new-chat-dialog button')].find(button => button.getAttribute('aria-label') === '이 프로젝트의 팀 역할 바꾸기').click();
    await ${waitFor("document.querySelector('.m5-settings-dialog')?.open", "QA F2: team page from the first task")};
    [...document.querySelectorAll('.m5-settings-dialog button')].find(button => button.textContent === '저장된 설정 다시 불러오기').click();
    await ${waitFor("document.querySelectorAll('.m5-settings-dialog .m5-team-select').length === 4", "QA F2: team without a planning model read")};
    [...document.querySelectorAll('.m5-settings-dialog button')].find(button => button.textContent === '작성 중인 새 작업으로 돌아가기').click();
    await ${waitFor("document.querySelector('.m5-new-chat-dialog')?.open && !document.querySelector('.m5-settings-dialog') && !document.querySelector('.m5-first-chat-confirm input').disabled", "QA F2: back on the first task")};
    if (document.querySelector('.m5-new-chat-form input').value !== 'README를 다듬어 줘') throw new Error('QA F2: the drafted goal was lost on the way');
    // The window reads the project's permissions again on its return and clears the yes
    // when they arrive: give the yes again until Send opens (it is never given twice).
    await ${waitFor("(() => { const yes = document.querySelector('.m5-first-chat-confirm input'); if (yes && !yes.disabled && !yes.checked) yes.click(); return !document.querySelector('.m5-new-chat-dialog [type=submit]').disabled; })()", "QA F2: send after the yes again")};
    // Send fills the missing model from the recommendation; the list cannot be read
    // now, so the window says so with 'Try again' and Send waits. No detour via settings:
    // a changed connection checks again by itself, and 'Try again' does on request.
    const sendFirst = () => document.querySelector('.m5-new-chat-dialog [type=submit]');
    const recommendFailed = () => document.querySelector('.m5-new-chat-dialog .m5-new-task-recommend-failed');
    const codexQueries = () => window.m5SmokeModelQueries.filter(runtime => runtime === 'codex').length;
    sendFirst().click();
    await ${waitFor("recommendFailed() && sendFirst().disabled", "QA F2: a recommendation that cannot be read")};
    if (recommendFailed().getAttribute('role') !== 'alert' || [...recommendFailed().querySelectorAll('button')].map(button => button.textContent).join() !== '다시 시도' || !recommendFailed().textContent.includes('기획')) throw new Error('QA F2: the failed recommendation needs its roles and one retry');
    ${capture("24b-new-task-recommend-failed")}
    // Reconnected while the provider is still busy: checked again by itself (one more read), still failing.
    let before = codexQueries();
    await window.m5SmokeConnect('codex', false);
    await window.m5SmokeConnect('codex', true);
    await ${waitFor("codexQueries() > before && recommendFailed() && sendFirst().disabled", "QA F2: a changed connection checks again by itself")};
    // The provider is back: the next reconnection recovers on its own (roles not saved, Send on).
    window.m5SmokeModelFailures = {};
    before = codexQueries();
    await window.m5SmokeConnect('codex', false);
    await window.m5SmokeConnect('codex', true);
    await ${waitFor("codexQueries() > before && !recommendFailed() && !sendFirst().disabled && document.querySelector('.m5-new-chat-dialog .m5-team-unselected')", "QA F2: recovered after reconnecting, without saving roles")};
    ${capture("24c-new-task-recommend-recovered")}
    // Later the provider is busy again (the remembered list is old by then: the page clock moves
    // on 7 hours, test only). Send fails the same way; once the provider is back, 'Try again' alone recovers.
    const realNow = Date.now;
    Date.now = () => realNow() + 7 * 60 * 60 * 1000;
    try {
      window.m5SmokeModelFailures = { codex: 'synthetic provider busy' };
      sendFirst().click();
      await ${waitFor("recommendFailed() && sendFirst().disabled", "QA F2: failing again on Send")};
      window.m5SmokeModelFailures = {};
      before = codexQueries();
      [...recommendFailed().querySelectorAll('button')].find(button => button.textContent === '다시 시도').click();
      await ${waitFor("codexQueries() > before && !recommendFailed() && !sendFirst().disabled", "QA F2: 'Try again' recovers")};
    } finally { Date.now = realNow; }
    window.m5SmokeBlankModelRoles = [];
    document.querySelector('.m5-new-chat-dialog header button').click();
    await ${waitFor("!document.querySelector('.m5-new-chat-dialog').open", "first-task window closed")};
    // (4) The switcher: other projects with when they were opened, adding one at the bottom.
    // ADE multi-project: a team at work in another project shows on the switcher and its row.
    window.m5SmokeOtherProjectWorking('running');
    await ${waitFor("document.querySelector('[data-testid=project-switcher] .m5-switcher-others-running')", "other project working mark")};
    document.querySelector('[data-testid=project-switcher]').open = true;
    await ${waitFor("document.querySelector('.m5-switcher-projects li')", "switcher list")};
    await ${waitFor("[...document.querySelectorAll('.m5-switcher-projects li')].some(item => item.dataset.path === '/work/earlier' && item.querySelector('.m5-badge-running'))", "other project working badge")};
    ${capture("25-switcher")}
    // ADE multi-project P4: every project's tasks in one place.
    window.m5SmokeInbox = [
      {projectId: "earlier_project", chatId: "chat_earlier", goal: "로그인 화면 다듬기", state: "needsAttention", updatedAt: new Date().toISOString(), waiting: false, working: false},
      {projectId: "smoke_project", chatId: "chat_smoke_run", goal: "할 일 목록에 마감일 넣기", state: "running", updatedAt: new Date().toISOString(), waiting: false, working: true},
      {projectId: "earlier_project", chatId: "chat_earlier_wait", goal: "검색 결과 정렬", state: "running", updatedAt: new Date().toISOString(), waiting: true, working: false},
      {projectId: "smoke_project", chatId: "chat_smoke_done", goal: "README 정리", state: "reviewReady", updatedAt: new Date().toISOString(), waiting: false, working: false},
    ];
    // A run notice makes the screen read the inbox again shortly.
    window.m5SmokeOtherProjectWorking('succeeded');
    await ${waitFor("document.querySelector('[data-testid=task-inbox] .m5-notification-count')", "inbox count")};
    document.querySelector('[data-testid=task-inbox]').open = true;
    await ${waitFor("document.querySelectorAll('[data-testid=task-inbox] .m5-inbox-item').length === 4", "inbox items")};
    if (!document.querySelector('[data-testid=task-inbox]').innerText.includes('차례를 기다리는 중')) throw new Error('inbox waiting line missing');
    ${capture("35-task-inbox")}
    document.querySelector('[data-testid=task-inbox]').open = false;
    window.m5SmokeInbox = [];
    if (document.querySelector('.m5-switcher-projects').innerText.includes('/work/')) throw new Error('switcher shows folder paths');
    document.querySelector('[data-testid=project-switcher]').open = false;
    // (5) Settings: notifications (kinds and tidying) and this project in groups.
    document.querySelector('.m5-open-preferences').click();
    [...document.querySelectorAll('.m5-preferences-layout > nav button')].find(button => button.textContent === '알림').click();
    await ${waitFor("document.querySelectorAll('[data-testid=notification-kinds] input[role=switch]').length === 3", "notification settings")};
    ${capture("26-settings-notifications")}
    [...document.querySelectorAll('.m5-preferences-layout > nav button')].find(button => button.textContent === '프로젝트 설정').click();
    await ${waitFor("document.querySelector('.m5-app-settings .m5-permission-options input')", "this project's settings")};
    ${capture("27-settings-project")}
    if ([...document.querySelectorAll('.m5-preferences-content > section:not([hidden]) > *')].some(node => !node.matches('h3, .m5-group-label, .m5-settings-group, .m5-project-permissions, .m5-project-location, .m5-project-list-back, .m5-settings-intro'))) throw new Error('settings page is made of groups and rows only');
    document.querySelector('.m5-app-settings > header button').click();

  })()`);
  if (window.isVisible() || window.isFocused()) throw new Error("renderer smoke captured desktop focus");
  // The probe itself must see what it is for: known-bad combinations are caught.
  const probeSanity = await window.webContents.executeJavaScript(`(async () => {
    const box = document.createElement("div");
    box.style.cssText = "position:fixed;inset:20px auto auto 20px;z-index:99;padding:8px;background:var(--bg-app)";
    box.innerHTML = '<p style="color:#777;background:#888">low contrast</p>'
      + '<button class="m5-btn-primary" disabled style="background:var(--action-bg);opacity:1">disabled primary</button>'
      + '<div class="m5-segmented"><button type="button" aria-pressed="true" style="box-shadow:none">chosen</button></div>'
      + '<input style="border:1px solid var(--bg-app);background:var(--bg-app)">';
    document.body.append(box);
    try { return (await window.m5SmokeMeasureOnly("probe-sanity")).failures.map(failure => failure.kind); } finally { box.remove(); }
  })()`);
  for (const kind of ["text", "disabled-action", "segmented-chosen-edge", "input-edge"]) if (!probeSanity.includes(kind)) throw new Error(`rendered contrast probe missed ${kind}: ${JSON.stringify(probeSanity)}`);
  // Rendered contrast across every capture point, in this run's theme.
  const contrastFailures = contrastResults.flatMap(result => result.failures);
  const contrastReport = { theme: process.env.M5_SMOKE_THEME || "system", screens: contrastResults.length, checked: contrastResults.reduce((sum, result) => sum + result.checked, 0), failures: contrastFailures.length };
  if (captureDirectory) writeFileSync(resolve(captureDirectory, "rendered-contrast.json"), JSON.stringify({ ...contrastReport, details: contrastResults }, null, 1));
  process.stdout.write(JSON.stringify({ renderedContrast: contrastReport }) + "\n");
  if (contrastResults.length < 20) throw new Error(`rendered contrast measured only ${contrastResults.length} screens`);
  if (contrastFailures.length) throw new Error(`rendered contrast below the minimum: ${JSON.stringify(contrastFailures.slice(0, 25))}`);
  window.webContents.debugger.detach();
  await window.close();
  app.exit(0);
}).catch(fail);
