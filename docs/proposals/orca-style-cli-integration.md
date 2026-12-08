# Orca식 단순 CLI 연동 설계 (제안, 2026-12-04)

> **상태**: 오너가 결정 1A·2A·3A로 승인했다(2026-12-04, e3225). **1단계는 `orca/ade-orca-style-stage1` 브랜치에 구현됐고 main·feature/ade에는 아직 합쳐지지 않았다.** 1단계에서 실제로 바뀐 동작은 `docs/architecture.md`의 "Orca식 1단계" 절과 `docs/history.md`가 현재 사실이다. 이 문서는 2·3단계(앱 전용 로그인·프로필 코드 삭제, 수동 정리 버튼, 개인 설정 선택 등)의 **제안**으로 남는다 — 현재 동작으로 인용하지 말 것.
>
> **1단계 후속 결정(2026-12-08, 오너 확정)**: D1-B — 사용자 `~/.codex/AGENTS.md`가 Codex 지시문에 들어가는 동작을 수용하고 설정 화면에 안내한다. D2 — Codex 내장 sandbox의 디스크 읽기 허용을 1단계에서 수용한다(쓰기·`.git`·네트워크 차단 유지). 상세는 아래 §6. `-c` 읽기 제한은 2단계 과제로 남는다.
>
> 원래 제목: “Orca식 단순 CLI 연동 설계안 (읽기 전용, 2026-12-04)”. 아래 본문은 승인 당시 그대로다(§0의 정리 기록 포함).

- 기준: `feature/ade` 7fa5e764. 코드는 바꾸지 않았다. 크기와 기간은 코드 규모를 보고 잡은 추정치다.
- 작성: Claude Opus 5.5 (Orca worker, task_24634b1849c4)

## 0. B·D 임시 패치 정리 기록

- 로컬 브랜치 `orca/ade-claude-21333-compat`는 커밋 0개였다(HEAD = 7fa5e764). 작업 트리 변경 10개 파일과 새 시험 파일을 버리고 브랜치를 삭제했다.
- 원격 확인: `git ls-remote --heads origin orca/ade-claude-21333-compat` 결과가 0줄이다. push, PR, CI는 없었다.
- 내가 띄운 시험 프로세스는 남아 있지 않다. 다음 두 가지도 모두 정리했다.
  - 수정 전 확인용 임시 worktree(scratchpad)
  - 그 빌드 폴더 `target/prefix-check`
- 참고용 사본: 버린 diff와 시험 파일을 scratchpad의 `abandoned-claude-21333-compat.patch`로 남겼다. 저장소 밖이다.
- 오너 미리보기(PGID 44044)는 건드리지 않았다.

## 1. 원칙: 보내는 설정은 유지, 받는 보고는 믿고 넘긴다

깨지는 원인은 한 가지다. 앱이 **CLI가 되돌려 보내는 보고**를 엄격하게 비교하는 구조라서, CLI가 업데이트로 새 필드나 플러그인을 하나만 더해도 전체 실행이 멈춘다. 지난 이틀의 두 장애가 그랬다.

- Codex 0.173: `config/read`에 `credentials:null`이 추가됐다.
- Claude 2.1.333: init에 `cc-plugin-verbs`가 추가됐다.

새 구조의 규칙:

1. **CLI에 보내는 지시는 그대로 둔다.** 작업 폴더(cwd = worktree), 도구 목록, 권한 모드, 샌드박스 플래그(`--settings`, `-c sandbox…`)를 계속 보낸다. 집행은 CLI가 한다.
2. **CLI가 보낸 보고를 앱 쪽 동등성 검사로 막지 않는다.** init이나 config의 모양, 모르는 필드, 모르는 알림은 기록만 하고 넘긴다. 실행을 멈추는 것은 프로세스 종료, 프로토콜 파싱 불가, 사용자 취소뿐이다.
3. **CLI와 로그인은 사용자의 것을 쓴다.** 로그인 셸의 PATH로 찾은 `claude`와 `codex`, 그리고 사용자의 `~/.claude`·`~/.codex` 로그인을 그대로 쓴다. 앱은 토큰과 키체인을 직접 읽지 않는다. CLI가 자기 키체인 항목을 스스로 읽는다.
4. **앱의 핵심 가치는 그대로 둔다.** 역할 배정과 팀 오케스트레이션, worktree 격리, diff 검토, 합치기·적용·되돌리기, 앱이 하는 커밋.

