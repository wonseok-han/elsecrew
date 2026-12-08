### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — PR #28 Codex 3차 확인(경쟁 조건 2) 반영: 측정 도구 폴더 설계 교체 (`orca/ade-read-latency-ledger`)
3차 확인 `/private/tmp/elsecrew-pr28-r3.EIgKhn/REVIEW-pr28-r3.md`(대상 3bdb1fd9). 링크 세 경우는 해소됐고, 다른 프로세스가 경로를 바꾸는 경쟁 둘이 남았다: 복사 중 대상 바꿔치기 → 소유 확인 없이 재귀 삭제, 준비와 완료 사이에 심은 표식 링크 → 일반 쓰기로 외부 파일 덮어쓰기. 조정자 지시대로 검사를 더 쌓지 않고 설계를 바꿨다. 현행 설명은 architecture "엔진 루프와 실행 시작"의 합성 측정.

- **새 설계**(`scripts/m5-read-latency-bench.mjs`): 측정은 받은 경로를 지우거나 덮어쓰지 않는다. 실행마다 `fs.mkdtempSync` 작업 폴더를 만들고 그 안에 시드를 **새로 생성**해 쓰며, 끝나면 그 폴더만 지운다(`inWorkFolder`). 시드 폴더는 없는 경로에만 `mkdirSync`(recursive 없이, `createSeedFolder`), 표식·결과·타이밍 파일은 O_CREAT|O_EXCL|O_NOFOLLOW(`writeNew`)로 만든다. `--out`이나 그 타이밍 파일이 이미 있으면 시작 전에 거절한다(`resultFiles`). `restoreSeed`·`readPristine`·`.pristine`·표식 소유 확인·형제 임시 폴더 교체·`--seed` 옵션은 모두 지웠다.
  - **지시와 다른 점**: 지시는 "시드를 mkdtemp 폴더에 복사해 쓰기"였지만, 시드 원장과 git 작업 공간이 프로젝트·작업 폴더의 **절대 경로**를 담아 다른 곳에 복사하면 엔진이 원래(사용자) 경로의 폴더를 쓰게 된다. 예전 설계가 같은 경로로 되살리던 이유다. 그래서 실행마다 mkdtemp 안에서 시드를 생성한다(약 70초 추가). 같은 크기 설정의 시드는 개수·페이로드 크기가 같고 ID만 다르다. `--make-seed <새 폴더>`는 들여다볼 시드를 만들 뿐 측정에 쓰이지 않는다.
  - Rust 시드는 폴더가 없을 때만 부모 없이 하나 만든다(`create_dir`). 측정에서는 Node가 먼저 만든다.
- **시험**(`tests/m5-read-latency-bench.test.mts`, 8/8, Windows는 파일 링크 시험·`/tmp` 시험 건너뜀): (1) 실행 중 사용자 폴더를 옮기고 다른 폴더를 같은 이름으로 두어도 둘 다 남고 작업 폴더만 사라짐, (2) 시드 폴더를 만든 뒤 표식 자리에 외부 파일을 가리키는 링크(살아 있는·끊긴)를 심으면 표식 쓰기가 `EEXIST`로 실패하고 외부 파일은 그대로, 기존·빈·링크 폴더와 없는 부모는 시드 폴더로 거절, 기존 결과·타이밍 파일은 거절·보존, 실패한 실행도 작업 폴더만 지움, `/tmp` 정규화, 그리고 기존 `GIT_*` 필터·판정 시험. (2)는 수정 전 스크립트로 직접 돌려 외부 파일이 표식 JSON으로 덮어써지는 것을, 새 코드는 `EEXIST`로 거절하는 것을 확인했다. (1)의 경로(복원·교체)는 코드에서 없어졌다.
- **끝까지 실행**: 작은 설정(이벤트 900, 1라운드)으로 시드 생성 → 측정 → 결과·타이밍 파일 생성 → 작업 폴더 0개 남음, 시작 4개 수락, 표본 부족으로 `INCOMPLETE`·종료 1(예상대로). 같은 `--out`으로 다시 실행하면 시작 전에 거절.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — PR #28 Codex 재검토(차단 1: 링크를 통한 삭제) 반영 (`orca/ade-read-latency-ledger`)
재검토 `/private/tmp/elsecrew-pr28-rereview.EQOY0L/REVIEW-pr28-r2.md`(대상 913b4c28). Git 격리·I2·I3·경미는 해소, 영수증 전 재시도 거절은 base 동작으로 확인됐다. 남은 차단은 측정 도구가 링크를 따라가는 것이었다.

