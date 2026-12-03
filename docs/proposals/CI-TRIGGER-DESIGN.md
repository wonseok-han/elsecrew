# CI 트리거 분리 설계 (제안)

> **2026-12-03 적용 상태(이 문단이 최신)**: 안 2가 적용됐다. PR #31(`b3dc9b41`, squash)과 PR #30(`fa9e21da`)이 `feature/ade`에 병합됐고, `main`은 `fa9e21da`로 fast-forward됐다. Ruleset 2개가 active다(`28647028` main strict, `28647029` feature/ade non-strict, §6-5). 운영 기준(통과 기준·PR 필수·재실행 기준)은 §6-6, 시험 결과는 §10.4다. 남은 확인은 Ruleset 활성 뒤 `CLEAN` 전이 하나로, Ruleset 적용 뒤 첫 실제 PR(이 문서 갱신 PR)에서 확인한다. 현재 사실의 기준은 `docs/history.md` 핵심 결정·발견이고, 이 문서의 나머지 본문은 설계 당시 기록이다.
>
> (설계 당시 안내) **제안 문서다. 현재 동작이 아니다.** 추천안(안 2)의 workflow 변경은 시험 PR #31(`orca/ade-ci-trigger` → `feature/ade`, 머지 금지)에만 있다. 병합·ruleset·브랜치 보호는 하지 않았다. 오너 승인 뒤 아래 "적용 절차"대로 적용한다.
>
> **2026-12-03 2차 갱신(독립 검토 반영)**: 판정 잡 이름을 `CI gate (PR)`와 `CI gate (push)`로 나누고 workflow 파일도 나눴다(§0.2). 1차 시험(74833d1e까지)은 옛 이름 `CI gate` 기준이고 §10.1에 따로 둔다.
>
> 작성 2026-12-03, 기준 `main` = cfb92015. 작성 Claude Opus 5.5 (claude-opus-5-5).

## 0. 요약

- **문제**: 오너는 중간 저장용 push를 허용하지만, push마다 전체 CI(Actions 7개 + GitGuardian 1개 = 체크 8개, macOS sidecar 4묶음 포함)가 돌면 안 된다.
- **추천(안 2)**: 초안(draft) PR과 PR 없는 브랜치 push에서는 전체 CI를 돌리지 않는다. 검토 준비(`ready_for_review`), 초안 아닌 PR의 새 커밋, `main`·`feature/ade` 변화, 수동 실행(`workflow_dispatch`)에서만 돈다. 필수 검사는 **PR 전용 판정 잡 `CI gate (PR)` 하나 + `GitGuardian Security Checks`** 로 둔다. `CI gate (PR)`는 `if: always()`로 항상 돌고, 초안이면 "CI 미검증(초안)"으로 실패하며, 판정 시점의 PR 최신 head이고 무거운 검사가 모두 정확히 `success`일 때만 통과한다. `main`·`feature/ade` push와 수동 실행은 별도 workflow(`CI push`)의 `CI gate (push)`가 그 SHA의 결과만으로 판정한다. 이 이름은 필수로 두지 않는다.
- **이유**: GitHub는 잡 수준 `if`로 건너뛴 잡을 "Success"로 보고한다. 개별 잡 이름을 필수로 두고 초안에서 건너뛰면, 그 건너뜀이 필수 검사 통과로 계산돼 보호를 우회한다(§3).
- **중복 실행**: PR마다 concurrency 그룹 하나, 새 이벤트가 오면 진행 중 실행 취소. `main`·`feature/ade` push와 수동 실행은 취소하지 않는다(§4).
- **현재 저장소에는 GitHub가 강제하는 필수 검사가 없다**(§1.2). 지금의 "8개 통과"는 조정자가 지키는 관례다. 안 2를 적용하면 관례도 "`CI gate (PR)`가 초록인가"로 바꿔야 한다. "빨간 것이 없음"으로 세면 건너뛴(회색) 잡을 통과로 오인한다.

## 0.1 오너 결정 (2026-12-03, 실시험 승인과 함께)

- 초안 PR에서는 `website`까지 포함해 무거운 CI를 전부 건너뛴다(§2.4 변형은 쓰지 않음).
- 초안일 때 `CI gate`(현 `CI gate (PR)`)는 "아직 검증되지 않음(초안)"이 분명한 상태와 메시지로 끝난다. 통과로 보이면 안 된다 → failure + 제목 `CI 미검증(초안)` + 실행 요약.
- ready가 되면 전체 CI가 돌고, `CI gate`는 최신 head SHA의 결과만으로 판정한다 → PR이면 판정 시점에 PR head SHA·초안 여부를 API로 다시 읽어, 이 실행의 SHA가 최신 head가 아니거나 초안으로 바뀌었으면 실패.
- `main`·`feature/ade` push의 최종 CI는 유지한다.

## 0.2 독립 검토 반영 (2026-12-03, PR #31 head 74833d1e 검토 PASS 뒤 보완)

- **판정 잡 이름 분리**: 1차안은 PR·push·수동 실행이 모두 같은 workflow의 같은 체크 이름 `CI gate`를 냈다. 필수로 둘 PR 판정 이름이 다른 이벤트의 실행으로 채워지거나 섞이지 않도록 이름을 나눴다.
  - `CI gate (PR)`: workflow `CI`(`.github/workflows/ci.yml`), `pull_request`로만 돈다. 판정 시점에 PR head SHA·초안 여부를 API로 다시 읽어 최신 head만 통과.
  - `CI gate (push)`: workflow `CI push`(`.github/workflows/ci-push.yml`), `main`·`feature/ade` push와 `workflow_dispatch`로만 돈다. 그 실행 SHA의 잡 결과만으로 판정.
  - 무거운 검사(`website`·`test`·`sidecar`)는 재사용 workflow `CI checks`(`.github/workflows/ci-checks.yml`, `workflow_call`)로 옮겨 두 workflow가 같은 정의를 부른다. 잡 정의는 main의 `ci.yml`과 한 글자도 다르지 않다(diff 확인).
- **workflow 파일을 나눈 이유**: 한 workflow 안에 두 gate를 두고 잡 수준 `if`로 고르면, 고르지 않은 gate가 그 실행에 "skipped" 체크로 남는다. skipped는 성공으로 계산되므로, 예를 들어 `feature/ade` push 실행이 남긴 skipped `CI gate (PR)`가 같은 SHA를 head로 둔 PR(`feature/ade`→`main`)의 필수 검사를 채울 수 있다. 파일을 나누면 push 실행에는 `CI gate (PR)` 체크가 아예 생기지 않는다.
- **잡 판정 계약 복원(3차 검토, 2026-12-03)**: 재사용 workflow로 옮기면서 "website·test·sidecar 세 잡이 정확히 있고 각각 success" 판정이 사라져, 바깥 gate는 호출 잡 `checks`의 result 하나만 보게 됐다. 호출 잡 result만으로는 안쪽 잡 구성 변화나 안쪽 판정이 건너뛴 경우를 확신할 수 없다. `ci-checks.yml`에 내부 판정 잡 `verdict`(체크 이름 `checks / verdict`)를 하나 두어 옛 계약을 그대로 판정하고, 그 결과를 `workflow_call` 출력 `verdict`로 내보낸다. `CI gate (PR)`·`CI gate (push)`는 `checks` result가 success이고 **출력 `verdict`가 정확히 `"success"`** 일 때만 통과한다.
- **체크 이름 변화**: 무거운 검사의 체크 이름은 재사용 workflow를 부르는 잡 이름이 앞에 붙는다(예상: `checks / website`, `checks / test (macos-latest)`, `checks / sidecar (macos, chat)`). 필수로 두지 않으므로 보호에는 영향이 없다. 실제 이름은 §10.2에서 확인한다.

## 1. 현재 상태 (읽기 전용 확인, 2026-12-03)

### 1.1 workflow