## 2. 경계표

### 2.1 바꿀 것 (제거하거나 완화)

| 영역 | 현재 (파일·모듈) | 바뀐 모습 | 단계 |
|---|---|---|---|
| CLI 찾기 | `provider_executable.rs` `open_claude_signed`/`open_codex_signed`(codesign 팀 ID 고정, 경로 바꿔치기 감시). `provider_login_manager.rs` 후보 경로(`/Applications/{ChatGPT,Codex}.app`, `~/.local/bin`, "PATH 탐색 금지"). `provider_claude_login.rs` `select_executable` | 새 모듈 `cli_locator`(가칭): `$SHELL -lc 'command -v claude'`(codex도 같다)로 찾고, 설정에 경로를 직접 적을 수 있다. 기존 앱 번들 후보는 대체 경로로만 남긴다. `--version`으로 버전만 기록하고 codesign은 하지 않는다 | 1 |
| 실행 환경 | `provider_login_gate.rs`(환경 비움). Claude `launch.rs`는 `CLAUDE_CONFIG_DIR=앱 프로필`, `PATH=/usr/bin:…`. Codex `provider_preflight_session.rs` `discovery_environment`는 `HOME=CODEX_HOME=앱 프로필`, 고정 PATH | 로그인 셸의 `PATH`·`HOME`·로케일을 물려받는다. `CLAUDE_CONFIG_DIR`와 `CODEX_HOME`은 지정하지 않는다(기본 `~/.claude`·`~/.codex`). API 키와 프록시 변수는 계속 넘기지 않는다 | 1 |
| Claude 응답 검증 | core `claude_init.rs`(tools, mcp, skills, plugins 허용 목록, agents, plugin_errors를 정확히 비교). `claude_control.rs` 모델 목록 정확 해석. `claude_session.rs` `for_native_builtin_guards`. `claude_events.rs` 모르는 형식은 `Err`. sidecar `preparation/claude.rs` `matches_init_receipt`·`receipt.matches` | init에서는 `session_id` 존재와 `cwd` 일치만 확인한다(잘못된 폴더 방지). 나머지는 관측값으로 기록한다. 모델은 목록에 없어도 선택값을 그대로 넘긴다. 모르는 이벤트는 무시한다 | 1 |
| Codex 응답 검증 | core `codex_preflight.rs`·`/exchange.rs`·`/named_config.rs`(이름 붙은 권한 정책 엄격 비교), `/layers.rs`(설정 계층), `codex_profile_config.rs`(앱 프로필 `config.toml` 작성). sidecar `provider_preflight_session/named_permissions.rs`·`vendor_launch.rs`. `codex_events/stream.rs`의 `UNHANDLED_NOTIFICATIONS`, `deny_unknown_fields` | 이름 붙은 정책(`elsecrew-snapshot`)과 `config/read`·`configRequirements/read`·`permissionProfile/list` 비교를 없앤다. 권한은 실행 인자 `-c sandbox_mode="workspace-write"`(읽기 역할은 `read-only`)와 `approval_policy`, 기능 끄기 `-c`로 보낸다. 사용자 `~/.codex/config.toml`에는 쓰지 않는다. 모르는 알림과 필드는 무시한다 | 1 |
| 연결 관문 | `lib.rs` `require_provider_connection`(앱 연결 토글이 꺼져 있으면 `providerDisconnected`). `application-settings-v1/provider-connections.json` | "CLI를 찾았고 로그인되어 있음"을 실시간으로 확인해 판정한다. 1단계에서는 토글을 그 판정의 결과로 둔다 | 1 → 2 |
| 앱 전용 로그인·갱신 | `provider_claude_login.rs`, `provider_claude_refresh.rs`(OAuth 직접 갱신), `provider_claude_profile.rs`, `provider_login_manager.rs`·`provider_login_session.rs`(Codex 로그인), `provider_profile.rs`·`provider_profile/*`(앱 프로필 준비), `provider_claude_session/discovery/status.rs` | 제거한다. 로그인 상태는 `claude auth status`와 Codex `account/read`로만 읽는다. 로그인이 안 되어 있으면 "터미널에서 `claude` 또는 `codex login`을 해 주세요" 안내 하나를 보여 준다 | 2 |
| 설치·업데이트 | `provider_install_owner.rs`·`provider_install_owner/*`(약 2.9k줄), `install_lifecycle.rs`(core) | 제거한다. 설치는 공식 안내 링크로 대신한다 | 2 |
| 네트워크·샌드박스 후보 | `provider_model_proxy*`(로컬 CONNECT 중계), `provider_runtime_sandbox.rs`(제품 미연결 후보), `provider_permission_probe.rs`(시험 전용) | 1단계에서 실행 경로에서 뺀다. 2·3단계에서 삭제한다 | 1 → 3 |
| 사용량 | electron `claude-usage.ts`(앱 키체인 항목에서 OAuth 토큰을 읽어 `api/oauth/usage` 호출). Codex는 `account/rateLimits/read` | Claude 사용량은 앱이 토큰을 읽지 않는 방식으로 바꾸거나 숨긴다(결정 표 밖. 1단계는 숨김). Codex는 기존 RPC를 유지한다 | 1 |
| 화면 | `src/m5/provider-login*.ts(x)`, `login-guide.ts`, `provider-install.tsx`, `use-provider-connections.ts`·`provider-connections.ts`, `model-catalog.ts`의 `isCodexPolicyMismatch`. contracts `provider-login-v1.ts`·`provider-install-v1.ts` | 에이전트 설정을 하나로 줄인다: 감지 상태(경로, 버전, 로그인 여부), 경로 지정, 다시 확인. 정책 불일치 문구는 제거한다 | 2 |
| 실행 기록 계약 | `claude_preflight`(`credentialsPresent`, 실행 파일 digest, `requestedLaunchPolicyDigest`), `native_transport`, `provider_run_fence`(앱 프로필 lease 파일) | 실행 파일은 경로와 버전만 기록하고 digest는 뺀다. fence는 앱 데이터 폴더의 실행 잠금으로 옮긴다. 옛 기록을 읽는 호환은 유지한다 | 1 |