- **원인**: 표식 확인이 폴더·표식 파일의 심볼릭 링크를 따라갔고, 복원은 원본이 별개의 실제 폴더인지 보지 않고 복사 전에 대상을 지웠다. 재현 셋: `.pristine`이 원본을 가리키는 링크면 원본 삭제 후 복사 ENOENT, 대상 안 표식이 다른 폴더 표식을 가리키는 링크면 표식을 만들지 않은 폴더의 `keep.txt` 삭제, `--make-seed`에 링크 경로를 주면 백업 대신 링크 복제.
- **수정**(`scripts/m5-read-latency-bench.mjs`): 대상·원본·표식이 `lstat`로 링크면 거절(`refuseLink`, 표식은 실제 폴더 안의 실제 파일만 읽음). 대상과 원본의 실제 경로가 같거나 서로를 품으면 거절. 교체는 형제 임시 폴더로 복사가 끝난 뒤 기존 대상 삭제 → `rename`.
- **시험**: `tests/m5-read-latency-bench.test.mts`에 재현 셋을 그대로 고정(`re-review 1~3`). 수정 전 스크립트로 돌리면 셋 모두 실패, 수정 후 9/9 통과. 표식 파일 링크 시험은 Windows에서 건너뛴다(파일 링크 권한). 복사 실패 시험은 넣지 못했다: `fs.cpSync`는 권한 오류에서 예외 대신 프로세스를 끝낸다(`libc++abi … filesystem_error`). 그때도 대상은 아직 지우기 전이라 남고, 남는 것은 임시 폴더뿐이다.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — PR #28 Codex 검토(차단 2·중요 2·경미 1) 반영 (`orca/ade-read-latency-ledger`)
검토 `/Users/wonseok-han/orca/workspaces/elsecrew/REVIEW-pr28.md`(대상 c20eb3f4). 제품 원장 경로에는 차단이 없었고, 차단 둘은 측정 도구에 있었다. 현행 설명은 architecture "엔진 루프와 실행 시작"의 합성 측정과 §2 "원장 쓰기 증분화".

- **B1 시드 소유 확인 전 삭제**: `--seed`가 형제 `.pristine`만 있으면 대상을 지우고 그 뒤에 `seed.json`을 읽었고, `--make-seed`는 기존 `.pristine`을 지웠다. 이제 `--make-seed`는 비었거나 없는 폴더만 받고 기존 `.pristine`은 거절하며, 둘에 표식 파일(`.elsecrew-read-latency-seed`: 도구 이름·정규 경로)을 남긴다. 측정은 표식 있는 원본과 `seed.json`(schema·라운드·작업 수)을 먼저 확인하고, 대상은 같은 표식이 있을 때만 지운다. 시험 `tests/m5-read-latency-bench.test.mts` 3건, 검토의 재현(`data/keep.txt` + 다른 `data.pristine`)을 CLI로 다시 돌려 거절·보존 확인.
- **B2 상속된 `GIT_DIR`**: 시드의 git 명령이 호출 셸의 `GIT_DIR` 등으로 다른 저장소를 바꿀 수 있었다. Node는 cargo에 `GIT_*`를 빼고 넘기고, Rust 시드의 git은 `env_clear` 뒤 `GIT_*` 아닌 변수만 다시 넣으며 `rev-parse --absolute-git-dir`가 그 폴더 자신의 `.git`인지 확인한다(`seed_git`). 시험 `read_latency_seed::the_seed_repository_ignores_git_variables_pointing_elsewhere`(다른 저장소를 가리키는 `GIT_DIR`·`GIT_WORK_TREE`·`GIT_INDEX_FILE`·`GIT_COMMON_DIR`: 그 저장소 HEAD·인덱스 불변, 시드 저장소에 커밋), Node 환경 필터 시험. `GIT_DIR=/nonexistent/.git`를 둔 셸에서 작은 시드 생성 성공. 제품 git은 원래 `env_clear()`라 해당 없음.
- **I3 압축 경계·재시도 고정**: 고정 시험 `compaction_boundaries_and_retries_behave_alike_with_and_without_lookups`(V10·V13, 증분과 옛 전체 재생의 결과·projection 동일 단언). 이벤트 1,012개 → 압축(첫 이벤트 삭제 확인) → 그 이벤트 같은 재시도 `DuplicateNoOp`, 다른 내용 `Conflict` → 삽입 뒤 실패 주입(아무것도 안 남음) → 같은 이벤트 재시도 `Committed` → 1,017개 더 → 두 번째 압축(더 뒤 경계 확인) → 조건 붙은 upsert `Committed`(순번 2,031) → 낡은·건너뛴 순번 거절 → `verify_projection_replay`·재열기. 연산 조회 생략 돌연변이를 넣으면 이 시험이 실패한다(복구함).
  - **함께 찾은 원래 동작(변경 아님)**: 압축된 원장에서 방금 커밋한 살아 있는 이벤트를 정비(영수증)가 오기 전에 같은 내용으로 다시 보내면 `DuplicateNoOp`가 아니라 `storageSchemaMismatch`로 거절된다(쓰기 없음). 옛 전체 재생도 같다. 정비 뒤에는 `DuplicateNoOp`. 응답을 잃은 쓰기를 곧바로 다시 보내는 제품 경로가 압축된 DB에서 이 오류를 볼 수 있는지는 확인하지 않았다(후속 확인 후보).