| 파일 | 트리거 | 잡 | concurrency | paths 필터 |
| --- | --- | --- | --- | --- |
| `ci.yml` (CI) | `push: [main]`, `pull_request`(기본 types = opened·synchronize·reopened, 모든 base) | `website`(ubuntu), `test`(macOS·Windows matrix), `sidecar`(macOS, storage-a·storage-b·chat·rest 4묶음, 45분 제한) | **없음** | 없음 |
| `m5-package-diagnostic.yml` | `workflow_dispatch`, `push: [codex/m5-windows-diagnostic-20261102]` | `package` | 없음 | 없음 |
| `m5-windows-fixture-followup.yml` | `push: [codex/m5-windows-fixture-followup-20261102]` | 1개 | 없음 | 없음 |
| `m5-windows-native-diagnostic.yml` | `push: [codex/m5-windows-native-20261105, codex/m5-windows-supervisor-20261105]` | 1개 | 없음 | 없음 |
| `m5-windows-save-recovery.yml` | `push: [codex/m5-windows-save-recovery-20261105]` | 1개 | 없음 | 없음 |
| `release.yml` | `push: tags [v*]` | `package` matrix, `release`(environment `release`) | 없음 | 없음 |

- 진단 workflow 넷과 release는 특정 브랜치·태그 push에서만 돌아 PR 흐름과 무관하다. 이번 설계는 `ci.yml`만 바꾼다.
- **PR 없는 브랜치 push는 지금도 CI를 돌리지 않는다**(`push`는 `main`만). 문제는 PR이 열린 브랜치의 push다. 초안 PR도 `synchronize`로 전체 CI가 돈다.
- concurrency가 없어 같은 PR에 커밋을 연달아 올리면 이전 실행이 끝까지 돈다. 예: PR #30(`orca/ade-models-connect-guide`)은 2026-12-03 02:46~05:04에 전체 CI 5회.
- 지금 PR에 붙는 체크(PR #30 head `e45fa933`의 check-runs): `website`, `test (macos-latest)`, `test (windows-latest)`, `sidecar (macos, storage-a|storage-b|chat|rest)` (모두 앱 `github-actions`, id 15368), `GitGuardian Security Checks` (앱 `gitguardian`, id 46505). commit status(옛 방식)는 없다.

### 1.2 브랜치 보호·ruleset

조회 계정 권한: `admin: true`. 다음 결과는 권한 부족이 아니라 **설정이 없음**을 뜻한다.

| 조회 | 결과 |
| --- | --- |
| `gh api repos/wonseok-han/elsecrew/branches/main/protection` | 404 `Branch not protected` |
| `gh api repos/wonseok-han/elsecrew/branches/feature%2Fade/protection` | 404 `Branch not protected` |
| `gh api repos/wonseok-han/elsecrew/rulesets` | `[]` |
| `gh api repos/wonseok-han/elsecrew/rules/branches/main` | `[]` |
| `gh api repos/wonseok-han/elsecrew/rules/branches/feature%2Fade` | `[]` |

저장소는 public, `allow_auto_merge: false`. **GitHub가 강제하는 필수 검사·병합 차단은 현재 없다.** 실패한 CI가 있어도 기술적으로는 병합할 수 있다. 정상 merge gate는 "조정자·오너가 8개 통과를 보고 병합"이라는 관례로만 지켜진다.

## 2. 안 비교

### 2.1 세 가지 안

- **안 1 — 절차 + concurrency만**: 트리거는 그대로 두고 concurrency(PR 단위 취소)만 넣는다. WIP는 PR을 열지 않은 브랜치에 push하고, 검증이 필요할 때 PR을 연다.
- **안 2 — 초안 인식 + 판정 잡 (추천)**: 무거운 검사에 `if: 초안 PR이 아님`, 항상 도는 `CI gate (PR)`가 초안이면 실패하고 아니면 최신 head와 모든 무거운 검사의 `success`를 요구한다. `pull_request` types에 `ready_for_review`·`converted_to_draft` 추가, PR 단위 concurrency. `main`·`feature/ade` push와 `workflow_dispatch`는 별도 workflow의 `CI gate (push)`. 필수 검사 = `CI gate (PR)` + GitGuardian.
- **안 3 — 라벨 게이트**: 안 2에 더해 초안이 아니어도 라벨(예: `ci:full`)이 있을 때만 전체 CI. `pull_request` types에 `labeled`·`unlabeled` 추가. `CI gate (PR)`는 라벨이 없으면 실패.

### 2.2 비교표

| 항목 | 안 1 절차+concurrency | **안 2 초안 인식+CI gate** | 안 3 라벨 게이트 |
| --- | --- | --- | --- |
| PR 없는 브랜치 push | 안 돎 | 안 돎 | 안 돎 |
| 초안 PR 생성·push | **전체 CI** | 무거운 잡 건너뜀, `CI gate (PR)`만(ubuntu 수 초) 실패 | 같음 |
| 초안 아닌 PR push | 전체 CI(이전 실행 취소) | 전체 CI(이전 실행 취소) | 라벨 있을 때만 전체 CI, 없으면 `CI gate (PR)` 실패 |
| 검토 준비 전환 | 실행 없음(기본 types에 없음) | 전체 CI | 라벨 있으면 전체 CI |
| `main`·`feature/ade` push | `main`만 전체 | 둘 다 전체(취소 없음) | 둘 다 전체 |
| `workflow_dispatch` | 없음 | 전체 CI(진단용, PR 필수 검사로 불인정) | 같음 |
| 필수 체크 영향 | 지금 체크 8개 그대로 필수로 둘 수 있음 | 필수는 `CI gate (PR)`+GitGuardian 2개로 바뀜. 개별 잡 이름은 필수로 두지 않음 | 안 2와 같음 |
| 건너뜀 우회 위험 | 없음(건너뛰는 잡 없음) | 없음(건너뛰는 잡은 필수가 아님, `CI gate (PR)`는 건너뛰지 않음) — 단 개별 잡을 필수로 잘못 지정하면 우회 | 안 2와 같음 + 다른 라벨 클릭이 같은 SHA에 새 실행(새 check suite)을 만들어 이전 통과를 덮음(§2.3) |
| 사용성 | 초안 PR을 쓰면 여전히 전체 CI. "PR을 늦게 연다"는 규율에 의존 | 초안이면 안 돎, Ready면 돎 — GitHub 기본 흐름과 일치. 초안에서 빨간 X(`CI gate (PR)`) 하나가 보임 | 라벨 관리 부담, 라벨 권한(triage) 필요, 라벨 추가·제거마다 재실행 |
| 적용 난이도 | 낮음(concurrency 4줄) | 중간(workflow 3개로 분리, 판정 잡 2개, 필수 검사 설정 변경) | 높음(라벨 이벤트의 같은 SHA 재실행 처리) |
| 오너 요구 충족 | 부분(초안 PR이면 미충족) | 충족 | 충족(과함) |

### 2.3 안 3을 고르지 않는 이유

필수 검사는 **워크플로마다 그 커밋의 가장 최신 check suite만** 본다(공식 문서 [Troubleshooting required status checks](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/collaborating-on-repositories-with-code-quality-features/troubleshooting-required-status-checks#check-runs-created-with-github_token-stay-expected): "required status checks only evaluate the latest check suite for each workflow"). `labeled`를 types에 넣으면 아무 라벨이나 붙일 때마다 같은 SHA에 새 실행이 생긴다. 그 실행이 전체 CI를 다시 돌거나(낭비), 건너뛰면 `CI gate`가 실패해 이미 통과한 SHA를 막는다. 초안/Ready 전환은 GitHub가 직접 주는 상태라 안 2로 충분하다.

### 2.4 안 2의 변형(오너 선택)

- `website`(ubuntu 44초)처럼 싼 잡은 초안에서도 돌려 빠른 피드백을 받을 수 있다. 그 잡에서 초안 조건만 빼면 되고 우회 위험은 없다(`CI gate (PR)`가 여전히 초안이면 실패). 기본 제출본은 "초안이면 전체 CI 없음"을 단순하게 지키려고 셋 모두 건너뛴다.

## 3. 건너뛴 필수 체크 처리 (우회 방지)

### 3.1 GitHub 규칙 (공식 문서)

| 경우 | 결과 | 근거 |
| --- | --- | --- |
| 잡이 **잡 수준 `if`로 건너뜀** | 그 잡은 **"Success"로 보고**, 필수 검사여도 병합을 막지 않음 | [Control jobs with conditions](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-jobs-with-conditions): "A job that is skipped will report its status as "Success". It will not prevent a pull request from merging, even if it is a required check." / [Troubleshooting — Handling skipped but required checks](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/collaborating-on-repositories-with-code-quality-features/troubleshooting-required-status-checks#handling-skipped-but-required-checks) |
| 성공으로 치는 결론 | `success`, `skipped`, `neutral` | 같은 문서 [Required check needs to succeed against the latest commit SHA](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/collaborating-on-repositories-with-code-quality-features/troubleshooting-required-status-checks#required-check-needs-to-succeed-against-the-latest-commit-sha), [Status checks](https://docs.github.com/en/pull-requests/reference/status-checks) |
| 앞 잡 실패로 뒤 잡이 건너뜀 | 뒤 잡이 건너뛰어 병합을 막지 않을 수 있음 → `needs`와 `always()`를 쓰라 | 같은 표, [workflow syntax `jobs.<job_id>.needs`](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#jobsjob_idneeds) |
| **워크플로 전체**가 paths·branches 필터나 `[skip ci]`/`skip-checks: true`로 안 돎 | 체크가 "Pending"으로 남아 **병합을 막음**(우회 아님) | 같은 표, [Skipping workflow runs](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/skip-workflow-runs) |
| `workflow_dispatch`로 돈 잡의 체크 | PR 체크 목록에 안 보이고 **필수 검사를 충족하지 않음**(인정 이벤트: push, pull_request, pull_request_review, pull_request_target, deployment, deployment_status) | [Troubleshooting — Checks from some workflow jobs are not evaluated](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/collaborating-on-repositories-with-code-quality-features/troubleshooting-required-status-checks#checks-from-some-workflow-jobs-are-not-evaluated) |
| 필수 검사가 보는 커밋 | PR의 **최신 head SHA**(테스트 병합 커밋에 상태가 있으면 그것). 이전 커밋의 체크는 인정 안 됨 | 같은 문서 latest commit SHA 절 |
| 워크플로 취소 시 `if` | 서버가 실행 중 잡의 `if`를 다시 평가, `always()`면 취소하지 않고 계속 돎. 조건이 없으면 `success()`와 같음 | [Workflow cancellation reference](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-cancellation), [Expressions — always / cancelled](https://docs.github.com/en/actions/reference/workflows-and-actions/expressions#always) |

> 처음 초안의 "`workflow_dispatch` 명시 실행으로 전체 CI를 돌려 검증한다"는 PR 병합 근거로 쓸 수 없다. 수동 실행은 진단용으로만 둔다. PR의 검증은 `ready_for_review`나 초안 아닌 상태의 push로 받는다.

### 3.2 안 2가 우회를 막는 방법

1. **필수 검사 목록에 무거운 검사 이름(`website`, `test (…)`, `sidecar (…)`, 분리 뒤 `checks / …`)과 `CI gate (push)`를 넣지 않는다.** 무거운 검사는 초안에서 건너뛰어 "Success"가 되기 때문이다. 필수는 정확히 다음 둘이다.

   | 체크 이름(context) | 만드는 GitHub App | integration_id | 만드는 실행 |
   | --- | --- | --- | --- |
   | `CI gate (PR)` | GitHub Actions (`github-actions`) | 15368 | workflow `CI`의 `pull_request` 실행만 |
   | `GitGuardian Security Checks` | GitGuardian (`gitguardian`) | 46505 | GitGuardian 앱(모든 push된 SHA에서 관측) |

1-1. **PR 판정 이름은 PR 실행에서만 생긴다.** `CI gate (PR)`를 내는 workflow는 `pull_request` 트리거만 갖고, push·수동 실행은 다른 workflow(`CI push`)라 이 이름의 체크(성공·실패·skipped 어느 것도)를 만들지 않는다(§0.2). ruleset에 앱(15368)을 지정해 다른 앱이나 사람이 같은 이름의 commit status를 올려도 인정하지 않게 한다.
2. **`CI gate (PR)`는 절대 건너뛰지 않는다.** `if: ${{ always() }}`. `!cancelled()`를 쓰면 취소된 실행에서 이 잡의 조건이 거짓이 돼 건너뛰고, 건너뜀은 "Success"라 취소로 보호를 우회할 수 있다. `always()`는 취소 중에도 돌아(위 cancellation 문서) `needs` 결과 `cancelled`를 보고 실패한다. 이 잡은 checkout 없이 짧은 셸만 돌아 문서가 경고한 `always()`의 멈춤 위험이 없다.
3. **잡 판정은 두 겹이다.** (안) `ci-checks.yml`의 `verdict` 잡(`needs: [website, test, sidecar]`, `if: always()`)이 needs 키가 정확히 `["sidecar","test","website"]`이고 각 result가 `success`일 때만 통과하고 출력 `verdict=success`를 남긴다(`failure`·`cancelled`·`skipped`·키 누락·키 추가는 실패, 출력 `failure`). (밖) `CI gate (PR)`·`CI gate (push)`는 needs 키가 정확히 `["checks"]`, `checks` result가 `success`, **`checks` 출력 `verdict`가 `"success"`** 인지 모두 본다. 호출 잡 result만 보면 안쪽 판정이 돌지 않았거나 건너뛰었을 때도 성공으로 보일 수 있어 출력을 직접 확인한다. 출력이 비어 있으면(안쪽 판정이 돌지 않음) 실패다.
4. **초안 PR이면 `CI gate (PR)`가 실패한다.** 초안에서 성공으로 두면, Ready 전환 직후 새 실행이 아직 만들어지기 전이나 실행이 만들어지지 않는 장애 때 "최신 suite = 초안 때의 통과"가 남아 전체 CI 없이 병합할 수 있다. 실패로 두면 그 틈이 없다. 초안은 어차피 병합할 수 없어 빨간 X는 표시상의 비용이다.
5. **워크플로 수준 paths 필터를 넣지 않는다.** 넣으면 필수 체크가 Pending으로 남는다(막힘 방향이지만 사용성 문제).
6. **ruleset의 우회 허용자(bypass actors)를 비워 둔다.** 관리자도 필수 검사를 건너뛰지 못하게 한다. GitGuardian은 외부 앱이라 Actions 트리거 변경과 무관하게 그대로 돈다(PR #31의 초안·중간 SHA 포함 모든 SHA에서 success 관측).
7. **`CI gate (PR)`는 판정 시점의 PR 상태를 다시 읽는다.** 이벤트 당시 SHA가 지금의 PR head가 아니거나 그 사이 초안으로 바뀌었으면 실패한다(읽기 실패도 실패). `CI gate (push)`는 PR을 보지 않고 그 실행의 SHA(`github.sha`)와 잡 결과만 본다.

### 3.4 merge_group(merge queue)은 지원하지 않는다

이 설계는 merge queue를 쓰지 않는다. 어느 workflow도 `merge_group` 이벤트로 돌지 않으므로, merge queue를 켜고 `CI gate (PR)`를 필수로 두면 queue의 임시 브랜치에는 그 체크가 보고되지 않아 병합이 실패한다([Troubleshooting — Status checks with GitHub Actions and a Merge queue](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/collaborating-on-repositories-with-code-quality-features/troubleshooting-required-status-checks#status-checks-with-github-actions-and-a-merge-queue)). 쓰려면 `merge_group` 트리거와 그 전용 판정 잡(예: `CI gate (merge queue)`, PR head 재확인 대신 queue SHA의 결과로 판정)을 따로 설계하고 ruleset에 추가해야 한다. 그 전까지 merge queue는 켜지 않는다.

### 3.3 최종 SHA 검증

- 필수 검사는 최신 head SHA만 인정하므로, 새 커밋을 올리면 이전 통과는 자동으로 무효다. 안 2에서 초안 아닌 PR의 새 커밋은 항상 전체 CI를 다시 돈다.
- `pull_request` 실행은 테스트 병합 커밋(`refs/pull/N/merge`)을 검사하지만 결과는 head SHA에 붙는다. base가 그 뒤 움직이면 통과가 낡을 수 있다. 두 가지로 막는다.
  - `main`·`feature/ade` push마다 병합 결과 SHA에 전체 CI가 다시 돈다(취소 없음). 병합 뒤 깨짐을 바로 본다.
  - 선택: ruleset의 "Require branches to be up to date"(strict). 문서상 기본값이지만 base가 움직일 때마다 브랜치 갱신과 전체 CI 재실행이 필요하다([Available rules for rulesets](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/available-rules-for-rulesets#require-status-checks-to-pass-before-merging)). **제안: `main`은 strict(병합 드묾), `feature/ade`는 loose + 병합 뒤 push 실행으로 확인.** 오너 결정 사항.

## 4. 중복 동시 실행 (concurrency)

### 4.1 정책

```yaml
# ci.yml (workflow "CI", pull_request 전용)
concurrency:
  group: ${{ github.workflow }}-pr-${{ github.event.pull_request.number }}
  cancel-in-progress: true
# ci-push.yml (workflow "CI push")에는 concurrency를 두지 않는다.
```

| 실행 종류 | workflow | 그룹 | 취소 |
| --- | --- | --- | --- |
| `pull_request` | `CI` | `CI-pr-<번호>` | 같은 PR의 새 이벤트(새 커밋, 초안 전환, Ready 전환, reopen)가 진행 중 실행을 취소 |
| `push`(main·feature/ade) | `CI push` | 없음 | 취소·대기 교체 없음. 병합된 SHA마다 전체 결과가 남음 |
| `workflow_dispatch` | `CI push` | 없음 | 취소 없음 |

- 그룹 이름에 `github.workflow`를 넣어 다른 workflow와 섞이지 않게 했다([Control workflow concurrency](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency): "concurrency group names must be unique across workflows").
- `cancel-in-progress`가 없어도 같은 그룹에는 대기(pending) 실행이 하나만 남고 이전 대기는 취소된다(같은 문서, `queue: single` 기본값). PR 그룹은 취소를 켜서 대기도 생기지 않는다. `CI push`는 그룹이 없어 대기·취소가 없다.
- `converted_to_draft`를 types에 넣은 이유: 실행할 일은 없지만, 그 이벤트가 같은 PR 그룹에 들어와 진행 중인 전체 CI를 취소한다(초안으로 되돌리면 비싼 실행을 멈춤). 그 실행의 `CI gate (PR)`는 초안이라 실패한다.

### 4.2 취소된 실행과 필수 체크 상태

| 상황 | 취소된(이전) 실행의 체크 | 필수 검사 판정 |
| --- | --- | --- |
| 새 커밋 push(새 SHA) | 이전 SHA의 무거운 잡 `cancelled`, `CI gate (PR)`는 `always()`로 돌아 **failure** | 필수 검사는 최신 SHA만 보므로 이전 SHA 결과는 무관. 새 SHA의 `CI gate (PR)`가 끝날 때까지 병합 불가(Pending) |
| 같은 SHA에서 초안 전환 | 진행 중 전체 실행 취소, 새 실행의 `CI gate (PR)` failure(초안) | 초안은 병합 불가. 다시 Ready면 같은 SHA에 새 전체 실행(최신 suite)이 판정 |
| 같은 SHA에서 Ready 전환(초안 때 실행 진행 중) | 초안 실행(짧음) 취소 또는 이미 끝남 | Ready 실행이 최신 suite. 그 `CI gate (PR)`가 판정 |
| 사람이 최신 실행을 수동 취소 | 무거운 잡 `cancelled`, `CI gate (PR)` failure | 병합 불가. "Re-run all jobs"나 새 push로 다시 받아야 함. **취소가 통과로 바뀌는 길은 없음**(판정 잡이 건너뛰지 않으므로) |
| 같은 SHA에 push 실행과 PR 실행이 함께 있음(예: `feature/ade`→`main` PR이 열린 채 `feature/ade` 병합) | 서로 다른 workflow라 취소 없음, 둘 다 전체 CI | 필수 `CI gate (PR)`는 `CI` workflow의 PR 실행만 만든다. `CI push`의 결과는 `CI gate (push)`로 따로 남아 섞이지 않는다. **중복을 피하려면 `feature/ade`→`main` PR은 출시 병합 직전까지 초안으로 둔다**(초안 PR 실행은 수 초) |

- 취소된 실행은 Actions 화면과 PR 체크 목록에 `cancelled`/failure로 남는다. 실패 알림 메일이 가는지는 시험 T5에서 확인한다(미확인).
- 수동 실행(`workflow_dispatch`)은 `CI push` workflow로 돌아 `CI gate (PR)`를 만들지 않으므로 PR 판정과 섞일 수 없다. 문서상 그 체크는 PR에서 평가되지도 않는다. 실제 표시는 T9(미시험)에서 확인한다.

## 5. 추천안 변경 내용 (PR #31)

workflow 세 파일(다른 workflow는 그대로):

| 파일 | workflow 이름 | 트리거 | 잡 |
| --- | --- | --- | --- |
| `.github/workflows/ci-checks.yml` (새) | `CI checks` | `workflow_call`만 | `website`, `test`(macOS·Windows), `sidecar`(macOS 4묶음, main의 `ci.yml` 잡 정의와 동일) + 내부 판정 `verdict`. 출력 `verdict` |
| `.github/workflows/ci.yml` (바꿈) | `CI` | `pull_request` types `[opened, synchronize, reopened, ready_for_review, converted_to_draft]` | `checks`(`if: !draft`, `uses: ./.github/workflows/ci-checks.yml`), `gate` = **`CI gate (PR)`** |
| `.github/workflows/ci-push.yml` (새) | `CI push` | `push: [main, feature/ade]`, `workflow_dispatch` | `checks`(`uses`), `gate` = **`CI gate (push)`** |

- `CI`의 concurrency는 §4.1. `workflow_dispatch`는 기본 브랜치에 들어간 뒤부터 버튼이 생긴다([Manually running a workflow](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow)).
- `CI gate (PR)`(`needs: [checks]`, `if: always()`, ubuntu, 5분, 권한 `pull-requests: read`만) 판정 순서: (a) `pull_request`가 아니면 실패, (b) 이벤트가 초안이면 `CI 미검증(초안)`으로 실패, (c) `gh api`로 PR의 현재 head SHA·초안 여부를 읽어 이 실행의 head와 다르거나 초안이면 실패(읽기 실패도 실패), (d) needs 키가 `["checks"]`인지, (e) `checks` 결과가 `success`인지, (f) `checks` 출력 `verdict`가 `"success"`인지. (c)~(f)의 이유는 모두 모아 한 오류와 실행 요약에 적는다.
- `CI gate (push)`(`needs: [checks]`, `if: always()`, ubuntu, 5분, 기본 권한): 이벤트가 push·workflow_dispatch인지, needs 키, `checks` 결과, `checks` 출력 `verdict`만 본다. PR을 읽지 않고 그 실행의 `github.sha` 결과로만 판정한다.

로컬 검사(3차, 내부 판정 복원, push 전 로컬 커밋 기준):

- `actionlint 1.7.7`: 모든 workflow 오류 0. 세 판정 셸(내부 `verdict`, `CI gate (PR)`, `CI gate (push)`) shellcheck 경고 0.
- `npm test` 1072/1072(workflow 내용을 읽는 `tests/m5-preview-policy.test.mts` 포함).
- 세 판정 셸을 workflow에서 그대로 뽑아 `bash 5`로 모의 실행(가짜 `gh`). 27경우 모두 기대대로:

  | 대상 | 경우 | 종료 | 비고 |
  | --- | --- | --- | --- |
  | 내부 `verdict` | 전체 성공 | 0 | 출력 `verdict=success` |
  | 내부 `verdict` | 하나 실패 / 취소 / 하나 건너뜀 / 초안(셋 다 건너뜀) | 1 | 출력 `verdict=failure`, 잡별 이유 |
  | 내부 `verdict` | 키 누락 / 키 추가 | 1 | "잡 목록이 다름", 출력 `failure` |
  | `CI gate (PR)` | 전체 성공 | 0 | |
  | `CI gate (PR)` | 하나 실패 / 취소 / 건너뜀 / 키 누락 / 키 추가 | 1 | |
  | `CI gate (PR)` | 초안 | 1 | `CI 미검증(초안)` |
  | `CI gate (PR)` | 호출 잡 success인데 출력 없음 / 출력 `failure` | 1 | "내부 검사 판정이 success가 아님" |
  | `CI gate (PR)` | 최신 head 아님 | 1 | |
  | `CI gate (push)` | push 전체 성공 / dispatch 전체 성공 | 0 | |
  | `CI gate (push)` | 하나 실패 / 취소 / 건너뜀 / 키 누락 / 키 추가 | 1 | |
  | `CI gate (push)` | 초안(PR 이벤트로 불림) | 1 | "잘못된 이벤트" |
  | `CI gate (push)` | 호출 잡 success인데 출력 없음 / 출력 `failure` | 1 | |

- 실제 GitHub 실행(내부 판정 출력이 호출 workflow에 전달되는지)은 독립 검토 뒤 push해서 확인한다(§10.3).

로컬 검사(2차, 77c1f43d 기준):

- `actionlint 1.7.7`(shellcheck 0.11.0 연동): 저장소의 모든 workflow 오류 0(재사용 workflow 호출 포함).
- 두 판정 셸을 workflow에서 그대로 뽑아 `bash 5`로 모의 실행(가짜 `gh`). `CI gate (PR)`: 초안 1, 최신 아님 1, 실패 1, 취소 1, 판정 시점 초안 1, API 실패 1, needs 바뀜 1, push 이벤트로 불림 1, 전체 성공 0. `CI gate (push)`: push 성공 0, dispatch 성공 0, 실패 1, 취소 1, 건너뜀 1, PR 이벤트로 불림 1. 15경우 모두 기대대로. 뽑은 셸 shellcheck 경고 0.
- 1차(옛 `CI gate`) 로컬 검사: actionlint 0, 모의 6경우·7경우 기대대로(§10.1 시험 전).

## 6. 적용 절차 (오너 승인 뒤)

1. **승인 범위 확인**: 이 설계, 브랜치 push, 시험용 PR 생성, 시험 중 그 PR의 상태 전환·일부러 실패 커밋, ruleset 생성. PR #30과 다른 작업 공간의 실행은 건드리지 않는다. — 2026-12-03 오너가 2번(시험 PR 안의 시험)까지 승인. 병합·ruleset은 별도 승인.
2. **브랜치 push → 초안 PR**(`orca/ade-ci-trigger` → `feature/ade`). `pull_request` 실행은 PR 병합 ref의 workflow를 쓰므로 이 PR 자체가 새 트리거의 시험대가 된다. §8의 T1~T7을 이 PR에서 수행한다. — **수행함: PR #31, 결과 §10.** 병합 전에 시험용 실패 커밋 `54e07ecd`와 되돌림 `09ed17d4`는 트리 변화가 없는 한 쌍이다. 기록에서도 빼려면 squash 병합하거나, 병합 전 두 커밋을 빼고 다시 올린다(그때 새 head SHA로 전체 CI를 한 번 더 받는다).
3. **Ready → 전체 CI 통과 → `feature/ade` 병합.** 병합 push가 새 workflow로 `feature/ade`에서 전체 CI를 도는지 확인(T8). — **수행함(2026-12-03)**: PR #31을 squash로 병합해 `b3dc9b41`. `feature/ade` push의 `CI push` run 47056659137 체크 9개 success. 이어 PR #30 병합 `fa9e21da`, run 47069789679 9개 success. 두 SHA 모두 `CI gate (PR)` 체크 없음.
4. **`feature/ade` → `main`** 평소 절차. `main` push 실행 확인. 이제 `workflow_dispatch` 버튼이 생긴다(T9). — **수행함**: Ruleset 적용 전에 `main`을 `cfb92015` → `fa9e21da`로 fast-forward push(오너 승인). `CI push` run 47074386596은 attempt 1에서 macOS 러너 미할당으로 실패, attempt 2(`--failed` 재실행)에서 9개 success. T9 결과는 §10.4.
5. **ruleset 생성**(오너가 실행 또는 승인). `CI gate (PR)`를 내는 workflow가 base(`feature/ade`, `main`)에 들어간 뒤에 한다. 먼저 필수로 지정하면 아직 그 잡이 없는 실행에서 "Expected"로 막힌다.

   **적용한 실제 Ruleset(2026-12-03, `main` CI 통과 뒤 생성)**: 아래 예시의 단일 ruleset 대신 브랜치별로 2개를 만들었다. `rulesets/<id>` 상세 조회로 확인한 값이다.

   | id | name | include | strict | 공통 |
   | --- | --- | --- | --- | --- |
   | `28647028` | `CI gate (PR) required (main)` | `refs/heads/main` | `true` | target `branch`, enforcement `active`, `bypass_actors: []`(`current_user_can_bypass: never`), exclude `[]`, 규칙은 `required_status_checks` 하나: `CI gate (PR)`(15368) + `GitGuardian Security Checks`(46505) |
   | `28647029` | `CI gate (PR) required (feature/ade)` | `refs/heads/feature/ade` | `false` | 위와 같음 |

   `CI gate (push)`, `checks / …`, Vercel은 필수에 넣지 않았다. 다시 만들 때는 아래 예시에서 name·include·strict만 위 표대로 바꿔 두 번 호출한다.

   설계 당시 예시(단일 ruleset, 실제로는 쓰지 않음):

   ```bash
   gh api -X POST repos/wonseok-han/elsecrew/rulesets --input - <<'JSON'
   {
     "name": "CI gate (PR) required",
     "target": "branch",
     "enforcement": "active",
     "bypass_actors": [],
     "conditions": { "ref_name": { "include": ["refs/heads/main", "refs/heads/feature/ade"], "exclude": [] } },
     "rules": [
       { "type": "required_status_checks",
         "parameters": {
           "strict_required_status_checks_policy": false,
           "required_status_checks": [
             { "context": "CI gate (PR)", "integration_id": 15368 },
             { "context": "GitGuardian Security Checks", "integration_id": 46505 }
           ] } }
     ]
   }
   JSON
   ```

   - `main`에 strict를 쓰려면 `main`용 ruleset을 따로 만들어 `strict_required_status_checks_policy: true`로 둔다(§3.3).
   - 필수 이름은 check run 이름 그대로다: `CI gate (PR)`(앱 `github-actions` 15368, §10.2에서 실제 이름 확인), `GitGuardian Security Checks`(앱 `gitguardian` 46505). **`CI gate (push)`, 무거운 검사 이름(`checks / …`, 옛 `website`·`test (…)`·`sidecar (…)`)은 넣지 않는다.** 초안에서 `website`는 skipped(=성공)로, matrix 잡은 전개되지 않은 이름(`test`, `sidecar (macos, ${{ matrix.shard.name }})`)의 skipped 체크 하나로 보고됐다(§10). 개별 이름을 필수로 두면 `website`는 초안에서 통과로 잡히고 matrix 이름은 "Expected"로 남는다. `CI gate (push)`를 필수로 두면 PR에는 그 체크가 없어 모든 PR이 "Expected"로 막힌다.
   - 저장소에 Vercel 앱의 check suite가 커밋마다 `queued`로 생긴다(체크 run 없음, PR #31 모든 SHA). 필수로 넣지 않는다.
   - 처음에는 `"enforcement": "evaluate"`로 넣어 판정만 보고(막지 않음) T10을 확인한 뒤 `active`로 바꾸는 것도 방법이다. 단 evaluate 모드는 GitHub 요금제에 따라 쓸 수 없을 수 있다(미확인).
   - required status checks 규칙은 PR 없이 `main`·`feature/ade`에 직접 push하는 것도 막을 수 있다(체크가 없는 새 커밋). 지금은 모두 PR 병합이라 영향 없을 것으로 보이나 T10에서 확인한다. — 직접 push는 시도하지 않았다. GitHub 문서(available rules for rulesets)는 이 규칙을 병합 요건으로만 설명하고 직접 push 처리를 명시하지 않는다. 운영 판단은 §6-6.
6. **관례 갱신**: 조정자·검토자의 "CI 8개 통과" 확인을 PR은 "`CI gate (PR)` + GitGuardian 통과", 병합 뒤 통합 브랜치는 "`CI gate (push)` 통과"(필요하면 판정 잡 로그의 잡별 결과)로 바꾼다. `docs/history.md` 핵심 결정·발견과 `docs/architecture.md`(채택 시)에 반영하고, 이 문서는 반영 위치를 남긴다. — **반영함(2026-12-03)**: `docs/history.md` 핵심 결정·발견의 "CI 필수 검사와 운영 기준". `docs/architecture.md`에는 CI 관례 서술이 없어 바꾸지 않았다.

### 6-6. 운영 기준 (2026-12-03 오너 확정, 현행)

- **통과 기준**: PR은 `CI gate (PR)`과 `GitGuardian Security Checks`가 success인지 본다. 병합 뒤 통합 브랜치(`feature/ade`·`main`)는 `CI push`의 `CI gate (push)` success를 본다(필요하면 `checks / verdict` 로그의 잡별 결과). 체크 개수("8개", "9개")를 세지 않는다. 회색(skipped) 체크는 통과로 세지 않는다.
- **PR 필수**: 두 Ruleset 모두 bypass가 없어 오너도 예외가 아니다. 통합 브랜치의 병합 커밋에는 `CI gate (push)`만 생기고 `CI gate (PR)`는 생기지 않는다(`b3dc9b41`·`fa9e21da`에서 확인). 그래서 `feature/ade` → `main` 반영도 직접 push(fast-forward 포함) 대신 PR(head `feature/ade`, base `main`)로 한다. `main` Ruleset은 strict라 PR 브랜치가 `main`에 대해 최신이어야 한다. 작업 브랜치 → `feature/ade`는 원래 PR이다. 직접 push가 실제로 거부되는지는 시험하지 않았다(GitHub 문서에도 명시 없음). 막힌다고 보고 운영한다.
- **재실행 기준**: 코드 결함이 아니라 호스티드 러너 미할당으로 잡이 0스텝 취소된 경우만(annotation `The job was not acquired by Runner of type hosted even after multiple attempts`, `runner_name` 비어 있음, steps 0개), 실패 잡만 `gh run rerun <run-id> --failed`로 1회 자동 재실행하고 사유를 보고한다. 재차 실패하거나, 실패 원인이 시험·빌드 오류이거나, 스텝이 하나라도 돈 뒤 취소됐으면 재실행하지 않고 멈춰 보고한다. macOS arm64 러너 용량 부족으로 2026-12-03에만 2회 발생했다(run 47074386596 attempt 1, run 47087257854).
- **수동 실행**: `CI push`의 `workflow_dispatch`는 진단용이다. 그 결과(`CI gate (push)`)는 PR 체크 목록에 나타나지 않고 PR 필수 검사를 채우지 않는다(T9).

## 7. 롤백 절차

순서가 중요하다. **필수 검사를 먼저 풀고 workflow를 되돌린다.** 반대로 하면 `CI gate (PR)`를 더 이상 만들지 않는데 필수로 남아 모든 PR이 "Expected"로 막힌다.

0. **지금 상태(2026-12-03 갱신)**: PR #31이 `feature/ade`(`b3dc9b41`)와 `main`(`fa9e21da`)에 들어갔고 Ruleset 2개(`28647028`, `28647029`)가 active다. 아래 1번부터 순서대로 한다. (설계 당시: ruleset 적용 전이고 변경은 PR #31에만 있어 롤백은 PR을 닫는 것뿐이었다.)
1. ruleset 끄기: 두 ruleset을 모두 끈다(삭제보다 되돌리기 쉬움).

   ```bash
   gh api -X PUT repos/wonseok-han/elsecrew/rulesets/28647028 -f enforcement=disabled  # CI gate (PR) required (main)
   gh api -X PUT repos/wonseok-han/elsecrew/rulesets/28647029 -f enforcement=disabled  # CI gate (PR) required (feature/ade)
   gh api repos/wonseok-han/elsecrew/rulesets --jq '.[]|"\(.id) \(.enforcement)"'  # 둘 다 disabled 확인
   ```

   한쪽 브랜치만 풀 때는 그 id만 끈다. 다시 켤 때는 `-f enforcement=active`.
2. workflow 되돌리기: PR #31의 변경을 `git revert`한 PR을 `feature/ade`→`main`으로. `ci.yml`이 예전 단일 workflow로 돌아오고 `ci-checks.yml`·`ci-push.yml`은 지워진다. 되돌린 뒤 PR은 다시 체크 8개를 받는다. 되돌리기 전에 열린 초안 PR이 있으면, 되돌림이 들어간 base와 합쳐진 병합 ref에서 다시 전체 CI가 돈다(초안도 돈다).
3. 관례를 "8개 통과"로 되돌리고 history에 기록. 되돌림 PR 자체도 1번을 먼저 해야 "Expected"에 막히지 않는다.
4. 부분 롤백: concurrency만 문제면 `ci.yml`의 그 블록만 지운다(필수 검사 영향 없음). `CI gate (PR)`가 잘못 실패하면 1번만 하고(병합은 관례로) 원인을 고친다. `CI push`만 문제면 `ci-push.yml`만 되돌린다(필수 검사와 무관).

## 8. 시험 계획

시험용 PR = 이 변경의 PR(§6-2). 확인 도구: `gh pr checks <n>`, `gh run list --branch <b> --json event,status,conclusion,headSha`, `gh pr view <n> --json isDraft,mergeStateStatus,statusCheckRollup`, `gh api repos/.../commits/<sha>/check-suites`.

| # | 이벤트 | 기대 | 확인 |
| --- | --- | --- | --- |
| T1 | PR 없는 새 브랜치에 push | CI 실행 없음 | `gh run list --branch` 비어 있음 |
| T2 | 초안 PR 열기(`opened`, draft) | 무거운 검사 skipped, `CI gate (PR)` failure(초안 문구), GitGuardian 실행 | `gh pr checks`, gate 로그 |
| T3 | 초안 PR에 push 2회 연속(`synchronize`) | 앞 실행이 `cancelled`(PR 그룹), 뒤 실행은 T2와 같음, macOS 러너 사용 0 | 실행 목록·잡 시간 |
| T4 | Ready 전환(`ready_for_review`) | 같은 SHA에 전체 CI, 끝나면 `CI gate (PR)` success | 체크 9개(7+gate+GitGuardian) |
| T5 | 전체 CI 도중 새 커밋 push | 이전 실행 `cancelled`, 그 `CI gate (PR)` failure(이전 SHA), 새 SHA 전체 CI. 실패 알림 메일 여부 기록 | 실행 목록, 메일 |
| T6 | 전체 CI 도중 초안 전환(`converted_to_draft`) → 다시 Ready | 진행 중 실행 취소, 초안 실행 `CI gate (PR)` failure, Ready 후 같은 SHA 전체 CI 재실행 → success | `check-suites`에서 같은 SHA의 suite 여러 개, PR 판정은 최신 |
| T7 | 일부러 실패 커밋(예: website lint 실패) → 되돌림 커밋 | `website` failure → `CI gate (PR)` failure. 되돌림 뒤 success | gate 로그 |
| T7b | Ready 상태 최신 실행을 수동 취소(`gh run cancel`, 시험 PR만) | 무거운 잡 `cancelled`, `CI gate (PR)`가 취소되지 않고 돌아 failure. skipped 아님 | 잡 결론 |
| T8 | `feature/ade`·`main` 병합(push) | workflow `CI push` 실행 전체 CI, 취소 없음, `CI gate (push)` success. 그 SHA에 `CI gate (PR)` 체크가 생기지 않음 | `gh run list --branch feature/ade --event push`, check-runs 이름 |
| T9 | `main` 반영 뒤 `gh workflow run "CI push" --ref <브랜치>` | 전체 CI와 `CI gate (push)`. 열린 PR의 체크 목록에 안 보임, 그 PR의 판정(mergeStateStatus) 불변 | `gh pr checks`, `mergeStateStatus` |
| T10 | ruleset 적용 뒤 시험 PR | 초안: 병합 불가. Ready·전체 통과 전: `BLOCKED`. `CI gate (PR)` success + GitGuardian success: `CLEAN`. 무거운 검사가 skipped여도 `CI gate (PR)`가 실패면 `BLOCKED` | `mergeStateStatus`, 병합 버튼 |
| T11 | 회귀: release·진단 workflow | 트리거 불변(파일 변경 없음) | diff |

T7·T7b·T10은 일부러 실패·취소를 만드는 시험이라 승인 범위에 포함해야 한다. 2026-12-03 실시험 결과는 §10. T8·T9·T10은 반영 전까지 미시험이었고 **2026-12-03에 수행했다(§10.4)**: T8 통과(`feature/ade` 2회, `main` 1회), T9 통과(PR 필수 검사 미우회), T10은 초안 `BLOCKED`와 Ready·gate 실패 `BLOCKED`까지 확인했다. Ready·gate 성공 뒤 `CLEAN` 전이는 Ruleset 적용 뒤 첫 실제 PR(이 문서 갱신 PR)에서 확인한다.

## 9. 남은 확인·결정

- 오너 결정 완료(§0.1): 안 2 실시험, 초안에서 `website`도 건너뜀. 검토 반영(§0.2): 판정 이름 분리.

| 남은 승인·결정 | 내용 | 상태(2026-12-03 갱신) |
| --- | --- | --- |
| PR #31 병합 | `feature/ade` 병합(실패 커밋·되돌림 한 쌍을 squash로 뺄지 포함), 뒤이어 `main` | **완료**: squash `b3dc9b41`(feature/ade), `main`은 `fa9e21da`로 fast-forward |
| T8 | 병합 뒤 `feature/ade`·`main` push에서 `CI push`/`CI gate (push)` 확인 | **통과**: run 47056659137·47069789679(feature/ade), 47074386596(main, attempt 2) |
| T9 | `main` 반영 뒤 `workflow_dispatch` 확인 | **통과**: run 47083815290, PR 필수 검사 미우회 |
| ruleset | `CI gate (PR)`(15368) + `GitGuardian Security Checks`(46505), bypass 없음, `main` strict 여부 | **적용**: `28647028`(main, strict) + `28647029`(feature/ade, non-strict), 둘 다 active |
| T10 | ruleset 적용 뒤 초안·ready·실패 판정 | **부분**: 초안 `BLOCKED`, Ready·gate 실패 `BLOCKED` 확인(PR #32). `CLEAN` 전이는 이 문서 갱신 PR에서 확인 |
| 관례 변경 | 조정자 확인 기준을 `CI gate (PR)`/`CI gate (push)`로 | **반영**: §6-6, `docs/history.md` 핵심 결정·발견 |
| merge queue | 지원 안 함(§3.4). 쓰려면 별도 설계 | — |

- 실시험으로 확인함(§10): GitGuardian은 초안·중간 SHA에서도 돈다. 취소된 실행의 판정 잡은 건너뛰지 않고 failure. 같은 SHA에 초안 실행(실패)과 ready 실행(성공)이 있으면 최신 실행이 판정에 쓰였다(`CLEAN`).
- 미확인: 취소된 실행의 알림 메일(조회 수단 없음), required status checks 규칙이 PR 병합 외 push에 주는 영향(시도 안 함, §6-6은 막힌다고 보고 PR 필수로 운영), Ruleset 활성 뒤 `CLEAN` 전이(이 문서 갱신 PR에서 확인).

## 10. 실시험 결과 (2026-12-03, PR #31)

시험 PR: https://github.com/wonseok-han/elsecrew/pull/31 (`orca/ade-ci-trigger` → `feature/ade`, 제목 `[CI 시험]`, 본문에 머지 금지). 브랜치 보호·ruleset 없음 상태. PR #30과 다른 실행은 건드리지 않았다.

### 10.1 1차 시험: 옛 단일 workflow, 판정 잡 이름 `CI gate` (head 74833d1e까지)

이 절의 체크 이름은 분리 전 `CI gate`·`website`·`test (…)`·`sidecar (…)`다. 판정 논리(초안 실패, 판정 시점 PR 재확인, needs success)는 §10.2의 `CI gate (PR)`와 같지만 이름과 workflow 구성이 달라 **새 이름의 근거로 그대로 쓰지 않는다.**

| 시험 | 이벤트 | head SHA | 실행 ID | 잡별 결과 | `CI gate` 결과·메시지 |
| --- | --- | --- | --- | --- | --- |
| T1 | PR 없이 브랜치 push | `a129d4db` | 없음 | — | — (20초 뒤 `gh run list` 비어 있음) |
| T2 | 초안 PR 열기(`opened`) | `a129d4db` | 47042799094 | website·test·sidecar skipped(러너 없음) | **failure**, 4초. `[CI 미검증(초안)] 초안(draft) PR이라 전체 CI를 돌리지 않았습니다. 이 커밋은 아직 검증되지 않았습니다. 검증하려면 PR을 'Ready for review'로 바꾸세요.` |
| T3 | 초안에서 push 2회(약 1초 간격, `291e5bbe` → `ffcd156b`) | `ffcd156b` | 47042886414 | 모두 skipped | **failure**, 2초, 초안 메시지(T2와 같음) |
| T4·T5 | ready 전환 → 약 30초 뒤(잡 7개 실행 중) 실패 커밋 push | `ffcd156b` | 47042940899 (**cancelled**) | 무거운 잡 7개 모두 cancelled(42~49초 실행 뒤) | **failure**, 5초(`always()`로 취소 뒤에도 돎). `[전체 CI 미통과] 최신 head가 아님(지금 head 54e07ecd…); 성공하지 않은 잡 website=cancelled; test=cancelled; sidecar=cancelled` |
| T7·T6 | 실패 커밋(`synchronize`) → website 실패 확인 직후 초안 전환 | `54e07ecd` | 47043003332 (**cancelled**) | website **failure**(41초, `not ok 3 - CI trial: intentional failure`), 나머지 6개 cancelled(53~68초 뒤) | **failure**, 4초. `[전체 CI 미통과] 판정 시점에 초안으로 바뀜; 성공하지 않은 잡 website=failure; test=cancelled; sidecar=cancelled` |
| T6 | 초안 전환(`converted_to_draft`) | `54e07ecd` | 47043187515 | 모두 skipped | **failure**, 6초, 초안 메시지 |
| T7 되돌림 | 초안에서 되돌림+문서 push(`synchronize`, 초안) | `74833d1e` | 47043501086 | 모두 skipped | **failure**, 5초, 초안 메시지 |
| T6 다시 ready·T4 | ready 전환(`ready_for_review`) | `74833d1e` | 47043536025 (**success**) | website 44초, test macOS 6분 0초·Windows 5분 23초, sidecar storage-a 7분 3초·storage-b 15분 25초·chat 12분 44초·rest 13분 7초, 모두 success | **success**, 3초. `mergeStateStatus` `CLEAN`. 같은 SHA의 앞선 초안 실행(failure)보다 최신 suite가 판정에 쓰임 |
| T7b | 수동 취소 | — | — | 승인 범위 밖이라 하지 않음. 대신 T4·T5·T6의 concurrency 취소에서 `CI gate`가 건너뛰지 않고 failure임을 확인 | |
| T8·T9·T10 | `feature/ade`·`main` push, `workflow_dispatch`, ruleset | — | — | **미시험**(실제 승인과 병합·기본 브랜치 반영·ruleset 적용 전까지) | |
| T11 | 다른 workflow | — | — | 파일 변경 없음(diff 확인) | |

발견:
- **연속 push 병합**: 약 1초 간격의 push 2회는 `pull_request` 실행 1개(나중 SHA)로 합쳐졌다. 중간 SHA `291e5bbe`에는 Actions check suite가 없고 GitGuardian만 돌았다. 그래서 concurrency의 "이전 실행 취소"는 T3에서 볼 수 없었고, T4·T5(ready 뒤 새 push)와 T6(초안 전환)에서 확인했다. 중간 SHA는 head가 아니라 필수 검사 판정과 무관하다.
- **취소된 실행은 통과로 바뀌지 않는다**: 취소된 두 실행 모두 `CI gate`가 `always()`로 4~5초 돌아 failure를 남겼다(skipped 아님). 실행 전체의 결론은 `cancelled`.
- **판정 시점 재확인이 동작한다**: 이벤트 당시의 SHA·초안 여부가 아니라 판정 시점의 PR 상태로 "최신 head 아님", "초안으로 바뀜"을 잡았다.
- **비용**: 초안 실행은 ubuntu 잡 1개(2~6초)뿐이고 macOS·Windows 러너는 0. 취소된 두 실행의 무거운 잡은 각각 약 45초·약 65초 돌다 멈췄다.
- **check 이름**: 초안에서 matrix 잡은 전개되지 않은 이름 하나로 skipped 보고(`test`, `sidecar (macos, ${{ matrix.shard.name }})`), `website`는 `skipping`. 이 이름들은 같은 SHA가 ready로 전체 통과한 뒤에도 PR 체크 목록에 `skipping`으로 남았다(이름이 달라 최신 suite로 덮이지 않음). ruleset에는 판정 잡만 넣어야 하는 근거다(§6-5).
- **실행·잡 수(1차 전체)**: 실행 7개, 잡 기록 40개, 실제 러너에서 돈 잡 28개(macOS 15, Windows 3, ubuntu 10). 끝까지 돈 전체 실행은 47043536025 한 번.
- **GitGuardian**: 초안·중간 SHA 포함 모든 SHA에서 success.
- **보호 없음 상태의 판정**: 초안·`CI gate` 실패 상태에서 `mergeStateStatus`는 `UNSTABLE`(막힘 아님). 지금은 GitHub가 병합을 막지 않으므로, ruleset 전까지는 사람이 `CI gate`를 보고 판단해야 한다.

### 10.2 2차 시험: 판정 이름 분리 뒤 (`CI gate (PR)`)

| 시험 | 이벤트 | head SHA | 실행 ID | 잡별 결과 | `CI gate (PR)` 결과·메시지 |
| --- | --- | --- | --- | --- | --- |
| 분리 첫 실행 | ready PR에 push(`synchronize`) | `2d0d4e32` | 47046877868 (workflow `CI`) | `checks / website` success 51초, `checks / test (macos-latest)` **failure** 68초, `checks / test (windows-latest)` **failure** 170초, `checks / sidecar (macos, storage-a·storage-b·chat·rest)` success(최장 storage-b 1,043초) | **failure**, 4초. `[전체 CI 미통과] 성공하지 않은 잡 checks=failure`. `mergeStateStatus` `UNSTABLE` |
| 수정 뒤 최종 실행 | ready PR에 push | 이 문서가 든 커밋(최종 head) | 이 커밋 뒤 실행 | 이 커밋보다 뒤의 실행이라 여기 적을 수 없다. 조정자 보고와 `docs/history.md` 다음 엔트리 | |

- **test 실패 원인(설계 결함 아님)**: 저장소 시험 `tests/m5-preview-policy.test.mts`의 "the preview's real-app checks say they are macOS only…"가 `.github/workflows/ci.yml`에서 "m5:test:preview-ui … CI에서 돌리지 않는다" 주석을 찾는다. 그 주석이 잡 정의와 함께 `ci-checks.yml`로 옮겨져 실패했다. 시험이 읽는 파일을 `ci-checks.yml`로 바꿨다(로컬 `npm test` 1072/1072). 첫 로컬 검증은 actionlint와 판정 셸만 돌려 이 시험을 놓쳤다.
- **분리가 의도대로 동작한 증거**: 판정 체크 이름은 `CI gate (PR)`(앱 `github-actions` 15368), 무거운 검사는 `checks / …`로 나왔다. 옛 `CI gate`·`CI gate (push)` 체크는 이 SHA에 생기지 않았다. 안쪽 잡 하나가 실패하자 `checks` 결과가 `failure`가 되고 `CI gate (PR)`가 실패했다. GitGuardian은 success.
- `CI push`·`CI gate (push)`는 PR 브랜치 push라 실행되지 않았다(기본 브랜치에 그 workflow가 아직 없어 `gh run list --workflow "CI push"`도 찾지 못함). T8·T9 미시험.

### 10.3 3차: 내부 잡 판정 복원 (로컬 커밋, 아직 push 안 함)

77c1f43d 독립 검토에서 이벤트별 gate 이름 분리는 PASS, 다만 재사용 workflow로 옮기며 세 잡 판정 계약이 사라졌다는 지적을 받아 `verdict` 잡과 출력 확인을 더했다(§0.2·§3.2-3·§5). 로컬 검사만 했고 새 CI 실행은 없다. 변경 범위 독립 검토 뒤 push하면 확인할 것:

| 확인 | 기대 |
| --- | --- |
| 체크 이름 | `checks / verdict` 하나가 늘어 무거운 검사 7 + `checks / verdict` + `CI gate (PR)` + GitGuardian |
| 출력 전달 | `CI gate (PR)` 로그의 잡 결과에 `{"checks":{"result":"success","verdict":"success"}}` |
| 판정 | ready·최신 head라 `CI gate (PR)` success |

### 10.4 반영 뒤 시험: T8·T9·T10 (2026-12-03)

| 시험 | 이벤트 | head SHA | 실행 ID | 결과 |
| --- | --- | --- | --- | --- |
| PR #31 병합·T8 | `feature/ade` push(PR #31 squash 병합) | `b3dc9b41` | 47056659137 (`CI push`) | 무거운 7개 + `checks / verdict` + `CI gate (push)` 9개 success. 이 SHA에 `CI gate (PR)` 체크 없음 |
| PR #30 병합·T8 | `feature/ade` push(PR #30 병합) | `fa9e21da` | 47069789679 (`CI push`) | 9개 success. `CI gate (PR)` 체크 없음 |
| `main` 반영·T8 | `main` fast-forward push(`cfb92015` → `fa9e21da`, Ruleset 적용 전) | `fa9e21da` | 47074386596 (`CI push`) | attempt 1 failure: `checks / sidecar (macos, chat)` 러너 미할당 0스텝 취소(15분 대기) → `checks / verdict` `sidecar=abandoned` failure → `CI gate (push)` `checks=abandoned` failure. 오너 승인으로 `--failed` 재실행 1회, attempt 2 9개 success(`잡 결과: {"checks":{"result":"success","verdict":"success"}}`). `CI gate (PR)` 체크 없음 |
| Ruleset 적용 | — | — | — | `28647028`(main, strict true), `28647029`(feature/ade, strict false) 생성(§6-5 표) |
| T10 초안 | 시험 PR #32 초안 열기(`orca/ci-ruleset-verify-t10` → `feature/ade`, 시험 메모 1줄) | `c4355b67` | 47083703386 (`CI`) | `checks` skipping, `CI gate (PR)` failure(annotation 제목 `CI 미검증(초안)`), GitGuardian success. `mergeStateStatus` **`BLOCKED`**(보호 없을 때는 `UNSTABLE`이었음, §10.1) |
| T9 | `gh workflow run "CI push" --ref orca/ci-ruleset-verify-t10` 1회 | `c4355b67` | 47083815290 (`CI push`, `workflow_dispatch`) | 9개 success. 같은 SHA에 `CI gate (push)` success가 생겼지만 PR #32의 `gh pr checks`·`statusCheckRollup`에는 `CI gate (PR)` failure·`checks` skipped·GitGuardian만 보였고, 실행 중과 완료 뒤 모두 `BLOCKED`. 수동 실행으로 PR 필수 검사를 우회할 수 없다 |
| T10 Ready | PR #32 Ready 전환(`ready_for_review`) | `c4355b67` | 47087257854 (`CI`) | 실행 중 매분 `BLOCKED`(10:34~10:58Z). 결과 failure: `checks / sidecar (macos, storage-a)`·`storage-b`가 러너 미할당 0스텝 취소, 나머지 5개 success → `checks / verdict`·`CI gate (PR)` failure. 완료 뒤에도 Ready 상태에서 `BLOCKED`. 재실행하지 않음 |
| 정리 | PR #32 | — | — | 병합 없이 close(`mergedAt` null), 원격·로컬 시험 브랜치 삭제 |

- **확인함**: 통합 브랜치 push는 `CI gate (push)`만 만들고 `CI gate (PR)`를 만들지 않는다. Ruleset 활성 뒤 초안과 gate 실패는 `UNSTABLE`이 아니라 `BLOCKED`다. 수동 실행은 PR 판정에 섞이지 않는다.
- **러너 미할당**: macOS arm64 호스티드 러너가 15분 안에 잡을 받지 못하면 그 잡은 0스텝 `cancelled`가 되고, 내부 판정이 `abandoned`로 보고 실패한다. 판정이 기대대로 막은 것이고 코드 결함은 아니다. 재실행 기준은 §6-6.
- **남은 확인**: Ready·`CI gate (PR)`·GitGuardian success 뒤 `BLOCKED` → `CLEAN` 전이. Ruleset 적용 뒤 첫 실제 PR인 이 문서 갱신 PR에서 확인하고, 결과는 그 PR과 다음 `docs/history.md` 엔트리에 남긴다(이 커밋보다 뒤의 실행이라 여기 적을 수 없다).