### 2.2 그대로 둘 것

| 영역 | 파일·모듈 | 메모 |
|---|---|---|
| 작업 공간 격리 | `project/git_worktree.rs`, `git_preparation.rs`, `project.rs`의 worktree·shadow git, `storage/reopen/snapshot/workspace.rs` | cwd = worktree 원칙은 그대로다 |
| diff·적용·되돌리기 | `project/application/**`(review, intent, writer), 합치기·복원 흐름 | 변경 없음 |
| 팀 오케스트레이션 | `orchestration.rs`, `orchestration_dispatch.rs`, `chat.rs`, 역할 V3 스키마 | 변경 없음 |
| 실행 소유·정리 | `provider_login_process.rs`(이름과 달리 모든 공급자 프로세스의 소유와 정리 담당), `provider_login_io.rs`, core `proctree`, `agent_runtime.rs` 회복, `provider_fence.rs` | 앱 프로필 결속 부분만 걷어낸다. 프로세스 추적, 취소, 종료 확인은 남긴다 |
| 승인 경로 | `agent_runtime/approval.rs`, Claude `--permission-prompt-tool stdio`, Codex 승인 요청, `preparation/activity.rs`, `secret_mask.rs` | 결정 1에서 A안이면 그대로 둔다 |
| 출력 저장 | `storage/agent_output.rs`, 원장, compaction | 변경 없음 |
| Claude 실행 인자 중 안전 설정 | `--tools`, deny 규칙(`.git`, `.claude`, source), `sandbox` 설정 | 보내는 것은 유지한다. init에서 되돌려 받는 확인만 없앤다 |