- **I2 시작 실패를 성공으로 종료**: `judgeReport`가 라운드 수, 시작 수락 수(라운드×4), 따뜻한 실행 유지, 조건·읽기별 표본 5개 이상, 읽기 실패 0을 본다. 하나라도 어긋나면 `INCOMPLETE`·종료 코드 1, 이유는 `report.problems`. Node 시험 1건, 1라운드 실측(시작 4개 모두 수락, 시작 중 표본 0)이 `INCOMPLETE`·종료 1로 끝남을 확인.
- **경미 `/tmp` 경로**: Node(`canonicalTarget`, 부모 realpath)와 Rust 시드(`canonicalize`) 양쪽에서 정규화. `/tmp/elsecrew-mini-seed-*`로 작은 시드 생성 성공(`/private/tmp/...`로 기록).
- **Windows CI(b7234150)**: 새 Node 시험이 `/usr/bin/ditto`(macOS 전용)와 심볼릭 링크 때문에 실패했다. 복사를 `fs.cpSync`(링크는 링크로, 덮어쓰기 없음)로 바꾸고, Windows에서는 junction을 쓴다. 작은 시드 생성 → 복원 → 시드 저장소 git 상태 확인으로 새 복사가 실제 시드에서 동작함을 확인.
- **검증**: `cargo test -p elsecrew-sidecar --lib -- storage::tests::ledger_append read_latency_seed` 6/6(무시 1, 196초), Node 새 시험 6/6. 이 작업 공간의 `npm test` 전체는 `node_modules` 없음(`typescript` 패키지 없음)으로 14개 파일이 불러오기에서 실패해 CI에 맡긴다. 제품 코드(원장 경로)는 이번에 바꾸지 않았다.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — ADE 실행 시작 중 읽기 지연: 원장 쓰기 증분화 (`orca/ade-read-latency-ledger`, 기준 feature/ade = main 25a577e2)
조정자 지시 작업. PR #25 실측(작업 중 실행 1개 옆에서 Claude 2·Codex 2 시작, 1초마다 세 읽기)에서 시작 중 파일 읽기/승인 목록/작업 조회 p95가 36.8/36.2/35.9초였고, 원인 후보는 쓰기마다 원장 전체를 재생하는 비용이었다. 현행 설명은 architecture §2 "원장 쓰기 증분화"와 "엔진 루프와 실행 시작"의 합성 측정.

- **합성 측정 도구**: `scripts/m5-read-latency-bench.mjs` + 시드 시험 `read_latency_seed::write_read_latency_seed`(무시 시험, `--make-seed`). 원장 8,666개·45.7MB, 라운드 12회(라운드마다 별도 프로젝트: 프로젝트 기록이 준비된 작업 공간을 모두 담아 한 프로젝트에 작업 100개를 만들면 프로젝트 쓰기가 제곱으로 커져 71.8MB가 됐다). 엔진은 별도 프로세스(stdio, `--stdio-agent-fixture paced-long-stream-read-only`), 계정·공급자·사용자 데이터 없음, 자기 PID만 종료. 조건 고정: 실계정 측정과 같은 debug 엔진(개발 앱은 `target/debug` 엔진을 띄움), 같은 시드를 원본에서 같은 경로로 되살림, 같은 스크립트·같은 시작 시점 수열. 엔진 타이밍 기록에 `ledger.load`·`ledger.replay` 단계를 추가했다.
  - 함정 1: 시작이 0.4초로 줄자 1초 틱이 시작 구간을 한 번도 맞히지 못했다(따뜻한 구간 12번째 틱 직후 시작 → 위상 고정, 표본 0). 시작 시점을 라운드마다 정해진 수열(0~1초)로 흩고, "시작 중"은 시작 요청이 엔진에 있던 구간과 겹친 읽기로 센다.
  - 함정 2: 코디네이터 역할이 읽기 전용이라 가짜 실행도 `paced-long-stream-read-only`여야 한다(아니면 handshake 불일치로 거절).
- **기준선 → 개선 후**(합성, debug 엔진, 실행 시작 48회 모두 수락, 따뜻한 실행 유지):

  | 지표 | 기준선(25a577e2+계측) | 개선 후 |
  | --- | --- | --- |
  | 시작 중 파일 읽기/승인 목록/작업 조회 p95(1초 틱) | 9,643/9,602/9,602ms (n=113) | 360/336/336ms (n=5) |
  | 같은 지표, 250ms 틱(보조, 표본 늘림) | 9,358/9,336/9,336ms (n=434) | 423/397/397ms (n=25) |
  | 4개 시작 구간(첫 요청~마지막 답) p50 | 9.4초 | 0.41초 |
  | `run.startAgent` 처리 p50 | 2,033ms | 72ms |
  | 시작 구간 원장 재생 | 396회·64.0초(한 번 약 160ms) | 0 |
  | 실행 중(5개) 세 읽기 p95 | 911/882/882ms | 87/63/63ms |
  | 루프 한 번 최장 점유(폴링) | 1.71초 | 0.28초 |

  - **실계정 수치와 직접 비교할 수 없다.** 실계정(36.8초)은 네이티브 Claude·Codex 시작(확인 작업자·서명 확인·여러 걸음·handshake), Electron IPC, 실제 개발 DB, 작업 중 Codex 1개였다. 합성은 같은 원장 크기·같은 debug 빌드에서 "시작의 쓰기가 원장을 재생하며 루프를 잡는" 구조만 재현하고, 가짜 시작은 요청 하나에서 끝난다. 원장 재생 한 번은 합성 약 160ms, 실측 약 0.6초였다(원장 구성 차이로 추정). 그래서 합성의 개선 배수를 실계정 수치에 곱해 예측하지 않는다. 1초 목표는 합성에서만 확인했다.
  - release 엔진(3라운드, 옛 분류 방식)에서도 재생 한 번은 약 170ms였다(의존 crate가 개발 빌드에서도 최적화됨, 추정).
- **증분화**(`storage/ledger_append.rs` `LedgerAppend`): 연산은 `operation_id` UNIQUE 색인으로 찾아 기존 판정 함수에 주고, 집계의 현재 기록은 그 집계의 마지막 이벤트(없으면 최신 압축 기준선)에서 재생과 똑같이 만들어 저장된 행과 대조하며(다르면 `projectionMismatch`로 거절, 아무것도 안 씀), 새 기록은 재생이 접는 바로 그 한 걸음(`ledger_record_after_v1`·`compacted_record_after`)으로 만든다. 쓰기 경계(IMMEDIATE 트랜잭션 하나)·순서·롤백·실패 주입 지점은 그대로이고, 전체 재생 검사는 시작 검사·lifetime 기록·압축·내용 지우기에 남는다. `chat_erasure`의 자체 재생과 마지막 추가는 손대지 않았다.
- **보존 증명**: `storage/tests/ledger_append.rs` 시험 4개. 같은 무작위 스크립트를 증분 쓰기와 예전 전체 재생(시험 전용 `with_full_replay_oracle`, 같은 인터페이스 뒤의 옛 알고리즘)에 돌려 매 걸음 결과(오류 종류·문구까지)·원장·projection이 같고 `verify_projection_replay`(저장된 projection = 결정적 재생)를 통과한다. V8 6시드×70걸음, V10·V13 각 4시드×70걸음(압축: 이벤트 1,010개 패딩 뒤 정비 400틱, 다시 열기 포함), 끝에서 admission으로 다시 연다. 걸음: 중복·충돌 연산, 틀린·낡은 순번, id 다른·비정규 페이로드, 재사용 이벤트 ID, 조건 틀린 묶음, 삽입 뒤 실패 주입(롤백), 낡은 기록의 후속 메시지, `app_instance`. 돌연변이 확인: 묶음 안의 앞선 쓰기를 무시하게 하면 V8 시드 15838 19걸음, 연산 조회를 빼면 시드 7919 3걸음에서 실패했다(복구함). 그 밖에 저장 행 변조 시 쓰기 거절, 한 묶음의 같은 집계 두 번.
  - 처음 구현은 실패 주입 지점을 재생 한 걸음 뒤에 두어 기존 시험 `bounded_v6_ready_append_invalidates_but_duplicate_and_conflict_do_not`이 잡았다(주입 오류 대신 id 불일치 오류). `append_then`으로 삽입과 한 걸음 사이에 되돌렸다.
- **원래 있던 틈(이번 변경 아님, 미수정)**: 압축된 원장의 재생은 페이로드 정규 JSON 여부를 보지 않아, 비정규 페이로드를 직접 `append_event`하면 예전에도 지금도 커밋되고 다음 시작 검사에서 거절된다(`source column is not valid canonical JSON`). 제품 쓰기는 늘 `canonical_json_v1`을 거쳐 닿지 않는다.
- **검증**: `cargo test --workspace` core 272·protocol 75·sidecar 997(무시 47)·stdio 통합 16 실패 0(sidecar 1065초). 새 시험 4개 통과(압축 묶음 164초, CI `storage-b` 묶음에 들어감). `git diff --check`, `m5:check:history`.
- **PR #28**(base `feature/ade`): CI(87e553d3) 8개 모두 통과, CLEAN·MERGEABLE. `sidecar (macos, chat)`은 두 번 시험 전에 취소됐다(주석 "The job was not acquired by Runner of type hosted even after multiple attempts", macOS arm64 실행기 용량 부족, 단계 0개). 세 번째에 통과. `test (macos-latest)` 첫 실행은 렌더러 스모크 `older conversation page` 시간 초과(sidecar 안 쓰는 화면 시험, 이번 변경 무관)였고 재실행 통과.
- **남은 것**: 실계정 재측정(범위 밖, 승인 필요)으로 네이티브 시작에서 1초를 확인해야 한다. 네이티브 시작은 확인·서명·handshake 걸음이 더 있고, 합성 개선 뒤 남은 루프 점유는 실행 폴링(최장 0.28초)과 정비 틱(최장 71ms)이다. Codex `failed at initialize`는 별도.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — ADE 안정화 A 후속: 소유 미확인 그룹원 기록·불안정 시험 (`orca/ade-stab-a-followup`, 기준 feature/ade 99f05fd8)
PR #25는 Codex 머지 가능 판정 뒤 `feature/ade`에 병합됐다(99f05fd8). 남은 두 가지만 다룬다.