## 3. 단계별 구현 순서

### 1단계: 실행 정상화 (목표: 로컬에서 Claude와 Codex가 둘 다 안정적으로 실행됨)

추정 규모: Rust 약 1.5~2.5k줄 변경, 대부분 삭제와 분기 제거. 2~4일.

- 1a. **CLI 찾기와 환경**: `cli_locator` 추가. 두 공급자의 실행 경로에서 codesign과 앱 프로필 환경을 뺀다(2.1 첫 두 줄).
- 1b. **Claude 완화**: init·control·events를 관측 위주로 바꾼다(2.1). `credentialsPresent`는 `claude auth status`로 확인한다.
- 1c. **Codex 완화**: 이름 붙은 정책과 설정 비교를 제거하고 `-c` 인자로 권한을 보낸다. `model_proxy`를 우회한다. 스트림에서 모르는 알림을 허용한다.
- 1d. **연결 판정**: `require_provider_connection`을 "감지와 로그인"으로 바꾼다. Claude 사용량은 숨긴다.
- 검증:
  - 오프라인: 가짜 CLI 스크립트로 새 필드·플러그인·알림이 와도 끝까지 실행되는지 본다. core·sidecar 시험의 기대값을 바꾼다.
  - 로컬 실제 CLI: 빈 프로필과 가짜 키로 init·thread 시작까지 확인한다. 계정이 필요 없다.
  - 오너 실계정(승인 필요): Claude와 Codex로 읽기 역할과 편집 역할을 각 1회 실행해, worktree 밖이나 `.git`에 쓰기가 막히는지 확인한다.

### 2단계: 앱 전용 로그인·설치·연결 UI 정리와 데이터 정리

추정 규모: Rust 약 8~10k줄 삭제, TS 약 2~3k줄 삭제, 시험 정리 포함. 3~5일.

- 앱 로그인, 갱신, 설치 모듈과 화면을 제거한다(2.1). contracts에서 `provider-login-v1`과 `provider-install-v1`을 폐기하고, IPC 채널도 정리한다.
- 에이전트 설정 화면을 하나로 만든다: 감지 상태, 경로 지정, 다시 확인, 로그인 안내.
- 옛 데이터를 처리한다(결정 3): 앱 프로필 폴더, 앱 키체인 항목(`Claude Code-credentials-<프로필 해시>`), `provider-connections.json`, 설치 journal.
- Codex 읽기 범위를 다시 본다(결정 D2 후속): 내장 `workspace-write` sandbox는 디스크 읽기를 막지 않는다. `-c` 인자로 읽기를 작업 공간 중심으로 좁힐 수 있는지 실측하고, 좁힐 수 있으면 적용한다. 좁힐 수 없으면 그 근거를 기록한다.
- 검증:
  - `npm test`, `pnpm build`, `pnpm test:harness`, renderer smoke. 로그인·설치 단계를 상태 확인 화면으로 바꾼 뒤 돌린다.
  - 기존 사용자 데이터를 연 채로 앱을 시작했을 때 실행 기록과 작업 목록이 그대로 열리는지 확인한다.

### 3단계 (선택): 남은 엄격 코드 삭제와 문서 정리

추정 규모: 1~2일.

- core에서 쓰이지 않는 엄격 모듈을 삭제한다: `named_config`·`layers`·`codex_profile_config`, init 허용 목록 분기, `provider_runtime_sandbox`, `provider_permission_probe`.
- `docs/architecture.md`, `CLAUDE.md`·`AGENTS.md`(같은 내용 유지), `docs/history.md` 핵심 결정을 갱신한다.
- Windows 실행 경로는 같은 단순 구조로 따로 연다.