- **소유 미확인 그룹원(Codex 중요)**: 시작 시각 없는 리더의 그룹원만 남은 경우, 첫 복구는 신호를 피했지만 재확인(`#orphansAlive`)이 `#groupMembers`로 그 그룹원 PID를 일반 프로세스 기록에 넣어 저장했다. 다음 앱 시작은 기록된 PID를 이 작업의 것으로 보고 SIGKILL을 보냈다. 재확인도 `#unidentified`면 그룹원을 기록에 넣지 않고 번호로만 보호한다. 시험 `ADE stabilization A follow-up: members of a group whose owner cannot be told …`(관리자 두 번 시작: 신호 없음·기록에 그룹원 없음·보호 유지, 그룹이 사라지면 settled). 되돌리면 기록 단언이 실패하고, 그 단언을 빼면 두 번째 시작의 SIGKILL 단언이 실패한다(실제로 신호가 감을 확인).
- **불안정 시험** `stuck_large_lines_release_their_slots_and_another_run_proceeds`: 막힌 줄 둘의 정지 시계는 마지막 데이터가 읽힌 때 기준이라 부하에 따라 어긋나고, 세 번째 실행은 먼저 풀린 자리 하나로 4프레임을 끝내 루프를 빠져나와 두 번째 거절 전에 단언했다(CI [true,false]). 두 조건(세 번째 4프레임, 막힌 줄 모두 거절)을 순서 없이 각각 끝까지 기다리게 바꿨다(시간 한도 30초는 멈춤 감지용). 로컬에서는 두 거절이 같은 순간(루프 시작 +300ms)이라 결정적 재현은 못 했다(인위적 간격 주입도 정지 시계를 어긋나게 하지 못함). 5회 반복 통과.
- **검증**: `pnpm build`, `npm test` 1064/1064, `cargo test -p elsecrew-sidecar --lib -- provider_login_io` 18/18 ×5, `git diff --check`.
- **PR**: #26 (`feature/ade` 대상). CI(3140a6c9) 8개 모두 첫 실행에 통과, CLEAN·MERGEABLE.
- **다음 할 일**: 검토·머지 판단.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — PR #25 5차 확인(시작 시각 없는 리더) 반영 (`orca/ade-stab-a-engine`)
Codex 5차 확인(HEAD ed96c7e0): 4차 차단 3건·경미 1건 해소, 새 차단 1건(코디네이터 전달). 범위는 이 한 경로로 좁혔다.

- **경로**: 빌드 A의 첫 `ps`만 실패하면 A는 `{leader:900, processes:[]}`(시작 시각 없음)로 기록된다. 재시작 뒤 목록에 같은 리더가 있어도 `#groupMembers`는 시작 시각이 없으면 '번호 재사용'으로 보고 빈 배열을 돌려, A가 살아 있는데 settled:true가 나갔다.
- **수정**: `#unidentified` — 시작 시각 없는 리더의 번호나 그 그룹(pgid)이 목록에 있으면 신원 미확인으로 기록을 유지한다(`#recover` 생존자·`#orphansAlive` 재확인 둘 다). 누구의 것인지 모르므로 그 그룹에는 신호도 보내지 않는다(이전엔 리더가 없고 구성원만 있으면 SIGKILL을 보냈다). 사람의 '예'로도 숨기지 않는다. 목록에서 사라지면 정리된다.
- **시험**: Node `PR #25 re-review round 5: …`(리더가 목록에 있는 경우·그룹 구성원만 있는 경우: 의심·신호 없음·빌드 거절·재확인·'예' 뒤에도 보호, 사라지면 settled; 아무것도 목록에 없으면 바로 settled). B2 속성 시험 생성기에 `leaderNoStart` 기록 종류 추가.
- **돌연변이 확인**: 미확인 판정 없음·신호 보냄·재확인에서 버림·복구에서 버림 네 가지를 각각 되돌리면 실패(신호 보냄은 회귀 시험만, 나머지는 회귀+속성 시험).
- **남은 위험 추가**: 시작 시각 없는 리더 번호가 재부팅 없이 다른 프로그램에 재사용되면, 그 프로그램이 끝날 때까지 보호가 풀리지 않는다('예'로도 안 풀림). 기록 쓰기 쪽에서 시작 직후 시작 시각을 얻는 개선은 범위 밖이라 후속.
- **검증**: `pnpm build`, `npm test` 1063/1063, `git diff --check`, `m5:check:history`. Rust는 바뀌지 않아 4차 실행(실패 0)을 그대로 쓴다.
- **CI**(ddd24248): 8개 모두 첫 실행에 통과, PR #25 CLEAN. 기록 커밋 b4c89f20에서는 sidecar rest의 기존 시험 `stuck_large_lines_release_their_slots_and_another_run_proceeds`가 한 번 실패했다(`refused` [true,false]: 막힌 줄 하나만 풀려도 세 번째 실행이 4프레임을 받아 두 번째의 시간 초과 전에 단언에 닿는 경합으로 추정, 이번 변경과 무관·같은 코드 ddd24248 통과). 실패 작업만 재실행해 통과했다. 시험 쪽 경합 수정은 범위 밖이라 후속.
- **다음 할 일**: Codex 재확인, 머지 판단. 후속: 위 시간 의존 시험 안정화.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — PR #25 4차 확인(사람의 확인·빌드 꺼짐·쓰기 실패) 반영 (`orca/ade-stab-a-engine`)
Codex 4차 확인(HEAD a3b22167): 3차의 4경로 수정·회귀 시험은 확인, 새 차단 3건과 경미 1건(코디네이터 전달). 현행 설명은 architecture "빌드 쓰기 예약의 재시작".