## 4. 호환성과 보안 경계 변경점

### 4.1 보안 경계

| 바뀌는 것 | 영향 | 남는 보호 |
|---|---|---|
| codesign 검증 제거 | PATH 앞에 끼어든 가짜 `claude`·`codex`가 실행될 수 있다(사용자 터미널과 같은 신뢰 수준) | 설정에 경로를 고정할 수 있다. 화면에 경로와 버전을 보여 준다 |
| 사용자 로그인 재사용 | 앱 실행이 사용자의 터미널 세션과 사용량을 공유한다. 동시 실행 때 토큰 갱신 잠금은 CLI가 스스로 처리한다(2.1.328 `.oauth_refresh.lock`, Codex `auth.lock`) | 앱이 토큰과 키체인을 직접 읽지 않는다. 앱의 Claude 직접 갱신(`provider_claude_refresh`)은 사용자 토큰에 쓰면 안 되므로 반드시 제거한다 |
| init·config 엄격 비교 제거 | 사용자 설정이 섞이거나 공급자가 기본값을 바꿔도 앱이 감지하지 못한다 | 권한은 매 실행 인자로 다시 보낸다. 앱 승인 카드(결정 1 A), worktree 격리, diff 검토, 앱 커밋은 그대로다 |
| 네트워크 중계 제거 | Codex가 직접 네트워크를 쓴다 | 명령 실행 네트워크는 `sandbox_workspace_write.network_access=false`로 계속 막는다 |

### 4.2 기존 데이터

- `.local-run-data`: 미리보기 전용이라 제품과 무관하다. 앞으로 미리보기의 `--user-data-dir`에 있는 앱 프로필은 쓰이지 않게 된다.
- 앱 프로필 `m5/claude-profile-v1`·`codex-profile-v1`과 앱 키체인 항목: 1단계부터 읽지 않는다. 처리 방식은 결정 3에 따른다.
- 원장의 실행 기록(`claude_preflight`, `provider_run_fence` 등)은 읽기 호환을 유지한다. 새 실행은 단순화된 필드를 쓴다. 스키마 버전 판단은 1단계 설계 때 정한다(추정).

### 4.3 시험

| 대상 | 처리 |
|---|---|
| core `claude_init` 시험 | 거절을 기대하는 시험을 "관측하고 통과"로 바꾼다 |
| core `named_config`·`exchange` 시험(어제 추가한 0.173 시험 포함) | 삭제한다 |
| sidecar `chat/tests/claude_native.rs` bad-init·plugin 케이스 | 기대값을 갱신한다 |
| `provider_claude_session` launch 인자 시험 | 기대값을 갱신한다 |
| `provider_preflight_session` 환경 시험(`CODEX_HOME` 단정) | 기대값을 갱신한다 |
| `provider_executable`·`provider_login_manager` 후보 시험 | 삭제하거나 새로 쓴다 |
| 프런트 `m5-provider-login*`, `m5-provider-install-contract`, `m5-install-ui-probe`, `m5-claude-usage`, `m5-codex-policy-mismatch` | 2단계에서 삭제하거나 새로 쓴다 |
| 프런트 `m5-electron-bridge`·`m5-electron-security`(채널 목록), `m5-ade-screens-u5-u6` | 2단계에서 갱신한다 |
| renderer smoke의 로그인·연결 단계(약 22곳) | 2단계에서 갱신한다 |
| `tests/m5-preview-policy.test.mts` | 결과 미리보기(CSP·경로) 시험이라 **영향 없음** |

### 4.4 기존 원칙과의 충돌 (문서 갱신 대상)

- `CLAUDE.md`·`AGENTS.md` 73행: "앱 전용 로그인 … 기존 터미널 인증을 자동 재사용하지 않는다"가 정반대가 된다. 두 파일을 같이 고친다.
- `docs/architecture.md` 402행 "원래 터미널 인증은 읽거나 복사하지 않는다": "앱은 읽지 않고 CLI가 스스로 쓴다"로 바꿔 유지할 수 있다.
- `docs/history.md` 핵심 결정의 두 항목을 대체한다.
  - "Claude 내장 mod와 safe-mode(2026-10-08)": 조직 가드만 허용, 그 밖의 플러그인은 거절.
  - "Codex 버전 변화와 권한 정책 비교(2026-12-03)".
- "에이전트는 `.git`을 읽을 수만 있고 커밋은 앱이 한다"는 유지된다. 다만 Codex 쪽 집행이 이름 붙은 정책에서 `-c sandbox` 인자로 바뀌므로, 1단계 실계정 확인 항목에 넣는다.
- `docs/proposals/m5-coding-agent-ide.md`의 안전 계약(fail-closed 공급자 관측)은 새 원칙(보내는 설정은 유지, 받는 보고는 관측)으로 고쳐 쓴다.

## 5. 오너 결정 표

| # | 결정 | 선택지 | 추천 |
|---|---|---|---|
| 1 | 도구 사용 승인 | **A.** 지금처럼 앱 승인 카드를 쓰고, 프로젝트 동의 시 자동 허용(Claude `--permission-prompt-tool stdio`, Codex `on-request`). **B.** CLI 자체 모드로 맡김(Claude `acceptEdits`, Codex `--full-auto`). 앱은 결과 diff만 검토 | **A.** 이미 동작하는 흐름이다. 비개발자에게 명령 실행 확인이 필요하다. B는 나중에 프로젝트별 옵션으로 추가할 수 있다 |
| 2 | 사용자의 CLI 개인 설정(CLAUDE.md, `~/.claude` hooks·MCP·플러그인, `~/.codex` MCP) | **A.** 로그인만 재사용하고, 개인 설정과 MCP는 지금처럼 끈다(`--setting-sources ""`, `--strict-mcp-config`, Codex `features.*=false`). **B.** Orca처럼 전부 불러온다 | **A**(1단계). 예측 가능성이 높고 hooks·MCP가 승인을 우회할 여지가 작다. 원하면 나중에 프로젝트별로 켜는 옵션(B)을 추가한다 |
| 3 | 옛 앱 프로필·키체인 항목 | **A.** 자동으로 지우지 않고 설정에 '이전 앱 로그인 정리' 버튼 제공. **B.** 업데이트 때 자동 삭제. **C.** 그대로 둠 | **A.** 2026-11-12 "기존 데이터 자동 이전·삭제 안 함" 결정과 일치한다 |

## 6. 1단계 후속 오너 결정 (2026-12-08 확정)

1단계 구현 중 실측으로 생긴 두 질문에 오너가 답했다. 1단계의 현재 사실은 `docs/architecture.md` "Orca식 1단계" 절과 `docs/history.md`에 있다.

| # | 질문 | 확정 | 반영 |
|---|---|---|---|
| D1 | 사용자 `~/.codex/AGENTS.md`가 Codex 요청 지시문에 들어간다. `project_doc_max_bytes=0`·`features.agents_md=false`·`instructions=""`로 끌 수 없었고, 로그인 폴더를 함께 쓰는 한 끌 방법이 없다 | **B.** 그대로 수용하고 설정 화면에 안내한다 | 설정 → 에이전트 → "사용하는 프로그램" 아래 안내 문구(`m5.cliPaths.codexInstructions`, ko·en) |
| D2 | Codex 내장 `workspace-write` sandbox는 디스크 읽기를 막지 않는다. 옛 이름 정책보다 읽기 범위가 넓다 | 1단계에서 수용한다. 쓰기는 작업 공간뿐, `.git` 읽기 전용, 네트워크 차단은 유지한다 | `-c` 인자 읽기 제한은 2단계에서 재검토한다(§3 2단계) |