- **(1) 사람의 '예'가 조회 없이 빈 기록·settled**: '예'가 먼저 다시 살피게(읽지 못하던 기록 재읽기) 했고, 리더만 남은 기록(시작 직후 첫 살핌 전 작업)을 버리지 않게 했다(`known`). 그룹이 끝났다는 증명은 프로세스 목록으로만 한다: `#orphansAlive`가 목록에서 그룹 구성원까지 살피고, 목록을 못 읽으면 미확인.
- **(2) 빌드 꺼짐 + 기록 없음 + 일시적 ps 실패**: 살필 기록이 없으면 목록 실패를 의심으로 보내지 않는다(그 의심은 기록 없음 때문에 settled가 못 나와 영구히 막혔다). 빌드가 꺼져도 `leftovers`·`confirmLeftovers` IPC는 열고, 엔진이 막고 있으면 창이 보일 때(`canAsk`) main이 실행마다 한 번 자기 대화상자로 묻는다(빌드 막대가 없으므로).
- **(3) 엔진 쓰기 실패 시 의심 미적용**: `preview_build_sync`가 의심을 쓰기 전에 메모리에서 먼저 막는다. 푸는 쪽(settled)은 여전히 써진 뒤에만.
- **경미**: B2 속성 시험 끝에서 사람의 '예' 뒤 settled·엔진 해제를 단언한다. 생성기에 리더만 남은 기록과 빌드 꺼짐(시드 절반)을 더했다.
- **시험**: Node `round 4 (1)`(리더만 든 기록+ps 실패+'예', 확인 직전 읽을 수 있게 된 기록), `round 4 (2)`(빌드 꺼짐: 연속 ps 실패에도 의심 없음, 한 번 묻기, 창 없을 때 미루기, IPC 열림·빌드 거절). Rust `a_suspicion_holds_in_memory_even_when_it_cannot_be_written`.
- **돌연변이 확인**: main 6가지(재살핌 없음·리더 기록 버림·목록 없이 판정·기록 없이 의심·꺼짐 때 IPC 거절·자동 묻기 없음)와 엔진 1가지(메모리 먼저 없음)를 각각 되돌리면 해당 시험이 실패한다. '기록 없이 의심'은 처음 시험(ps 1회 실패)이 같은 판정 안의 재살핌에 가려 놓쳤고, 연속 실패로 바꿔 잡았다.
- **검증**: `pnpm build`, `npm test` 1062/1062, `cargo test --workspace` core 272·protocol 75·sidecar 993·통합 16 실패 0, `git diff --check`, `m5:check:history`.
- **CI**(ab5bdd17): 8개 모두 첫 실행에 통과, PR #25 CLEAN.
- **남은 위험(후속 판단용)**: 이 영역(이전 앱 실행의 빌드 잔여 판정)은 '기록 파일 + 프로세스 목록 + 엔진 보류 파일 + 사람의 확인'의 네 근거를 맞추는 구조라, 근거 사이 조합마다 새 경로가 나올 수 있다. 알려진 한계: 1초 안에 생겼다 그룹·세션을 떠난 자손은 못 찾음, `ps` 목록이 계속 실패하는 컴퓨터에서는 기록된 그룹을 끝내 증명 못 함('예'로도 안 풀림), 빌드 꺼진 앱에서 사람이 '취소'하면 그 실행 동안 다시 묻지 않음(앱 재시작 필요), 엔진의 메모리 의심은 쓰기 실패 중 엔진이 재시작하면 main이 다시 보낼 때까지(엔진 준비 직후) 비어 있음.
- **다음 할 일**: Codex 재확인, 머지 판단.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — PR #25 3차 확인(B2 기록·상태 판정) 반영 (`orca/ade-stab-a-engine`)
Codex 3차 확인(HEAD fcb5d7e1): B1 해소·두 속성 시험 유효, B2의 기록·판정에 네 경로가 남아 머지 불가(코디네이터 전달, 별도 검토 파일 없음). 현행 설명은 architecture "빌드 쓰기 예약의 재시작".

- **(1) `ps` 목록 실패**: 읽은 PID를 버리고 표식만 남겨, 사람의 '예' 뒤 빈 기록과 settled:true가 나갔다. 이제 기록의 PID를 `unlisted` 표식과 함께 유지하고 '예'는 표식만 지운다(PID는 계속 살핌, 기록에도 남음).
- **(2) 재읽기 null**: `recordMissing` 검사가 재읽기보다 먼저라 한 번 settled:true가 나갔다. 다시 읽은 뒤 판정하도록 순서를 바꿨다. 속성 시험이 같은 계열의 구멍을 하나 더 찾았다: 한 번 읽어 안 PID가 `ps` 실패 중 기록이 손상·삭제되면 잊혔다 → 다시 읽어도 알던 PID는 유지(프로세스 단위 중복 제거).
- **(3) 손상 JSON**: 호스트가 모양이 틀린 기록을 빈 기록으로 받았다. 엄격한 `parsePreviewRunningRecordsV1`(목록·필드·여분 키·음수·빈 문자열 모두 거절, 앱이 쓰는 모양은 그대로 왕복)로 바꿔 읽기 실패와 같게 했다.
- **(4) 엔진이 먼저 풂**: 엔진은 자기 보류 파일만 근거라, 파일이 없으면 main이 살아 있는 이전 빌드를 알아도 막지 않았다. `preview.buildHolds`에 `leftoversSuspected`를 더해 main이 의심하는 동안 엔진이 `unknown`으로 모든 작업·삭제를 막고(파일에 써져 재시작에도 유지), main의 settled로만 푼다(둘 다 참이면 거절). 기록이 없기만 한 경우(새 설치)는 의심이 아니다. 해석은 코디네이터 지시 "main이 미확인으로 보는 동안 엔진이 먼저 풀지 않게"를 이렇게 구현한 것이다(Codex 재확인 필요).
- **경미**: Rust 속성 시험의 보호 검사를 작업 범위(`preview_build_blocks`)에서 예약 ID 단위(`mine[hold] == chat`)로 좁혔고 Node B1 속성 시험도 같게 했다(`jobHold`, 시험용).
- **시험**: Node `PR #25 re-review B2 (1)~(4)`, `B2 (property)`(60 시드×40걸음: 기록 종류 9가지를 시드마다 차례로, 손상·삭제·복구, `ps` 목록·개별 조회 실패 토글, 프로세스 종료, 사람의 예/아니오, 빌드 시작. 매 동기화: 살아 있는 이전 빌드가 있으면 settled 금지(사람이 아무것도 못 본 채 '예'한 경우 제외), main이 읽어 안 빌드가 살아 있으면 suspected이고 엔진 모형이 막음). Rust `a_suspected_earlier_build_holds_every_task_until_main_settles_it`, 속성 시험에 settled/suspected/둘 다 아님 무작위 동기화와 "의심 중 모든 작업 막힘" 불변식.
- **돌연변이 확인**: main 다섯 가지(ps 실패 시 PID 버림·판정 순서·비목록을 빈 기록으로·옛 호스트처럼 구조 오류를 빈 기록으로·의심 신호 없음·알던 PID 잊음)와 엔진(의심 무시) 하나를 각각 되돌리면 해당 회귀 시험과 속성 시험이 실패한다. 처음 B2 속성 시험은 난수 상관으로 `{}` 기록을 한 번도 고르지 않아 '비목록=빈 기록'을 놓쳤고, 시드마다 기록 종류를 차례로 돌리게 고쳐 잡았다.
- **검증**: `pnpm build`, `npm test` 1060/1060, `cargo test --workspace` core 272·protocol 75·sidecar 992·통합 16 실패 0, `git diff --check`, `m5:check:history`.
- **CI 1차**(714d0659): Windows에서 새 시험 `B2 (3)`이 폴더를 `/bin/mkdir`로 만들어 실패(시험 코드 결함, 제품 아님) → `mkdirSync`로 고침.
- **CI**(0fb288e5): 8개 모두 통과. 첫 실행에서 macOS `packaged renderer … (dark)`의 화면 대비 검사가 설정 > 에이전트의 '로그인 취소' 버튼 한 곳(배경 `#e6a18a`, 1.83:1)에서 실패했다. 이번 변경은 화면을 건드리지 않았고 같은 화면 코드의 714d0659에서는 통과해 전환 중 순간을 잡은 불안정 실패로 보고 실패 작업만 다시 돌려 통과했다(원인 미확인, 다시 나오면 조사).
- **다음 할 일**: Codex 재확인((4) 해석 포함), 머지 판단.

### 2026-12-01 · by Claude Opus 5.5 (claude-opus-5-5) — PR #25 재검토(유령 예약·기록 누락 시 보호 해제) 반영 (`orca/ade-stab-a-engine`)
재검토 `~/Documents/elsecrew-ade-stab-2026-11-27/REVIEW-pr25-2.md`(대상 7cc2f1d0). 11-28 WIP(ea2a40c7, 절전으로 끊김)를 이어 마무리하고 한 커밋으로 정리했다. `feature/ade`(be947418)는 이미 조상이라 충돌 없음. 현행 설명은 architecture "빌드 쓰기 예약의 재시작".

- **B1 유령 예약**: 예약 상태를 엔진 한 곳에서 수렴시킨다. main은 응답 받은 예약만 `holds`, 응답 대기 중은 `pending`으로 보내고(`preview.buildHolds {holds, pending, leftoversSettled}`), 엔진은 `pending` 중 이미 가진 것만 남긴다. 다른 작업의 이름은 오류 대신 `busy`, 해제는 `{holdId, chatId}`로 작업에 묶었다(남의 것은 `released:false`, 확정 답이라 재시도 없음).
- **B2 기록 누락 시 보호 해제**: 빌드 프로그램을 띄우기 전에 `running.json`에 `starting` 기록(못 쓰면 안 띄움). 기록 없음·읽기 실패·`starting`·`ps` 목록 실패·개별 조회 실패(종료 코드 1+빈 출력만 '없음', `mayBeSameProcessAlive`)는 모두 미확인. 읽지 못한 기록은 덮어쓰지 않고 볼 때마다 다시 읽는다(재확인 타이머와 빌드 시작 모두 — 이번에 시작 경로도 추가). 사람의 확인(빌드 막대 안내 → main 자체 대화상자)은 알 수 없던 것만 지우고 기록된 프로세스는 다시 살핀다(이번에 '모두 지움'에서 좁힘). 삭제(`deleteChat`·`deleteProject`)는 보류가 닿으면 거절, 삭제 마무리는 보류가 있으면 대기.
- **이번에 찾은 결함**: 기록을 읽지 못했을 때 `recoverLeftovers`가 엔진에 알리지 않고 돌아가, main이 차단 상태·10초 재확인·화면 안내를 놓쳤다. 항상 알리게 고쳤다(시험이 찾음).
- **속성 시험으로 증명**: sidecar `build_holds_converge_whatever_order_reserves_refusals_releases_syncs_and_restarts_come`(6 시드×28걸음), Node `PR #25 re-review B1 (property): …`(실제 `PreviewBuildManagerV1` + 순서대로 처리·답을 시험이 풀어 주는·멈추면 일부 처리 후 답 유실인 엔진 모형, 20 시드×60걸음). 불변식은 매 걸음 ① 실행 중 빌드의 작업은 보류됨 ② 엔진 보류 ⊆ main이 아는 보류(보유·대기·해제 중), 끝에 ③ 조용해지면 엔진 보류 = 실행 중 빌드, 다 끝나면 비어 있음. **돌연변이 확인**: 엔진이 `pending`을 무조건 만들게 바꾸면 Rust가 시드 1·2걸음에서, main이 대기 예약을 `holds`로 보내게(옛 방식) 바꾸면 Node가 시드 3·40걸음에서 실패했다. 처음 두 속성 시험은 마지막 동기화가 유령을 지워 놓쳤고, ②를 매 걸음 넣어 잡게 했다. 결정적 시험 `a list sent while a reserve awaits its answer never makes the hold the engine refused`, B2 Node 3건, `a_task_a_build_holds_cannot_be_deleted_and_no_files_go_meanwhile`.
- **검증**: `pnpm build`, `npm test` 1055/1055, `cargo test --workspace` core 272·protocol 75·sidecar 991·통합 16 실패 0(sidecar 937초), `m5:check:history` missing 0, `git diff --check`.
- **CI**(0722f2d7): macOS·Windows·website·GitGuardian, sidecar 4묶음(chat·rest·storage-a·storage-b) 모두 통과, PR #25 CLEAN·MERGEABLE.
- **남은 한계**: `ps` 자체가 계속 실패하는 컴퓨터에서는 기록된 프로세스를 끝내 확인하지 못해 사람의 확인으로도 풀리지 않는다(드묾, 추정). 1초 안에 생겼다 그룹을 떠난 자손을 못 찾는 기존 한계는 그대로.
- **다음 할 일**: PR #25 CI 통과 확인 뒤 Codex 재확인·머지 판단. 머지 뒤 후속(원장 쓰기 증분화, Codex `failed at initialize` 원인)은 따로.
