<p align="center">
  <img src="icon/strada-brain-icon.png" alt="Strada.Brain 로고" width="200"/>
</p>

<h1 align="center">Strada.Brain</h1>

<p align="center">
  <strong>Unity 6 / Strada.Core 프로젝트를 위한 AI 기반 개발 에이전트</strong><br/>
  <em>Unity 6 (&ge; 6000.0.0f1) 프로젝트 전용 &mdash; 라이브 Unity 기능(콘솔 읽기, Unity 빌드, 플레이스루 판정)에는 Strada.MCP와 실행 머신의 Unity 에디터가 필요합니다. <a href="README.md#supported-project-matrix">Supported project matrix</a>를 참고하세요. <code>strada doctor</code>가 각 행을 확인하고 빠진 것을 이름으로 알려줍니다.</em><br/>
  웹 대시보드, Telegram, Discord, Slack 또는 터미널에 연결되는 자율 코딩 에이전트 &mdash; 코드베이스를 읽고, 코드를 작성하고, 빌드를 실행하고, 실수로부터 학습하며, 24/7 데몬 루프로 자율 운영됩니다. 멀티 에이전트 오케스트레이션, 작업 위임, 메모리 통합, 승인 게이트가 포함된 배포 하위 시스템, LLM 비전 지원을 포함한 미디어 공유, SOUL.md를 통한 구성 가능한 성격 시스템, control-plane clarification review, 작업 인식 동적 전환이 포함된 지능형 멀티 공급자 라우팅, 신뢰도 기반 합의 검증, OODA 추론 루프를 갖춘 자율 Agent Core, 그리고 Strada.MCP 통합을 탑재했습니다.
</p>

> 번역 참고: 현재 런타임 동작, 환경 변수 기본값, 보안 의미론의 정본은 [README.md](README.md)입니다. 이 파일은 그 문서의 번역본입니다.

<p align="center">
  <img src="https://img.shields.io/badge/TypeScript-5.7-blue?style=flat-square&logo=typescript" alt="TypeScript">
  <img src="https://img.shields.io/badge/Node.js-%3E%3D20-green?style=flat-square&logo=node.js" alt="Node.js">
  <img src="https://img.shields.io/badge/tests-4527%2B-brightgreen?style=flat-square" alt="테스트">
  <img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="라이선스">
</p>

<p align="center">
  <a href="README.md">English</a> |
  <a href="README.tr.md">T&uuml;rk&ccedil;e</a> |
  <a href="README.zh.md">&#20013;&#25991;</a> |
  <a href="README.ja.md">&#26085;&#26412;&#35486;</a> |
  <strong>&#54620;&#44397;&#50612;</strong> |
  <a href="README.de.md">Deutsch</a> |
  <a href="README.es.md">Espa&ntilde;ol</a> |
  <a href="README.fr.md">Fran&ccedil;ais</a>
</p>

---

## 이것은 무엇인가요?

Strada.Brain은 채팅 채널을 통해 대화하는 AI 에이전트입니다. 원하는 것을 설명하면 -- "플레이어 이동을 위한 새로운 ECS 시스템 생성" 또는 "health를 사용하는 모든 컴포넌트 찾기" -- 에이전트가 C# 프로젝트를 읽고, 코드를 작성하고, `dotnet build`를 실행하고, 에러를 자동으로 수정하고, 결과를 전송합니다.

SQLite + HNSW 벡터 기반의 영구 메모리를 갖추고 있으며, 하이브리드 가중 신뢰도 점수를 활용하여 과거 에러로부터 학습하고, 복잡한 목표를 병렬 DAG 실행으로 분해하고, saga 롤백이 포함된 다중 도구 체인을 자동 합성하며, 사전 트리거가 포함된 24/7 데몬으로 운영할 수 있습니다. 채널/세션별 격리가 포함된 멀티 에이전트 오케스트레이션, 계층적 작업 위임, 자동 메모리 통합, 휴먼 인 더 루프 승인 게이트와 서킷 브레이커 보호 기능이 포함된 배포 하위 시스템, 그리고 Magic UI 컴포넌트(shadcn/ui + 21st.dev)로 구동되는 애니메이션 메트릭, 블러 전환, 영구 알림 센터를 갖춘 모던 글래스모피즘 웹 포털을 지원합니다.

이번 릴리스의 새로운 기능: Strada.Brain에 **Agent Core**가 추가되었습니다 -- 환경(파일 변경, git 상태, 빌드 결과)을 관찰하고, 학습된 패턴을 사용하여 우선순위를 추론하며, 사전에 행동을 취하는 자율 OODA 추론 엔진입니다. **멀티 공급자 라우팅** 시스템은 각 작업 유형(계획, 코드 생성, 디버깅, 리뷰)에 최적의 AI 공급자를 동적으로 선택하며, 구성 가능한 프리셋(budget/balanced/performance)을 지원합니다. **신뢰도 기반 합의** 시스템은 에이전트의 신뢰도가 낮을 때 자동으로 다른 공급자에게 의견을 구하여 중요한 작업에서의 오류를 방지합니다. 모든 기능은 정상적으로 저하됩니다 -- 단일 공급자만 있는 경우 시스템은 이전과 동일하게 작동하며 오버헤드는 없습니다.

**이것은 라이브러리나 API가 아닙니다.** 직접 실행하는 독립형 애플리케이션입니다. 채팅 플랫폼에 연결하여 디스크의 Unity 프로젝트를 읽고, 구성한 범위 내에서 자율적으로 작동합니다.

---

## 빠른 시작

### 사전 요구사항

- **Node.js 20.19+** (또는 **22.12+**) — Node.js가 설치되어 있지 않은 경우, 런처가 포터블 복사본의 자동 다운로드를 제안합니다 (Windows 전용, 약 30 MB 일회성 다운로드, `%LOCALAPPDATA%\Strada\node`에 저장). `STRADA_NODE_PATH`로 사용자 지정 바이너리를 지정할 수도 있습니다.
- 최소 하나의 지원되는 AI 공급자 자격 증명(`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY` 등), Claude subscription 토큰(`ANTHROPIC_AUTH_MODE=claude-subscription` + `ANTHROPIC_AUTH_TOKEN`), OpenAI ChatGPT/Codex subscription 세션(`OPENAI_AUTH_MODE=chatgpt-subscription`), 또는 `ollama` 전용 `PROVIDER_CHAIN`
- **Unity 프로젝트** (에이전트에게 전달할 경로). 완전한 Strada 특화 지원을 원하면 Strada.Core 사용을 권장합니다.

### 1. 설치

```bash
# 소스에서 클론 (현재 기준의 정식 설치 경로)
git clone https://github.com/okandemirel/Strada.Brain.git Strada.Brain

# `cd` 없이도 가능: 부모 폴더에서 checkout 을 바로 사용
./Strada.Brain/strada install-command
./Strada.Brain/strada setup

# 더 짧은 명령을 원하면 선택적으로 이동
cd Strada.Brain
```

```powershell
# Windows PowerShell source checkout
git clone https://github.com/okandemirel/Strada.Brain.git Strada.Brain
.\Strada.Brain\strada.ps1 install-command
.\Strada.Brain\strada.ps1 setup
```

> **Windows 참고**: PowerShell이 실행 정책 오류로 `.\strada.ps1`을 차단하는 경우, 대신 `strada.cmd`를 사용하세요 (CMD와 PowerShell 모두에서 정책 변경 없이 작동합니다):
> ```
> .\Strada.Brain\strada.cmd install-command
> .\Strada.Brain\strada.cmd setup
> ```
> 또는 로컬 스크립트를 허용하세요: `Set-ExecutionPolicy -ExecutionPolicy RemoteSigned -Scope CurrentUser`
>
> `SyntaxError: Unexpected identifier 'pipefail'` 오류가 표시되면 `node strada`를 실행하여 bash 런처를 JavaScript로 파싱하려고 한 것입니다. 대신 `.\strada.cmd`, `.\strada.ps1` 또는 `node strada.js`를 사용하세요.

모든 `npm` 명령은 `package.json` 이 있는 저장소 루트에서 실행해야 합니다. `ENOENT ... /Strada/package.json` 같은 오류가 보이면 한 단계 위 폴더에 있는 것이므로 먼저 `cd Strada.Brain` 하거나 `cd Strada.Brain && ...` 로 실행하세요.

`./strada` 는 source checkout 의 공식 launcher 입니다. 첫 실행에서 checkout 을 자동으로 준비하므로 일반 setup 에서는 `npm link` 가 더 이상 필요하지 않습니다.

> **Node.js가 없어도 괜찮습니다.** Windows에서 시스템 PATH에 `node`가 없으면 런처(`strada.cmd` / `strada.ps1`)가 포터블 Node.js의 자동 다운로드를 제안합니다. 포터블 런타임은 `%LOCALAPPDATA%\Strada\node`에 저장되며 Strada 전용으로 사용됩니다. 시스템 PATH를 수정하거나 다른 도구에 영향을 주지 않습니다. 프롬프트를 건너뛰고 <https://nodejs.org>에서 직접 Node.js를 설치하거나, `set STRADA_NODE_PATH=C:\path\to\node.exe`로 기존 바이너리를 지정할 수도 있습니다.

`./strada install-command` 를 건너뛰더라도 부모 폴더에서는 `./Strada.Brain/strada ...`, 저장소 루트에서는 `./strada ...` 를 계속 사용할 수 있습니다. 설치 후에는 bare `strada ...` 가 어디서나 동작합니다.

`./strada install-command` 는 셸 프로필도 자동으로 갱신하므로 다음에 여는 터미널에서는 PATH 를 수동으로 고치지 않아도 `strada` 를 바로 찾을 수 있습니다.
Windows 에서는 checkout 안에서 `.\strada.ps1` 를 사용합니다. `install-command` 는 `strada.cmd` 와 `strada.ps1` 를 `%LOCALAPPDATA%\Strada\bin` 에 설치하고 사용자 PATH 를 갱신합니다.

나중에 user-local 명령을 제거하려면 `strada uninstall`(또는 checkout 안에서 `./strada uninstall` / `.\strada.ps1 uninstall`)을 실행하세요. `--purge-config` 를 붙이면 활성 runtime root 아래의 `.env`, `.strada-memory`, 로그 같은 runtime state 도 지우고, source checkout 에서는 `node_modules/`, `dist/`, `web-portal/node_modules`, `web-portal/dist` 같은 생성물도 지웁니다. 지우기 전에 모든 경로를 하나씩 보여 줍니다. source checkout 에서는 먼저 묻고(`--force` 로 질문을 건너뜀), git 이 추적하는 것(checkout 의 `HEARTBEAT.md` 등), git 자체의 메타데이터, `.env` 가 Strada 기본 위치가 아닌 곳으로 가리키는 폴더는 절대 지우지 않습니다. git 이 무엇을 추적하는지 답하지 못하면(git 미설치, Xcode 라이선스 미동의, git 이 저장소를 신뢰하지 않음) 아무것도 지우지 않고 git 이 알려 준 이유를 출력한 뒤 0 이 아닌 종료 코드로 끝납니다. 아무것도 지우지 않았을 때는 checkout 자체의 launcher 로 다시 실행하는 명령을 보여 줍니다. 그 시점에는 bare `strada` 명령이 이미 제거되어 있기 때문입니다. 저장소 checkout 자체는 자동으로 삭제되지 않습니다.

`strada-brain` 패키지는 아직 public npm registry 에 배포되지 않았습니다. 그래서 `npm install -g strada-brain` 은 현재 `E404` 를 반환합니다. npm 배포가 생기기 전까지는 위의 source checkout 흐름을 사용해야 합니다.

Strada가 패키지된 npm/tarball 릴리스로 설치되면 런타임 설정은 현재 작업 디렉터리가 아니라 기본적으로 `~/.strada`(macOS/Linux) 또는 `%LOCALAPPDATA%\Strada`(Windows) 에 저장됩니다. 다른 app home 이 필요하면 `STRADA_HOME=/custom/path` 로 덮어쓸 수 있습니다.

### 2. 설정

```bash
# 인터랙티브 설정 마법사 (터미널 또는 웹 브라우저)
./strada setup

# 선택 단계를 건너뛰고 원하는 setup 표면으로 바로 이동
./strada setup --web
./strada setup --terminal
```

```powershell
# Windows PowerShell source checkout
.\strada.ps1 setup
.\strada.ps1 setup --web
.\strada.ps1 setup --terminal
```

`./strada setup --web` 이 전체 웹 포털을 빌드할 수 없는 오래된 Node 버전을 감지하더라도 Strada는 웹을 1순위로 유지합니다. `nvm` 이 있으면 승인 후 호환 Node 버전을 설치하고 곧바로 웹 setup 으로 다시 들어가며, 그 안내형 업그레이드는 임시로 깨끗한 HOME 안에서 실행되어 호환되지 않는 npm `prefix` / `globalconfig` 설정이 `nvm` 을 막지 않게 합니다. 그렇지 않으면 Node 다운로드/업그레이드 흐름으로 안내합니다. 업그레이드를 거부하면 Strada 는 대신 터미널 setup 으로 계속할지 여부를 명시적으로 묻습니다.
Windows 에서는 같은 흐름이 `nvm-windows` 를 먼저, 그 다음 `winget` 을, 마지막으로 직접 Node 다운로드를 사용합니다. 이때 표시되는 재실행 명령은 `.\strada.ps1 setup --web` 입니다.
Node 22 가 이미 `nvm` 에 설치되어 있으면 Strada 는 다시 내려받지 않고 그 런타임을 재사용합니다. 웹 setup 은 로컬 루트 URL 에서 열리고 메인 앱으로 핸드오프될 때도 같은 URL 을 유지합니다.
첫 브라우저 열기에는 명시적인 setup 플래그도 함께 들어가므로, 오래된 캐시 포털 탭이 남아 있어도 죽은 "Not Found" 페이지 대신 setup 마법사로 돌아갑니다.
첫 웹 handoff 가 재시작 타이밍과 겹치면 Strada 는 그 시작을 자동으로 다시 시도합니다. 설정을 저장한 뒤에는 메인 앱이 준비될 때까지 같은 URL 에서 handoff 화면을 유지하므로 setup 을 다시 실행하지 마세요.

마법사는 Unity 프로젝트 경로, AI 공급자 접근 정보, 기본 채널, 언어를 묻습니다. `./strada setup` 은 이제 기본적으로 **Web Browser** 를 우선하며, 더 빠른 텍스트 흐름을 명시적으로 원할 때만 **Terminal** 을 선택하면 됩니다.
터미널 setup 은 단일 프롬프트에서 쉼표로 구분된 provider 를 허용합니다 (예: `kimi,deepseek`). fallback / 멀티 에이전트 오케스트레이션에 사용하거나, 하나씩 대화형으로 추가할 수도 있습니다. "하나 더 추가하시겠습니까?" 루프는 provider 를 하나만 입력했을 때만 표시됩니다. embedding provider 선택은 별도로 유지됩니다.
OpenAI 를 `chatgpt-subscription` 으로 사용할 때 setup 은 저장 전에 로컬 Codex/ChatGPT 세션을 검증합니다. 만료된 session 은 setup 단계에서 거부되고 `strada doctor` 에서도 보고됩니다.
Claude 를 `claude-subscription` 으로 사용할 때 setup 은 `claude auth login --claudeai` 와 `claude setup-token` 뒤에 생성한 `ANTHROPIC_AUTH_TOKEN` 을 요구하고, Anthropic 이 이 흐름을 Claude Code / Claude.ai 용으로 제한해 문서화한다는 경고를 표시하면서도 저장 전까지 선택한 worker 가 preflight 를 통과하도록 계속 요구합니다.
웹 마법사에서 저장이 끝나면 Strada 는 같은 URL 에서 메인 웹 앱으로 핸드오프하므로 전환 중 새로고침해도 죽은 setup 페이지로 떨어지지 않습니다.
이 첫 핸드오프에서는 Strada 가 onboarding 턴과 초기 autonomy 선택도 첫 채팅 세션에 다시 반영하므로, 시작 대화와 Settings 화면이 마법사에서 고른 상태를 즉시 보여줍니다.
첫 실제 채팅 메시지가 기술 작업이면 Strada 는 이제 먼저 작업을 진행하고, 긴 intake 설문 대신 onboarding 을 최대 한 개의 짧은 후속 질문으로만 남깁니다.
구성된 `UNITY_PROJECT_PATH` 는 Strada 가 코딩 작업을 수행할 때의 권위 있는 프로젝트 범위입니다. 에디터에 다른 Unity 프로젝트가 열려 있어도 Strada 는 시작 시 mismatch 경고만 표시할 수 있을 뿐, setup 에서 선택한 프로젝트 밖으로 조용히 전환하지 않습니다.
새 setup 은 이제 기본적으로 `MULTI_AGENT_ENABLED=true` 와 `TASK_DELEGATION_ENABLED=true` 를 함께 기록합니다. 레거시 단일 에이전트 경로가 필요하면 `MULTI_AGENT_ENABLED=false` 로 설정하세요. `TASK_DELEGATION_ENABLED=true` 여도 multi-agent 가 비활성화면 위임은 초기화되지 않습니다.
RAG 가 켜져 있지만 사용할 수 있는 embedding provider 가 없으면 마법사는 이제 review 단계까지는 진행시켜 주지만, 유효한 embedding provider 를 고르거나 RAG 를 끌 때까지 Save 는 계속 막혀 있습니다.
> **Windows 웹 설정 수정:** 이전 버전에서는 경로 구분자 버그로 인해 Windows에서 웹 설정 페이지가 빈 화면으로 표시되었습니다 (모든 정적 에셋이 경로 탐색 가드에 의해 차단됨). 이 문제는 수정되었습니다 — `.\strada.ps1 setup --web` 및 설정 후 `127.0.0.1:3000`의 웹 포털이 Windows에서 정상적으로 작동합니다. 이전에 Windows에서 터미널 설정으로 전환해야 했다면 이제 웹 설정이 권장됩니다.

첫 setup 이 끝나면 서브커맨드 없는 `./strada` 가 스마트 런처가 됩니다.
- 첫 사용에는 config 가 없으면 setup 을 자동으로 엽니다
- 그 뒤에는 web / CLI / daemon / setup / doctor 를 고를 수 있는 터미널 패널을 보여줍니다
설정이 끝나면 에이전트를 시작하기 전에 readiness 체크를 실행하세요.

```bash
# source checkout 안에서
./strada doctor

# 또는 `./strada install-command` 이후
strada doctor
```

git/source 설치에서는 source launcher 가 이미 동작하면 `strada doctor` 가 비어 있는 `dist/` 를 더 이상 blocking error 로 보지 않습니다. warning 으로만 보여 주고, 패키지된 build artifact 가 필요할 때만 repo root 기준 `npm run bootstrap` 명령을 안내합니다.

또는 `.env`를 수동으로 생성하세요:

```env
# Claude 를 API 키로 사용할 때
ANTHROPIC_API_KEY=sk-ant-...

# 또는 Claude 를 subscription 토큰으로 사용할 때
# 1. claude auth login --claudeai
# 2. claude setup-token
ANTHROPIC_AUTH_MODE=claude-subscription
ANTHROPIC_AUTH_TOKEN=sk-ant-sid01-...

UNITY_PROJECT_PATH=/path/to/your/UnityProject  # Assets/를 포함해야 함
JWT_SECRET=<생성 방법: openssl rand -hex 64>
```

### 3. 실행

```bash
# 스마트 런처: 필요하면 setup 을 열고, 아니면 실행 패널을 보여줍니다
strada

# 저장된 기본 채널을 바로 daemon 모드로 시작
strada --daemon

# 기본 웹 채널로 시작
strada start

# 인터랙티브 CLI 모드 (가장 빠른 테스트 방법)
strada start --channel cli

# 데몬 모드 (24/7 자율 운영, 사전 트리거 포함)
strada start --channel web --daemon

# 다른 채팅 채널
strada start --channel telegram
strada start --channel discord
strada start --channel slack
strada start --channel teams

# 자동 재시작 감시자 포함
strada supervise --channel web
```

```powershell
# Windows PowerShell source launcher
.\strada.ps1
.\strada.ps1 --daemon
.\strada.ps1 start
.\strada.ps1 start --channel cli
.\strada.ps1 start --channel web --daemon
```

### 4. CLI 명령

```bash
./strada                  # source checkout 의 공식 launcher
.\strada.ps1             # Windows PowerShell 용 source launcher
strada.cmd               # Windows 명령 프롬프트용 companion launcher
./strada install-command  # bare `strada` 명령을 사용자용으로 설치
./strada uninstall        # 설치된 bare 명령과 관리되는 PATH/profile 변경 제거
.\strada.ps1 uninstall   # Windows checkout 에서 같은 작업 수행
strada uninstall --purge-config # Strada runtime state 와 checkout 생성물도 제거 (checkout 에서는 먼저 묻고, --force 로 건너뜀, git 이 추적하는 파일은 항상 남김)
strada                    # install-command 이후의 스마트 런처
strada --daemon           # 저장된 기본 채널을 daemon 모드로 시작
strada --web              # 웹 채널을 열거나 새 머신에서 웹 우선 설정을 이어감
strada --terminal         # 터미널 채널을 열거나 새 머신에서 터미널 설정을 강제함
.\strada.ps1 setup --web # PowerShell 에서 웹 마법사를 직접 시작
.\strada.ps1 setup --terminal # PowerShell 에서 터미널 마법사를 직접 시작
.\strada.ps1 doctor      # PowerShell 에서 doctor 실행
./strada setup --web      # 웹 마법사를 바로 열기
./strada setup --terminal # 터미널 마법사를 바로 사용
./strada doctor           # 설치/build/config 준비 상태 확인
./strada start            # 에이전트 시작
./strada supervise        # 자동 재시작 감시자로 실행
./strada update           # 업데이트 확인 및 적용
./strada update --check   # 적용하지 않고 업데이트 확인
./strada version-info     # 버전, 설치 방법, 업데이트 상태 표시
```

### 5. 대화하기

실행 후 구성된 채널을 통해 메시지를 보내세요:

```
> 프로젝트 구조를 분석해줘
> DamageSystem과 HealthComponent가 포함된 "Combat"이라는 새 모듈을 만들어줘
> PositionComponent를 쿼리하는 모든 시스템을 찾아줘
> 빌드를 실행하고 에러를 수정해줘
```

**웹 채널:** 터미널이 필요 없습니다 -- `localhost:3000`에서 웹 대시보드를 통해 상호작용합니다.

### 6. 자동 업데이트

Strada.Brain은 매일 자동으로 업데이트를 확인하고 유휴 상태일 때 적용합니다. source checkout 과 `./strada install-command` 설치는 git 로 업데이트됩니다. git 업데이트가 성공하면 Strada 는 설치된 bare command wrapper 도 다시 써서 `strada` 가 현재 checkout 을 계속 가리키도록 유지합니다. npm 기반 업데이트 명령은 public npm 배포가 있을 때만 적용됩니다.

| 변수 | 기본값 | 설명 |
|------|--------|------|
| `AUTO_UPDATE_ENABLED` | `true` | 자동 업데이트 활성화/비활성화 |
| `AUTO_UPDATE_INTERVAL_HOURS` | `24` | 확인 빈도 (시간) |
| `AUTO_UPDATE_IDLE_TIMEOUT_MIN` | `5` | 업데이트 적용 전 유휴 시간 (분) |
| `AUTO_UPDATE_BUILD_TIMEOUT_MIN` | `15` | 업데이트(및 롤백)의 각 설치/빌드 단계에 허용되는 시간 (분). 초과하면 업데이트가 롤백됩니다 |
| `AUTO_UPDATE_CHANNEL` | `latest` | npm dist-tag: `stable` 또는 `latest` |
| `AUTO_UPDATE_NOTIFY` | `true` | 확인 또는 설치 시 업데이트 알림 전송 |
| `AUTO_UPDATE_AUTO_RESTART` | `true` | 업데이트 후 자동 재시작 (`strada daemon` 필요) |

**업데이트가 실패하거나 대기할 때.** 설치, 빌드 또는 헬스 체크가 실패하면 checkout 은 이전 커밋으로 되돌아갑니다. 단, 업데이트 중에 추적 파일이 변경되었다면 누구의 작업도 지우지 않도록 롤백을 거부하고, checkout 은 실패한 커밋을 그대로 유지합니다. 어느 경우든 실패한 커밋(npm 은 버전)은 `.strada/auto-update-hold.json`(npm 설치는 설정 루트 아래 설치별 디렉터리)에 보류로 기록되어 자동으로 다시 시도되지 않으며, 더 새로운 업데이트도 연속 실패마다 두 배로 늘어나는 대기 시간(확인 주기의 1배, 2배, 4배, 최대 8배)이 지나야 시도합니다. `strada status` 가 보류를 표시하고, `POST /api/update` 는 `held_back` 을 반환하며, `strada update` 는 즉시 다시 시도하고, 업데이트가 성공하면 보류가 해제됩니다. 업데이트 후 데몬은 채팅이 유휴 상태이고 실행 중인 작업이 없을 때만 재시작합니다. 기다리는 동안 30분마다 로그를 남기고, 2시간이 지나면 수동 재시작을 요청하며, 재시작하기 전에는 다음 업데이트를 시작하지 않습니다.

---

## 웹 포털

내장 웹 포털(`http://localhost:3000`)은 4가지 컨텍스트 적응형 모드를 갖춘 완전한 AI 워크스페이스를 제공합니다:

| 모드 | 단축키 | 설명 |
|------|--------|------|
| **채팅** | `Alt+1` | 파일 첨부, 음성 입력, 마크다운 렌더링을 지원하는 대화형 인터페이스 |
| **모니터** | `Alt+2` | 목표 분해, 작업 상태, 리뷰 파이프라인, 개입 제어의 실시간 DAG 시각화 |
| **캔버스** | `Alt+3` | tldraw를 활용한 비주얼 워크스페이스 — 에이전트 출력에서 자동 생성되는 9개의 커스텀 셰이프(CodeBlock, UMLClass, APIEndpoint, DataFlow 등) |
| **코드** | `Alt+4` | Monaco 에디터(멀티탭, 구문 강조), 파일 트리 탐색기, 터미널 출력을 갖춘 IDE 스타일 뷰 |

**자동 전환:** 포털은 에이전트 활동에 따라 자동으로 모드를 전환합니다 — 목표 실행 시 모니터가 열리고, 파일 쓰기 시 코드가 열리고, 시각적 출력 시 캔버스가 열립니다. 사용자는 수동 모드 선택으로 재정의할 수 있으며, 채팅 메시지를 보내면 재정의가 초기화됩니다.

**키보드 단축키:** `Alt+1-4` 모드 전환, `Cmd/Ctrl+B` 사이드바 토글, `Cmd/Ctrl+\` 보조 패널 토글, `Cmd/Ctrl+?` 단축키 도움말.

**기술 스택:** React 19, Vite, Tailwind CSS v4, shadcn/ui, Zustand, TanStack Query, Radix UI, ReactFlow, tldraw, Monaco Editor.

### Shadcn/UI + 21st.dev를 활용한 모던 UI

웹 포털은 shadcn/ui와 [21st.dev](https://21st.dev) 및 [Magic UI](https://magicui.design)의 커뮤니티 컴포넌트로 구동되는 프리미엄 글래스모피즘 디자인을 특징으로 합니다:

- **글래스모피즘 테마**: 모든 패널에 걸친 `backdrop-blur`, 반투명 서피스, 글로우 효과, 마이크로 인터랙션
- **Magic UI 컴포넌트**: NumberTicker (애니메이션 메트릭), BlurFade (페이지 전환), BorderBeam (활성 카드), TypingAnimation ("생각 중..." 인디케이터), SparklesText (브랜드 스파클), ShimmerButton (전송 시머), CoolMode (색종이 이스터에그)
- **Sonner 알림**: 자동 닫기, 심각도 색상, 실행 취소 액션 + 영구 알림 센터 시트가 포함된 토스트 시스템
- **접을 수 있는 관리자 네비**: 경로 인식 자동 확장으로 사이드바에서 접근 가능한 11개의 관리자 페이지
- **공유 기본 컴포넌트**: PageSkeleton, PageError, CopyButton, Sparkline, StatusDot, Badge, Sheet, ScrollArea, Input, Table

---

## 스킬 에코시스템

스킬은 Strada.Brain에 추가, 공유, 확장할 수 있는 선택적 기능 패키지입니다. 각 스킬은 `SKILL.md` 매니페스트와 선택적 환경 설정을 포함하는 디렉터리입니다.

### 스킬 설치

```bash
# 공개 git 저장소에서 설치
strada skill install https://github.com/okandemirel/strada-skill-example

# 설치된 스킬 및 상태 나열
strada skill list

# 모든 관리형 스킬 업데이트
strada skill update

# 공개 레지스트리 검색
strada skill search <쿼리>

# 설치된 스킬 상세 정보 표시
strada skill info <이름>

# 스킬 활성화 또는 비활성화
strada skill enable <이름>
strada skill disable <이름>

# 스킬 제거
strada skill remove <이름>
```

### 스킬 만들기

스킬은 최소한 YAML 프론트매터가 있는 `SKILL.md` 파일을 포함하는 디렉터리입니다:

```markdown
---
name: my-skill
version: 1.0.0
description: A short description of what this skill does
author: your-name
requires:
  bins:
    - some-cli-tool        # must exist in PATH
  env:
    - MY_API_KEY           # must be set
  skills:
    - another-skill        # dependency on another skill
capabilities:
  - code-generation
  - analysis
---

The body of SKILL.md is the system prompt or documentation injected into
the agent when this skill is active.
```

### 3단계 로딩

스킬은 우선순위 순서로 세 위치에서 검색됩니다:

| 단계 | 위치 | 목적 |
|------|------|------|
| **workspace** | 프로젝트 루트의 `.strada/skills/` | 프로젝트별 스킬, 최우선순위 |
| **managed** | `~/.strada/skills/` | `strada skill install`로 사용자 설치 |
| **bundled** | Strada.Brain 체크아웃 내 `src/skills/bundled/` | 애플리케이션과 함께 제공, 항상 사용 가능 |

상위 우선순위 단계의 스킬이 하위 단계의 동일한 이름 스킬을 덮어씁니다. `requires` 조건이 충족되지 않은 스킬은 `gated` 상태가 되어 전제 조건이 충족될 때까지 활성 도구 표면에서 제외됩니다.

### 레지스트리

공개 스킬 레지스트리는 커뮤니티 관리 스킬의 JSON 인덱스입니다 (현재 11개 이상). `strada skill search`로 탐색할 수 있습니다. 각 항목에는 git 저장소, 설명, 태그, 버전, 작성자가 나열됩니다. 레지스트리 URL은 `SKILL_REGISTRY_URL`로 구성할 수 있습니다.

### 번들 스킬

다음 스킬은 Strada.Brain과 함께 제공되어 항상 사용 가능합니다:

| 스킬 | 설명 | 요구사항 |
|------|------|---------|
| `hello-world` | 메시지를 에코하는 테스트 스킬 | 없음 |
| `github-utils` | PR 상태, 이슈 목록, 저장소 정보 (`gh` CLI) | `gh` 바이너리 |
| `unity-helpers` | 스크립트 찾기, 씬 나열, 프로젝트 구조 확인 | 없음 |
| `web-search` | URL 가져오기, DuckDuckGo 검색 | 없음 |
| `file-utils` | 단어 수, 줄 수, 중복 찾기, 디렉터리 크기 | 없음 |
| `system-info` | OS 가동시간, CPU/메모리/디스크, 네트워크 인터페이스 | 없음 |
| `json-utils` | JSON 포맷, 쿼리(점 경로), 객체 비교/차이 | 없음 |

### 커뮤니티 스킬

레지스트리에서 한 번의 명령으로 설치할 수 있습니다:

```bash
strada skill install notion
```

| 스킬 | 설명 | 요구사항 |
|------|------|---------|
| `notion` | 페이지 검색, 콘텐츠 읽기, 페이지 생성 | `NOTION_API_KEY` |
| `google-calendar` | 이벤트 나열, 생성, 오늘 일정 | `GOOGLE_CALENDAR_API_KEY` |
| `spotify` | 현재 재생, 검색, 재생 제어 | `SPOTIFY_CLIENT_ID`, `SPOTIFY_CLIENT_SECRET` |
| `home-assistant` | 엔티티 상태, 토글, 서비스 호출 | `HA_URL`, `HA_TOKEN` |

### 웹 포털 마켓플레이스

웹 포털의 `/admin/skills`에 있는 **마켓플레이스** 탭에서 커뮤니티 레지스트리의 스킬을 탐색, 검색, 원클릭으로 설치할 수 있습니다. 설치된 스킬은 활성화/비활성화 컨트롤이 있는 **설치됨** 탭에 표시됩니다.

---

## 코드베이스 메모리 Vault (Codebase Memory Vault)

**요청마다 파일을 다시 읽지 않습니다.** Codebase Memory Vault는 프로젝트별 영구 코드베이스 메모리 계층으로, **하이브리드 검색(BM25 + 벡터)** + **심볼릭 검색(호출/임포트 그래프 위의 PPR)** 을 결합해 가장 관련 있는 코드 조각만 토큰 예산 안에 담아 에이전트에 전달합니다. Unity 프로젝트와 Strada.Brain 자체 소스(SelfVault) 모두를 이해하며, **토큰 사용량을 극적으로 줄입니다**.

**왜 중요한가요?** 전통적인 방식은 매 요청마다 수백 개 파일을 새로 읽습니다. Vault는 한 번 색인하고, 변경분만 증분 갱신하며(chokidar 800ms debounce + 쓰기 후크 200ms), `xxhash64` 해시로 내용이 같은 파일은 재임베딩조차 하지 않습니다. 결과적으로 대규모 프로젝트에서도 응답이 빠르고 저렴합니다.

**Phase 1 — 하이브리드 검색:**
- 프로젝트별 SQLite: `<project>/.strada/vault/index.db` (better-sqlite3, WAL + FK)
- 테이블: `vault_files`, `vault_chunks`, `vault_chunks_fts` (FTS5/BM25), `vault_embeddings` (HNSW 포인터), `vault_meta`
- **Reciprocal Rank Fusion** (k=60) 으로 BM25와 벡터 결과를 융합
- `packByBudget` 으로 토큰 예산에 맞춰 청크 그리디 패킹
- 3가지 갱신 경로: chokidar watcher, write-hook, 수동 `/vault sync`

**Phase 2 — 심볼 그래프, PPR, SelfVault, Graph UI:**
- TypeScript · C# 용 Tree-sitter WASM 추출기 + 마크다운 wikilink 파서 (`src/vault/symbol-extractor/`)
- 심볼 ID: `<lang>::<relPath>::<qualifiedName>` (예: `csharp::Assets/Scripts/Player.cs::Game.Player.Move`)
- `.strada/vault/graph.canvas` — JSON Canvas 1.0, 콜드 스타트/sync/watcher drain 시 재생성
- **Personalized PageRank** — `focusFiles` 가 주어지면 PPR 로 호출/임포트 그래프 위에서 재순위
- **SelfVault** — Strada.Brain 자신의 `src/`, `web-portal/src/`, `tests/`, `docs/`, `AGENTS.md`, `CLAUDE.md` 를 색인
- 포털 **Graph** 탭: `@xyflow/react` + `@dagrejs/dagre` 기반 인터랙티브 호출 그래프

**빠른 시작:**

```bash
export STRADA_VAULT_ENABLED=true
npm start

/vault init /path/to/unity/project   # Vault 등록 및 초기 색인
/vault sync                           # 수동 전체 재색인
/vault status                         # 파일 · 청크 · 심볼 수 확인
```

**설정 (`config.vault`):**
- `enabled: false` (env: `STRADA_VAULT_ENABLED=true`)
- `writeHookBudgetMs: 200`, `debounceMs: 800`
- `self.enabled: true` — SelfVault 활성 여부

**포털 UI** (`/admin/vaults`): **Files** 탭(트리 + 미리보기), **Search** 탭(하이브리드 쿼리), **Graph** 탭(심볼 그래프 시각화).

**전체 가이드:** [docs/vault.ko.md](docs/vault.ko.md) · [docs/vault.md](docs/vault.md) (영문)

---

## 아키텍처

> **Agent Core v2 (진행 중, 기본적으로 비활성화된 플래그 뒤에 위치):** 아래에 표시된 반응형 `Orchestrator (PAOR Agent Loop)` 는 `src/agent-core/control/` 의 통합 컨트롤 플레인으로 마이그레이션되고 있습니다 — 단일 `RunClock` / `Budget` / `FailureLedger` / 타입이 지정된 `CancelReason` 가 v1 의 흩어진 5개 타임아웃 + 3개 실패 카운터를 대체하며, `AgentRunner` 심(seam, `src/agent-core/runner/`)을 통해 접근됩니다. 이는 v1 의 장애 대응 강화를 보존하는 strangler-fig 재작성입니다; **모든 플래그는 기본적으로 비활성화되어 있으므로, 현재 동작은 v1 과 바이트 단위로 동일합니다.** [`src/agent-core/README.md`](src/agent-core/README.md) 와 [`plans/agent-core-v2/`](plans/agent-core-v2/) 를 참고하세요.

```
+-----------------------------------------------------------------+
|  채팅 채널 + 웹 포털 (4모드, shadcn/ui + Magic UI)               |
|  Web | Telegram | Discord | Slack | CLI | Teams                 |
+------------------------------+----------------------------------+
                               |
                    IChannelAdapter 인터페이스
                               |
+------------------------------v----------------------------------+
|  오케스트레이터 (PAOR 에이전트 루프)                              |
|  계획 -> 행동 -> 관찰 -> 반성 상태 머신                          |
|  본능 검색, 실패 분류, 자동 재계획                                |
+-------+--------------+-------------+-----------+----------------+
        |              |             |           |
+-------v------+ +-----v------+ +---v--------+ +v-----------------+
| AI 공급자    | | 40+ 도구   | | 컨텍스트   | | 학습 시스템      |
| Claude (주요)| | 파일 I/O   | | AgentDB    | | TypedEventBus    |
| OpenAI, Kimi | | Git 작업   | | (SQLite +  | | 하이브리드 가중  |
| DeepSeek,Qwen| | 셸 실행    | |  HNSW)     | | 본능 라이프       |
| MiniMax, Groq| | .NET 빌드  | | RAG 벡터   | |  사이클           |
| Ollama +기타 | | Strada 생성| | 아이덴티티 | | 도구 체인         |
+--------------+ +------+-----+ +---+--------+ +--+---------------+
                        |           |              |
                +-------v-----------v--------------v------+
                |  Goal Decomposer + Supervisor           |
                |  Dispatcher: DAG decomposition, wave-   |
                |  based parallel execution, failure      |
                +---------+------------------+------------+
                          |                  |
          +---------------v------+  +--------v--------------------+
          | Multi-Agent Manager  |  | Task Delegation             |
          | Per-channel sessions |  | TierRouter (4-tier)         |
          | AgentBudgetTracker   |  | DelegationTool + Manager    |
          | AgentRegistry        |  | Max depth 2, budget-aware   |
          +---------------+------+  +--------+--------------------+
                          |                  |
                +---------v------------------v------------+
                |  Memory Decay & Consolidation           |
                |  Exponential decay, idle consolidation   |
                |  HNSW clustering, soft-delete + undo     |
                +-----------------------------------------+
                               |
            +------------------v-------------------+
            |  Daemon (HeartbeatLoop)              |
            |  Cron, file-watch, checklist,        |
            |  webhook, deploy triggers            |
            |  Circuit breakers, budget tracking,  |
            |  trigger deduplication                |
            |  Notification router + digest reports |
            +------------------+-------------------+
                               |
            +------------------v-------------------+
            |  Deployment Subsystem                |
            |  ReadinessChecker, DeployTrigger      |
            |  DeploymentExecutor                   |
            |  Approval gate + circuit breaker      |
            +--------------------------------------+
```

### 에이전트 루프의 작동 방식

1. **메시지 도착** -- 채팅 채널에서 (텍스트, 이미지, 동영상, 오디오 또는 문서)
2. **메모리 검색** -- AgentDB 하이브리드 검색 (70% 시맨틱 HNSW + 30% TF-IDF)으로 가장 관련성 높은 과거 대화 검색
3. **RAG 검색** -- C# 코드베이스 시맨틱 검색 (HNSW 벡터, 상위 6개 결과)
4. **본능 검색** -- 작업과 관련된 학습된 패턴을 사전 검색 (시맨틱 + 키워드 매칭)
5. **아이덴티티 컨텍스트** -- 영구 에이전트 아이덴티티 주입 (UUID, 부팅 횟수, 가동 시간, 크래시 복구 상태)
6. **계획 단계** -- LLM이 학습된 인사이트와 과거 실패를 반영하여 번호가 매겨진 계획 생성
7. **행동 단계** -- LLM이 계획에 따라 도구 호출 실행
8. **관찰** -- 결과 기록; 오류 복구가 실패 분석; 실패 분류기가 오류 분류
9. **반성** -- 3단계마다 (또는 오류 시), LLM이 결정: **계속**, **재계획**, 또는 **완료**
10. **자동 재계획** -- 동일 유형 실패가 3회 이상 연속되면, 실패한 전략을 피하는 새로운 접근 강제
11. **반복** -- 완료까지 최대 50회 반복
12. **학습** -- 도구 결과가 TypedEventBus를 통해 학습 파이프라인으로 흘러가 즉시 패턴 저장
13. **응답 전송** -- 채널을 통해 사용자에게 전송 (지원 시 스트리밍)

---

## 메모리 시스템

활성 메모리 백엔드는 `AgentDBMemory`입니다 -- SQLite와 HNSW 벡터 인덱싱, 그리고 3계층 자동 티어링 아키텍처를 갖추고 있습니다.

**3계층 메모리:**
- **워킹 메모리** -- 활성 세션 컨텍스트, 지속적 사용 후 자동 승격
- **임시 메모리** -- 단기 저장소, 용량 임계값에 도달하면 자동 제거
- **영구 메모리** -- 장기 저장소, 접근 빈도와 중요도에 따라 임시 메모리에서 승격

**작동 방식:**
- 세션 이력이 40개 메시지를 초과하면 이전 메시지가 요약되어 대화 항목으로 저장
- 하이브리드 검색이 70% 시맨틱 유사도 (HNSW 벡터)와 30% TF-IDF 키워드 매칭을 결합
- `strada_analyze_project` 도구가 프로젝트 구조 분석을 캐시하여 즉시 컨텍스트 주입
- 메모리는 `MEMORY_DB_PATH` 디렉터리 (기본값: `.strada-memory/`)에 영구 저장되어 재시작 후에도 유지
- 레거시 FileMemoryManager로부터의 자동 마이그레이션이 첫 시작 시 실행

**폴백:** AgentDB 초기화가 실패하면, 시스템이 자동으로 `FileMemoryManager` (JSON + TF-IDF)로 폴백합니다.

---

## 학습 시스템

학습 시스템은 에이전트의 동작을 관찰하고 이벤트 기반 파이프라인을 통해 에러로부터 학습합니다.

**이벤트 기반 파이프라인:**
- 도구 결과가 `TypedEventBus`를 통해 직렬 `LearningQueue`로 흘러가 즉시 처리
- 타이머 기반 배칭 없음 -- 패턴이 발생하는 즉시 감지 및 저장
- `LearningQueue`는 오류 격리가 포함된 제한 FIFO 사용 (학습 실패가 에이전트를 크래시시키지 않음)

**하이브리드 가중 신뢰도 점수:**
- 신뢰도 = 5가지 요소의 가중 합: 성공률 (0.35), 패턴 강도 (0.25), 최근성 (0.20), 컨텍스트 일치 (0.15), 검증 (0.05)
- 판정 점수 (0.0-1.0)가 신뢰 구간을 위한 알파/베타 증거 카운터를 업데이트
- 알파/베타 파라미터는 불확실성 추정을 위해 유지되지만 주요 신뢰도 계산에는 사용되지 않음

**본능 라이프사이클:**
- **제안됨** (신규) -- 신뢰도 0.7 미만
- **활성** -- 신뢰도 0.7에서 0.9 사이
- **진화** -- 0.9 이상, 영구 승격 후보
- **폐기** -- 0.3 미만, 제거 대상
- **냉각 기간** -- 상태 변경 전 최소 관찰 요구사항을 갖는 7일 기간
- **영구** -- 고정, 더 이상의 신뢰도 업데이트 없음

**능동적 검색:** 각 작업 시작 시 `InstinctRetriever`를 사용하여 본능을 사전 검색합니다. 키워드 유사성과 HNSW 벡터 임베딩으로 관련 학습 패턴을 검색하여 계획 단계 프롬프트에 주입합니다.

**교차 세션 학습:** 본능은 교차 세션 지식 전달을 위해 출처 메타데이터 (소스 세션, 세션 횟수)를 보유합니다.

---

## 목표 분해

복잡한 다단계 요청은 하위 목표의 방향성 비순환 그래프 (DAG)로 자동 분해됩니다.

**GoalDecomposer:**
- 휴리스틱 사전 검사가 간단한 작업에 대한 LLM 호출을 방지 (복잡도 지표에 대한 패턴 매칭)
- LLM이 의존성 간선과 선택적 재귀 깊이 (최대 3레벨)를 포함한 DAG 구조 생성
- Kahn 알고리즘이 비순환 DAG 구조를 검증
- 반응형 재분해: 노드가 실패하면 더 작은 복구 단계로 분할 가능

**목표 실행 (SupervisorDispatcher 경유):**
- 웨이브 기반 병렬 실행이 의존성 순서를 준수
- 세마포어 기반 동시성 제한 (`SUPERVISOR_MAX_PARALLEL_NODES`)
- 실패 예산 (`SUPERVISOR_MAX_FAILURE_BUDGET`)과 구성 가능한 임계값
- 노드별 타임아웃과 fetch 레이어로의 AbortSignal 전파
- ProviderHealthRegistry를 통한 상태 인식 프로바이더 폴백
- `GoalStorage` (SQLite)를 통한 영구 목표 트리 상태로 재시작 후 재개 가능

---

## 도구 체인 합성

에이전트가 다중 도구 체인 패턴을 자동으로 감지하고 재사용 가능한 복합 도구로 합성합니다. V2에서는 DAG 기반 병렬 실행과 복잡한 체인을 위한 saga 롤백이 추가되었습니다.

**파이프라인:**
1. **ChainDetector** -- 트라젝토리 데이터를 분석하여 반복되는 도구 시퀀스 탐색 (예: `file_read` -> `file_edit` -> `dotnet_build`)
2. **ChainSynthesizer** -- LLM을 사용하여 적절한 입출력 매핑과 설명을 갖춘 `CompositeTool` 생성
3. **ChainValidator** -- 합성 후 검증과 런타임 피드백; 가중 신뢰도 점수를 통한 체인 실행 성공 추적
4. **ChainManager** -- 라이프사이클 오케스트레이터: 시작 시 기존 체인 로드, 주기적 감지 실행, 구성 도구가 제거되면 체인 자동 무효화

**V2 향상 기능:**
- **DAG 실행** -- 독립적인 단계는 병렬 실행
- **Saga 롤백** -- 단계 실패 시 이전 단계를 역순으로 되돌림
- **체인 버전 관리** -- 이전 버전은 아카이브됨

**보안:** 복합 도구는 구성 도구 중 가장 제한적인 보안 플래그를 상속합니다.

**신뢰도 연쇄:** 체인 본능은 일반 본능과 동일한 신뢰도 라이프사이클을 따릅니다. 폐기 임계값 아래로 떨어지는 체인은 자동으로 등록 해제됩니다.

---

## 멀티 에이전트 오케스트레이션

여러 에이전트 인스턴스가 채널/세션별 격리로 동시에 실행될 수 있습니다.

**AgentManager:**
- 채널/세션별로 에이전트 인스턴스를 생성하고 관리
- 세션 격리로 서로 다른 채널의 에이전트가 간섭하지 않음
- `MULTI_AGENT_ENABLED`는 기본 활성화입니다. 레거시 단일 에이전트 동작으로 돌아가려면 `false`로 설정합니다

**AgentBudgetTracker:**
- 에이전트별 토큰 및 비용 추적과 구성 가능한 예산 한도
- 모든 에이전트에 걸친 공유 일일/월간 예산 상한
- 예산 소진 시 하드 실패 대신 정상적 저하 (읽기 전용 모드) 트리거

**AgentRegistry:**
- 모든 활성 에이전트 인스턴스의 중앙 레지스트리
- 헬스 체크 및 정상 종료 지원
- 비활성 시 legacy 단일 에이전트 경로와 동일하게 작동

---

## 작업 위임

에이전트가 계층적 라우팅 시스템을 사용하여 하위 작업을 다른 에이전트에 위임할 수 있습니다.

**TierRouter (4단계):**
- **Tier 1** -- 현재 에이전트가 처리하는 간단한 작업 (위임 없음)
- **Tier 2** -- 중간 복잡도, 보조 에이전트에 위임
- **Tier 3** -- 높은 복잡도, 확장된 예산으로 위임
- **Tier 4** -- 전문 에이전트 능력이 필요한 중요 작업

**DelegationManager:**
- 위임 수명 주기 관리: 생성, 추적, 완료, 취소
- 무한 위임 루프를 방지하기 위한 최대 위임 깊이 적용 (기본값: 2)
- 예산 인식: 위임된 작업은 부모의 남은 예산 일부를 상속

**DelegationTool:**
- 에이전트가 작업을 위임하기 위해 호출할 수 있는 도구로 노출
- 위임된 하위 작업의 결과 집계 포함

새 setup 은 `TASK_DELEGATION_ENABLED=true` 를 기본으로 기록하지만, 위임은 `MULTI_AGENT_ENABLED=true` 일 때만 초기화됩니다.

---

## 메모리 감쇠 및 통합

메모리 항목은 지수적 감쇠 모델을 사용하여 시간이 지남에 따라 자연적으로 감쇠되며, 유휴 통합으로 중복을 줄입니다.

**지수적 감쇠:**
- 각 메모리 항목은 시간이 지남에 따라 감소하는 감쇠 점수를 가짐
- 접근 빈도와 중요도가 감쇠 저항을 강화
- 본능은 감쇠에서 면제 (만료되지 않음)

**유휴 통합:**
- 저활동 기간에 통합 엔진이 HNSW 클러스터링을 사용하여 의미적으로 유사한 메모리를 식별
- 관련 메모리가 통합된 요약으로 병합되어 저장 공간을 줄이고 검색 품질을 향상
- 소프트 삭제 및 실행 취소 지원: 통합된 원본 메모리는 통합됨으로 표시 (물리적으로 삭제되지 않음)되며 복원 가능

**통합 엔진:**
- 클러스터 감지를 위한 구성 가능한 유사도 임계값
- 구성 가능한 청크 크기의 배치 처리
- 통합 작업의 전체 감사 추적

---

## 배포 하위 시스템

휴먼 인 더 루프 승인 게이트와 서킷 브레이커 보호 기능이 포함된 옵트인 배포 시스템입니다.

**ReadinessChecker:**
- 배포 전 시스템 준비 상태 검증 (빌드 상태, 테스트 결과, 리소스 가용성)
- 구성 가능한 준비 기준

**DeployTrigger:**
- 데몬의 트리거 시스템과 새로운 트리거 유형으로 통합
- 배포 조건이 충족되면 실행 (예: 모든 테스트 통과, 승인 획득)
- 승인 큐 포함: 배포는 실행 전에 명시적 인간 승인이 필요

**DeploymentExecutor:**
- 롤백 기능이 포함된 순차적 배포 단계 실행
- 환경 변수 새니타이제이션으로 배포 로그에서 자격 증명 유출 방지
- 서킷 브레이커: 연속 배포 실패 시 연쇄 실패를 방지하기 위한 자동 쿨다운 트리거

**보안:** 배포는 기본적으로 비활성이며 구성을 통한 명시적 옵트인이 필요합니다. 모든 배포 작업은 로깅되고 감사 가능합니다.

---

### Agent Core (자율 OODA 루프)

데몬 모드가 활성화되면, Agent Core는 지속적인 관찰-방향설정-결정-행동 루프를 실행합니다:

- **관찰**: 등록된 옵저버 집합에서 환경 상태를 수집합니다. 현재 기본 daemon 배선은 trigger, user-activity, git-state 옵저버를 사용하며 build/test 옵저버는 해당 runtime 신호가 있을 때만 연결됩니다
- **방향설정**: 학습 정보 기반 우선순위 (PriorityScorer와 본능 통합)를 사용하여 관찰 점수 산정
- **결정**: 예산 인식 스로틀링이 포함된 LLM 추론 (30초 최소 간격, 우선순위 임계값, 예산 하한)
- **행동**: 목표 제출, 사용자 알림, 또는 대기 (에이전트가 "할 일 없음"을 결정 가능)

안전성: tickInFlight 가드, 속도 제한, 예산 하한 (10%), DaemonSecurityPolicy 적용.
권한 경계: Agent Core 는 프로액티브한 목표 생성기이자 알림 계층이지, PAOR 실행기의 병렬 대체물이 아닙니다. interactive/background 실행은 계속 orchestrator 의 PAOR 루프, verifier 파이프라인, 공유 loop-recovery 제어를 통과합니다.

### 멀티 공급자 지능형 라우팅

2개 이상의 공급자가 구성된 경우, Strada.Brain은 작업을 최적의 공급자에게 자동 라우팅합니다:

| 작업 유형 | 라우팅 전략 |
|----------|-----------|
| 계획 | 가장 넓은 컨텍스트 윈도우 (Claude > GPT > Gemini) |
| 코드 생성 | 강력한 도구 호출 (Claude > Kimi > OpenAI) |
| 코드 리뷰 | 실행자와 다른 모델 (다양성 편향) |
| 간단한 질문 | 가장 빠른/저렴한 (Groq > Kimi > Ollama) |
| 디버깅 | 강력한 에러 분석 |

**프리셋**: `budget` (비용 최적화), `balanced` (기본값), `performance` (품질 우선)
**PAOR 단계 전환**: 계획 단계와 실행 단계, 반성 단계에서 다른 공급자 사용.
**합의**: 낮은 신뢰도 → 다른 공급자로부터 자동 세컨드 오피니언.

### Strada.MCP 통합

Strada.Brain은 [Strada.MCP](https://github.com/okandemirel/Strada.MCP) (Unity MCP 서버)를 감지하고 런타임 제어, 파일 작업, git, .NET 빌드, 코드 분석, 씬/프리팹 관리를 포함한 사용 가능한 MCP 기능을 에이전트에게 알립니다. 현재 Brain runtime 에서 실제로 실행 가능한 MCP action tool만 worker tool surface에 들어가며, bridge/runtime 제약으로 막힌 MCP 기능은 계속 authoritative docs/resources로 취급됩니다.

---

## 데몬 모드

데몬은 하트비트 기반 트리거 시스템으로 24/7 자율 운영을 제공합니다. 데몬 모드가 활성화되면, **Agent Core OODA 루프**가 데몬 틱 내에서 실행되어 사용자 상호작용 사이에 환경을 관찰하고 사전에 행동을 취합니다. `/autonomous on` 명령은 이제 DaemonSecurityPolicy에 전파되어 작업별 승인 프롬프트 없이 완전한 자율 운영을 가능하게 합니다.

```bash
npm run dev -- daemon --channel web
```

**HeartbeatLoop:**
- 설정 가능한 틱 간격으로 매 사이클마다 등록된 트리거를 평가
- 순차적 트리거 평가로 예산 경합 상태 방지
- 크래시 복구를 위한 실행 상태 영속화

**트리거 유형:**
- **Cron** -- cron 표현식을 사용한 예약 작업
- **파일 감시** -- 설정된 경로의 파일 시스템 변경 모니터링
- **체크리스트** -- 체크리스트 항목이 기한에 도달하면 실행
- **웹훅** -- HTTP POST 엔드포인트가 수신 요청 시 작업 트리거
- **Deploy** -- 배포 조건이 충족되면 실행 (승인 게이트 필수)

**복원력:**
- **서킷 브레이커** -- 트리거별 지수 백오프 쿨다운, 재시작 시에도 유지
- **예산 추적** -- 일일 USD 지출 한도와 경고 임계값 이벤트
- **트리거 중복 제거** -- 콘텐츠 기반 및 쿨다운 기반 억제로 중복 실행 방지
- **중첩 억제** -- 이미 활성 작업이 실행 중인 트리거는 건너뜀

**보안:**
- `DaemonSecurityPolicy`가 데몬 트리거에 의해 호출되는 도구 중 사용자 승인이 필요한 도구를 제어
- 쓰기 작업을 위한 설정 가능한 만료 기간이 있는 `ApprovalQueue`

**보고:**
- `NotificationRouter`가 긴급도 수준 (무음/낮음/중간/높음/심각)에 따라 설정된 채널로 이벤트 라우팅
- 긴급도별 속도 제한 및 조용한 시간 지원 (비긴급 알림 버퍼링)
- `DigestReporter`가 주기적 요약 보고서 생성
- 모든 알림이 SQLite 이력에 기록

---

## 아이덴티티 시스템

에이전트는 세션과 재시작을 걸쳐 영구 아이덴티티를 유지합니다.

**IdentityStateManager** (SQLite 기반):
- 첫 부팅 시 고유 에이전트 UUID 생성
- 부팅 횟수, 누적 가동 시간, 마지막 활동 타임스탬프
- 총 메시지 및 작업 카운터
- 크래시 복구를 위한 정상 종료 감지
- SQLite 쓰기 최소화를 위한 인메모리 카운터 캐시와 주기적 플러시

**크래시 복구:**
- 시작 시 이전 세션이 정상 종료되지 않았으면 `CrashRecoveryContext` 구축
- 다운타임 지속 시간, 중단된 목표 트리, 부팅 횟수 포함
- 시스템 프롬프트에 주입되어 LLM이 자연스럽게 크래시를 인식하고 중단된 작업을 재개 가능

---

## 구성 레퍼런스

모든 구성은 환경 변수를 통해 이루어집니다. 전체 목록은 `.env.example`을 참조하세요.

### 최소 런타임 구성

| 변수 | 설명 |
|------|------|
| `UNITY_PROJECT_PATH` | Unity 프로젝트 루트의 절대 경로 (`Assets/` 포함 필수) |

### AI 공급자

지원되는 호스티드 공급자라면 사용할 수 있습니다. 아래 공급자는 모두 구현되어 있으며, 대부분은 API 키로 활성화됩니다. 대화용으로는 Claude subscription 토큰과 이 머신의 로컬 ChatGPT/Codex 구독 세션도 사용할 수 있습니다.

| 변수 | 공급자 | 기본 모델 |
|------|--------|-----------|
| `ANTHROPIC_API_KEY` | Claude API 키 | `claude-sonnet-4-20250514` |
| `ANTHROPIC_AUTH_MODE` | Claude 인증 모드 | `api-key`(기본값) 또는 `claude-subscription` |
| `ANTHROPIC_AUTH_TOKEN` | Claude subscription bearer 토큰 | `ANTHROPIC_AUTH_MODE=claude-subscription`일 때 `claude setup-token`으로 생성 |
| `OPENAI_API_KEY` | OpenAI | `gpt-4o` |
| `DEEPSEEK_API_KEY` | DeepSeek | `deepseek-chat` |
| `GROQ_API_KEY` | Groq | `llama-3.3-70b-versatile` |
| `QWEN_API_KEY` | Alibaba Qwen | `qwen-plus` |
| `KIMI_API_KEY` | Moonshot Kimi | `moonshot-v1-8k` |
| `MINIMAX_API_KEY` | MiniMax | `MiniMax-M2.7` |
| `MISTRAL_API_KEY` | Mistral AI | `mistral-large-latest` |
| `TOGETHER_API_KEY` | Together AI | `meta-llama/Llama-3-70b-chat-hf` |
| `FIREWORKS_API_KEY` | Fireworks AI | `accounts/fireworks/models/llama-v3p1-70b-instruct` |
| `GEMINI_API_KEY` | Google Gemini | `gemini-pro` |
| `OLLAMA_BASE_URL` | Ollama (로컬) | `llama3` |
| `PROVIDER_CHAIN` | 폴백 순서 | 예: `claude,kimi,deepseek,ollama` |
| `OPENAI_AUTH_MODE` | OpenAI 인증 모드 | `api-key`(기본값) 또는 `chatgpt-subscription` |
| `OPENAI_CHATGPT_AUTH_FILE` | 선택적 Codex 인증 파일 | `OPENAI_AUTH_MODE=chatgpt-subscription`일 때 기본값은 `~/.codex/auth.json` |

**공급자 체인:** `PROVIDER_CHAIN`에 공급자 이름을 쉼표로 구분하여 설정합니다. Strada는 계속 컨트롤 플레인으로 남고, 이 체인을 주 실행 워커, supervisor 라우팅, 폴백 선택에 쓰는 기본 오케스트레이션 풀로 사용합니다. 예: `PROVIDER_CHAIN=kimi,deepseek,claude`는 Kimi를 먼저 사용하고, Kimi가 실패하면 DeepSeek, 그다음 Claude를 사용합니다.
`claude`는 `ANTHROPIC_API_KEY` 또는 `ANTHROPIC_AUTH_MODE=claude-subscription`과 `ANTHROPIC_AUTH_TOKEN` 조합으로 동작할 수 있고, `openai`는 `OPENAI_API_KEY` 또는 로컬 ChatGPT/Codex subscription 세션으로 동작할 수 있습니다.
명확화도 이 컨트롤 플레인의 일부입니다. worker 가 사용자 질문 초안을 제안하더라도, Strada 는 그 초안을 `ask_user` 턴으로 보내기 전에 내부 `clarification-review` 단계를 먼저 수행합니다.
완료 판정도 이제 내부 verifier pipeline 을 거칩니다. build verification, targeted repro / failing-path 확인, log review, Strada conformance, completion review 가 모두 깨끗해야 Strada 가 종료됩니다. `/routing info` 와 dashboard 는 runtime execution traces 와 함께 phase outcomes (`approved`, `continued`, `replanned`, `blocked`) 도 보여줍니다.
Strada 는 이제 각 작업마다 내부 execution journal 과 rollback memory 도 유지합니다. replan 은 마지막 안정 checkpoint 와 소진된 branch 에 더해 project/world anchor 도 다시 참고할 수 있고, hardcoded provider lore 없이 adaptive phase scores 를 routing 에 되돌려 줍니다. 이 score 는 verifier clean rate, rollback pressure, retry count, repeated failure fingerprints, repeated world-context failures, phase-local token cost, provider catalog freshness, shared catalog 기준 official alignment / capability drift 도 함께 반영합니다.
메모리도 이제 역할별로 분리됩니다. user profile state 는 이름/선호/autonomy 를, task execution memory 는 session summaries/open items/rollback state 를 담당하고, project/world memory 는 활성 project root 와 cached AgentDB analysis 에서 explicit prompt layer 로 주입됩니다. task execution memory 는 활성 identity 의 `latest snapshot` 만 유지하고, 정확한 task run 의 `persisted chronology` 는 여기 두지 않습니다. 이 project/world layer 는 recovery memory 와 adaptive routing 도 함께 지원하고, semantic retrieval 은 live 관련 memory 를 계속 별도로 더합니다.
cross-session `execution replay` 역시 이제 같은 경로를 사용합니다. Strada 는 project/world-aware recovery summaries 를 learning trajectories 에 기록하고, 비슷한 작업을 다시 시도하기 전에 가장 관련 있는 과거 success/failure branches 를 `Execution Replay` context layer 로 prompt 에 다시 주입합니다.
Replay correlation 도 이제 chat-scoped `taskRunId` 와 함께 persist 되므로, 같은 chat 안에서 동시에 도는 task 들이 phase telemetry 나 recovery history 를 서로 섞지 않습니다. 정확한 task run 의 `persisted chronology` 는 같은 `taskRunId` 로 찾는 learning trajectories / replay contexts 쪽에 남습니다.
같은 learning path 는 이제 runtime self-improvement artifacts 도 materialize 합니다. 반복되는 high-confidence pattern 은 먼저 `skill`, `workflow`, `knowledge_patch` 형태의 `shadow` state 로 기록되고, verifier-backed clean shadow evaluations 를 통과한 경우에만 `active` guidance 로 승격됩니다. `/routing info` 와 dashboard 는 현재 프로젝트 기준 identity-scoped telemetry 로 state, sample 수, clean/retry/failure 분포를 보여 줍니다.
이 replay context 는 이제 phase/provider telemetry 도 함께 persist 하므로, adaptive routing 이 similar task 에서 성공했던 worker 를 in-memory runtime history 만이 아니라 persisted trajectory 기준으로도 재사용할 수 있습니다.

**중요:** `OPENAI_AUTH_MODE=chatgpt-subscription`은 Strada 내부의 OpenAI 대화 턴에만 적용됩니다. OpenAI API나 임베딩 쿼터를 제공하지 않습니다. `EMBEDDING_PROVIDER=openai`를 사용하려면 여전히 `OPENAI_API_KEY`가 필요합니다.
`ANTHROPIC_AUTH_MODE=claude-subscription`은 로컬 Claude 로그인(`claude auth login --claudeai` 후 `claude setup-token`)에서 생성한 bearer 토큰을 사용합니다. Anthropic 은 claude.ai subscription auth 를 Claude Code 와 Claude.ai 로 제한된 흐름으로 문서화하므로, 이 모드는 사용자 책임의 고급 옵션으로 제공됩니다.
Strada는 명백한 다음 단계를 사용자에게 다시 넘기지 않습니다. 어떤 제공자가 불완전한 분석을 반환하거나, 다음에 무엇을 해야 하는지 사용자에게 묻거나, 충분한 근거 없이 넓은 완료 주장을 하면 Strada가 루프를 다시 열고 추가 점검/리뷰를 수행한 뒤, 결과가 검증되었거나 실제 외부 블로커만 남았을 때만 사용자에게 응답합니다.

### 채팅 채널

**Web:**
| 변수 | 설명 |
|------|------|
| `WEB_CHANNEL_PORT` | 웹 대시보드 포트 (기본값: `3000`) |

**Telegram:**
| 변수 | 설명 |
|------|------|
| `TELEGRAM_BOT_TOKEN` | @BotFather에서 발급받은 토큰 |
| `ALLOWED_TELEGRAM_USER_IDS` | 쉼표로 구분된 Telegram 사용자 ID (필수, 비어 있으면 전체 거부) |

**Discord:**
| 변수 | 설명 |
|------|------|
| `DISCORD_BOT_TOKEN` | Discord 봇 토큰 |
| `DISCORD_GUILD_ID` | Discord 길드 ID |
| `ALLOWED_DISCORD_USER_IDS` | 쉼표로 구분된 사용자 ID (비어 있으면 전체 거부) |
| `ALLOWED_DISCORD_ROLE_IDS` | 역할 기반 접근을 위한 쉼표로 구분된 역할 ID |

**Slack:**
| 변수 | 설명 |
|------|------|
| `SLACK_BOT_TOKEN` | `xoxb-...` 봇 토큰 |
| `SLACK_APP_TOKEN` | `xapp-...` 앱 레벨 토큰 (소켓 모드용) |
| `SLACK_SIGNING_SECRET` | Slack 앱의 서명 시크릿 |
| `ALLOWED_SLACK_USER_IDS` | 쉼표로 구분된 사용자 ID (**비어 있으면 모든 사용자에게 개방**) |
| `ALLOWED_SLACK_WORKSPACES` | 쉼표로 구분된 워크스페이스 ID (**비어 있으면 모든 워크스페이스에 개방**) |

**Teams:**
| 변수 | 설명 |
|------|------|
| `TEAMS_APP_ID` | Microsoft Teams 앱 ID |
| `TEAMS_APP_PASSWORD` | Microsoft Teams 앱 비밀번호 |
| `TEAMS_ALLOWED_USER_IDS` | 봇에 메시지를 보낼 수 있는 쉼표로 구분된 Teams 사용자 ID |
| `TEAMS_ALLOW_OPEN_ACCESS` | `true`로 설정하면 사용자 허용 목록 없이 수신 Teams 트래픽 허용 |

### 기능

| 변수 | 기본값 | 설명 |
|------|--------|------|
| `RAG_ENABLED` | `true` | C# 프로젝트에 대한 시맨틱 코드 검색 활성화 |
| `EMBEDDING_PROVIDER` | `auto` | 임베딩 공급자: `auto`, `openai`, `gemini`, `mistral`, `together`, `fireworks`, `qwen`, `ollama` |
| `EMBEDDING_DIMENSIONS` | (공급자 기본값) | 출력 벡터 차원 수 (Matryoshka: Gemini/OpenAI는 128-3072) |
| `MEMORY_ENABLED` | `true` | 영구 대화 메모리 활성화 |
| `MEMORY_DB_PATH` | `.strada-memory` | 메모리 데이터베이스 파일 디렉터리 |
| `WEB_CHANNEL_PORT` | `3000` | 웹 대시보드 포트 |
| `DASHBOARD_ENABLED` | `false` | HTTP 모니터링 대시보드 활성화 |
| `DASHBOARD_PORT` | `3100` | 대시보드 서버 포트 |
| `ENABLE_WEBSOCKET_DASHBOARD` | `false` | WebSocket 실시간 대시보드 활성화 |
| `WEBSOCKET_DASHBOARD_PORT` | `3100` | WebSocket 대시보드 서버 포트 |
| `WEBSOCKET_DASHBOARD_AUTH_TOKEN` | (미설정) | WebSocket 대시보드 인증용 선택적 bearer 토큰; 설정 시 대시보드 API도 보호하며, 미설정 시 embedded same-origin 대시보드가 프로세스 범위 토큰을 자동 bootstrap |
| `WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS` | (미설정) | WebSocket 대시보드에 허용할 쉼표로 구분된 추가 출처 |
| `LLM_STREAM_INITIAL_TIMEOUT_MS` | `600000` | 스트리밍 응답 시작 전 최대 대기 시간 (지연 응답 판단 기준) |
| `LLM_STREAM_STALL_TIMEOUT_MS` | `120000` | 진행 중인 스트리밍 응답에서 청크 간 최대 허용 간격 |
| `ENABLE_PROMETHEUS` | `false` | Prometheus 메트릭 엔드포인트 활성화 (포트 9090) |
| `MULTI_AGENT_ENABLED` | `true` | 멀티 에이전트 오케스트레이션 활성화; 레거시 단일 에이전트 모드는 `false`로 설정 |
| `TASK_MAX_CONCURRENT` | `3` | 별도 대화에서 동시에 실행할 수 있는 최대 백그라운드 작업 수 |
| `TASK_MESSAGE_BURST_WINDOW_MS` | `350` | 빠른 연속 사용자 메시지를 하나의 순서 있는 작업으로 병합하는 시간 창 |
| `TASK_MESSAGE_BURST_MAX_MESSAGES` | `8` | 단일 작업 버스트로 병합할 최대 연속 메시지 수 |
| `TASK_DELEGATION_ENABLED` | `true` | 에이전트 간 작업 위임 활성화; 위임은 `MULTI_AGENT_ENABLED=true` 일 때만 초기화 |
| `AGENT_MAX_DELEGATION_DEPTH` | `2` | 최대 위임 체인 깊이 |
| `AGENT_MAX_CONCURRENT_DELEGATIONS` | `3` | 부모 에이전트당 최대 동시 위임 수 |
| `DELEGATION_VERBOSITY` | `normal` | 위임 로깅 상세도: `quiet`, `normal` 또는 `verbose` |
| `DEPLOY_ENABLED` | `false` | 배포 하위 시스템 활성화 |
| `SOUL_FILE` | `soul.md` | 에이전트 성격 파일 경로 (변경 시 핫 리로드) |
| `SOUL_FILE_WEB` | (미설정) | 웹 채널용 채널별 성격 재정의 |
| `SOUL_FILE_TELEGRAM` | (미설정) | Telegram용 채널별 성격 재정의 |
| `SOUL_FILE_DISCORD` | (미설정) | Discord용 채널별 성격 재정의 |
| `SOUL_FILE_SLACK` | (미설정) | Slack용 채널별 성격 재정의 |
| `READ_ONLY_MODE` | `false` | 모든 쓰기 작업 차단 |
| `LOG_LEVEL` | `info` | `error`, `warn`, `info` 또는 `debug` |

### 라우팅 및 합의

| 변수 | 기본값 | 설명 |
|------|--------|------|
| `ROUTING_PRESET` | `balanced` | 라우팅 프리셋: `budget`, `balanced` 또는 `performance` |
| `ROUTING_PHASE_SWITCHING` | `true` | 공급자 간 PAOR 단계 전환 활성화 |
| `CONSENSUS_MODE` | `auto` | 합의 모드: `auto`, `critical-only`, `always` 또는 `disabled` |
| `CONSENSUS_THRESHOLD` | `0.5` | 합의를 트리거하는 신뢰도 임계값 |
| `CONSENSUS_MAX_PROVIDERS` | `3` | 합의에 참조할 최대 공급자 수 |
| `MODEL_INTELLIGENCE_ENABLED` | `true` | 공유 라이브 모델/공급자 카탈로그 갱신 활성화 |
| `MODEL_INTELLIGENCE_REFRESH_HOURS` | `24` | 모델 메타데이터 및 공식 공급자 소스 스냅샷의 갱신 주기 |
| `MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH` | `src/agents/providers/provider-sources.json` | 동적 공급자 능력과 모델 선택기에 제공되는 공식 공급자 문서/뉴스 URL의 JSON 레지스트리 |
| `STRADA_DAEMON_DAILY_BUDGET` | `1.0` | 데몬 모드의 일일 예산 (USD) |

### 속도 제한

| 변수 | 기본값 | 설명 |
|------|--------|------|
| `RATE_LIMIT_ENABLED` | `false` | 속도 제한 활성화 |
| `RATE_LIMIT_MESSAGES_PER_MINUTE` | `0` | 사용자당 분당 메시지 제한 (0 = 무제한) |
| `RATE_LIMIT_MESSAGES_PER_HOUR` | `0` | 사용자당 시간당 제한 |
| `RATE_LIMIT_TOKENS_PER_DAY` | `500000` | 글로벌 일일 토큰 할당량 (0 = 무제한) |
| `RATE_LIMIT_DAILY_BUDGET_USD` | `5` | 일일 지출 한도 (USD) (0 = 무제한) |
| `RATE_LIMIT_MONTHLY_BUDGET_USD` | `100` | 월간 지출 한도 (USD) (0 = 무제한) |

### 보안

| 변수 | 기본값 | 설명 |
|------|--------|------|
| `JWT_SECRET` | (미설정) | 내부 시스템 인증 및 JWT/세션 흐름을 위한 선택적 시크릿. 기능 활성화 전 `openssl rand -hex 64`로 생성 |
| `REQUIRE_MFA` | `false` | 내부 시스템 인증에 다중 인증 요구 |
| `BROWSER_HEADLESS` | `true` | 브라우저 자동화를 헤드리스로 실행 |
| `BROWSER_MAX_CONCURRENT` | `5` | 최대 동시 브라우저 세션 수 |

---

## 도구

에이전트에는 카테고리별로 정리된 40개 이상의 내장 도구가 있습니다:

### 파일 작업
| 도구 | 설명 |
|------|------|
| `file_read` | 줄 번호 포함 파일 읽기, 오프셋/리밋 페이지네이션 (512KB 제한) |
| `file_write` | 파일 생성 또는 덮어쓰기 (256KB 제한, 디렉터리 자동 생성) |
| `file_edit` | 유일성 검증이 포함된 검색-대체 편집 |
| `file_delete` | 단일 파일 삭제 |
| `file_rename` | 프로젝트 내 파일 이름 변경 또는 이동 |
| `file_delete_directory` | 재귀적 디렉터리 삭제 (안전 한도 50 파일) |

### 검색
| 도구 | 설명 |
|------|------|
| `glob_search` | glob 패턴으로 파일 검색 (최대 50건) |
| `grep_search` | 파일 전체에 걸친 정규식 콘텐츠 검색 (최대 20건) |
| `list_directory` | 파일 크기 포함 디렉터리 목록 |
| `code_search` | RAG를 통한 시맨틱/벡터 검색 -- 자연어 쿼리 |
| `memory_search` | 영구적인 visible 대화 메모리 검색 |

### Strada 코드 생성
| 도구 | 설명 |
|------|------|
| `strada_analyze_project` | C# 프로젝트 전체 스캔 -- 모듈, 시스템, 컴포넌트, 서비스 |
| `strada_create_module` | 완전한 모듈 스캐폴드 생성 (`.asmdef`, 구성, 디렉터리) |
| `strada_create_component` | 필드 정의가 포함된 ECS 컴포넌트 구조체 생성 |
| `strada_create_mediator` | 컴포넌트 바인딩이 포함된 `EntityMediator<TView>` 생성 |
| `strada_create_system` | `SystemBase`/`JobSystemBase`/`BurstSystem` 스캐폴드 생성 |

### Git
| 도구 | 설명 |
|------|------|
| `git_status` | 작업 트리 상태 |
| `git_diff` | 변경 사항 표시 |
| `git_log` | 커밋 이력 |
| `git_commit` | 스테이지 및 커밋 |
| `git_push` | 리모트에 푸시 |
| `git_branch` | 브랜치 목록, 생성 또는 체크아웃 |
| `git_stash` | 스태시 push, pop, list 또는 drop |

### .NET / Unity
| 도구 | 설명 |
|------|------|
| `dotnet_build` | `dotnet build` 실행, MSBuild 에러를 구조화된 출력으로 파싱 |
| `dotnet_test` | `dotnet test` 실행, 통과/실패/스킵 결과 파싱 |

### 에이전트 인터랙션
| 도구 | 설명 |
|------|------|
| `ask_user` | 일반 worker action tool이 아니며, `clarification-review` 가 정말 필요하다고 승인한 경우에만 user-facing 으로 surface 된다 |
| `show_plan` | 일반 worker action tool이 아니며, 사용자가 먼저 계획 검토를 명시적으로 요청한 경우에만 plan-review turn 으로 surface 된다 |
| `switch_personality` | 런타임에 에이전트 성격 전환 (casual/formal/minimal/default) |

### 기타
| 도구 | 설명 |
|------|------|
| `shell_exec` | 셸 명령 실행 (30초 타임아웃, 위험 명령 차단 목록) |
| `code_quality` | 파일별 또는 프로젝트별 코드 품질 분석 |
| `rag_index` | 증분 또는 전체 프로젝트 재인덱싱 트리거 |

---

## 채팅 명령

모든 채팅 채널에서 사용 가능한 슬래시 명령:

| 명령 | 설명 |
|------|------|
| `/daemon` | 데몬 상태 표시 |
| `/daemon start` | 데몬 하트비트 루프 시작 |
| `/daemon stop` | 데몬 하트비트 루프 중지 |
| `/daemon triggers` | 활성 트리거 표시 |
| `/agent` | Agent Core 상태 표시 |
| `/routing` | 라우팅 상태 및 프리셋 표시 |
| `/routing preset <name>` | 라우팅 프리셋 전환 (budget/balanced/performance) |
| `/routing info` | 최근 routing decisions, runtime execution traces, phase outcomes, adaptive phase scores 와 함께 현재 프로젝트 기준 identity-scoped runtime self-improvement telemetry 를 표시한다 (verifier clean rate, rollback pressure, retry count, token-cost telemetry, provider catalog freshness, official alignment / capability drift, artifact promotion telemetry 포함) |

---

## RAG 파이프라인

RAG (검색 증강 생성) 파이프라인은 C# 소스 코드를 인덱싱하여 시맨틱 검색을 가능하게 합니다.

**인덱싱 흐름:**
1. Unity 프로젝트 내 `**/*.cs` 파일 스캔
2. 코드를 구조적으로 청크 분할 -- 파일 헤더, 클래스, 메서드, 생성자
3. 구성된 공급자로 임베딩 생성 -- OpenAI (`text-embedding-3-small`), Gemini (`gemini-embedding-2-preview`, Matryoshka 차원 128-3072), Mistral, Ollama 등. `EMBEDDING_DIMENSIONS`로 출력 크기 제어
4. 빠른 근사 최근접 이웃 검색을 위해 HNSW 인덱스에 벡터 저장
5. 시작 시 백그라운드에서 자동 실행 (논블로킹)

**검색 흐름:**
1. 동일한 공급자로 쿼리를 임베딩
2. HNSW 검색이 `topK * 3` 후보 반환
3. 리랭커 스코어링: 벡터 유사도 (60%) + 키워드 겹침 (25%) + 구조 보너스 (15%)
4. 점수 0.2 이상의 상위 6건이 LLM 컨텍스트에 주입

**참고:** RAG 파이프라인은 현재 C# 파일만 지원합니다. 청커는 C# 전용입니다.

---

## 채널 기능

| 기능 | Web | Telegram | Discord | Slack | CLI |
|------|-----|----------|---------|-------|-----|
| 텍스트 메시징 | 지원 | 지원 | 지원 | 지원 | 지원 |
| 미디어 첨부 | 지원 (base64) | 지원 (사진/문서/동영상/음성) | 지원 (모든 첨부) | 지원 (파일 다운로드) | 미지원 |
| 비전 (이미지→LLM) | 지원 | 지원 | 지원 | 지원 | 미지원 |
| 스트리밍 (인플레이스 편집) | 지원 | 지원 | 지원 | 지원 | 지원 |
| 입력 중 표시기 | 지원 | 지원 | 지원 | 미작동 | 미지원 |
| 확인 대화상자 | 지원 (모달) | 지원 (인라인 키보드) | 지원 (버튼) | 지원 (Block Kit) | 지원 (readline) |
| 스레드 지원 | 미지원 | 미지원 | 지원 | 지원 | 미지원 |
| 속도 제한기 (아웃바운드) | 지원 (세션별) | 미지원 | 지원 (토큰 버킷) | 지원 (4단계 슬라이딩 윈도우) | 미지원 |

(Teams 채널도 지원됩니다. 구성 변수 상세는 위의 채팅 채널 구성 섹션을 참조하세요.)

### 스트리밍

모든 채널에서 인플레이스 편집 스트리밍을 구현합니다. LLM이 생성하는 대로 에이전트의 응답이 점진적으로 표시됩니다. 속도 제한을 피하기 위해 플랫폼별로 업데이트 빈도가 조절됩니다 (Discord: 1회/초, Slack: 2회/초).

### 인증

- **Telegram**: 기본적으로 전체 거부. `ALLOWED_TELEGRAM_USER_IDS` 설정 필수.
- **Discord**: 기본적으로 전체 거부. `ALLOWED_DISCORD_USER_IDS` 또는 `ALLOWED_DISCORD_ROLE_IDS` 설정 필수.
- **Slack**: **기본적으로 전체 개방.** `ALLOWED_SLACK_USER_IDS`가 비어 있으면 모든 Slack 사용자가 봇에 접근 가능. 프로덕션에서는 허용 목록을 설정하세요.
- **Teams**: 기본적으로 전체 거부. `TEAMS_ALLOWED_USER_IDS`를 설정하거나 `TEAMS_ALLOW_OPEN_ACCESS=true`로 설정하세요.

---

## 보안

### 레이어 1: 채널 인증
플랫폼별 허용 목록이 메시지 도착 시 (모든 처리 전에) 확인됩니다.

### 레이어 2: 속도 제한
사용자별 슬라이딩 윈도우 (분/시간) + 글로벌 일일/월간 토큰 및 USD 예산 한도.

### 레이어 3: 경로 가드
모든 파일 작업에서 심볼릭 링크를 해석하고 경로가 프로젝트 루트 내에 있는지 검증합니다. 30개 이상의 민감한 패턴이 차단됩니다 (`.env`, `.git/credentials`, SSH 키, 인증서, `node_modules/`).

### 레이어 4: 미디어 보안
모든 미디어 첨부 파일은 처리 전에 검증됩니다: MIME 허용 목록, 유형별 크기 제한 (이미지 20MB, 동영상 50MB, 오디오 25MB, 문서 10MB), 매직 바이트 검증, 그리고 다운로드 URL에 대한 SSRF 보호.

### 레이어 5: 시크릿 새니타이저
24개의 정규식 패턴이 모든 도구 출력에서 LLM에 도달하기 전에 자격 증명을 감지하고 마스킹합니다. 대상: OpenAI 키, GitHub 토큰, Slack/Discord/Telegram 토큰, AWS 키, JWT, Bearer 인증, PEM 키, 데이터베이스 URL, 일반 시크릿 패턴.

### 레이어 6: 읽기 전용 모드
`READ_ONLY_MODE=true`인 경우, 23개의 쓰기 도구가 에이전트의 도구 목록에서 완전히 제거됩니다 -- LLM은 호출을 시도할 수조차 없습니다.

### 레이어 7: 작업 확인
쓰기 작업 (파일 쓰기, Git 커밋, 셸 실행)은 채널의 인터랙티브 UI (버튼, 인라인 키보드, 텍스트 프롬프트)를 통해 사용자 확인을 요구할 수 있습니다.

### 레이어 8: 도구 출력 새니타이제이션
모든 도구 결과는 8192자로 제한되며, LLM에 피드백하기 전에 API 키 패턴이 제거됩니다.

### 레이어 9: RBAC (내부)
5개의 역할 (superadmin, admin, developer, viewer, service)과 9개의 리소스 유형을 포괄하는 권한 매트릭스. 정책 엔진은 시간 기반, IP 기반, 커스텀 조건을 지원합니다.

### 레이어 10: 데몬 보안
`DaemonSecurityPolicy`가 데몬 트리거 작업에 대해 도구 수준의 승인 요구사항을 적용합니다. 쓰기 도구는 실행 전에 `ApprovalQueue`를 통한 명시적 사용자 승인이 필요합니다.

---

## 대시보드 및 모니터링

### HTTP 대시보드 (`DASHBOARD_ENABLED=true`)
`http://localhost:3100`에서 접근 가능 (localhost 전용). 표시 항목: 가동 시간, 메시지 수, 토큰 사용량, 활성 세션, 도구 사용 현황 테이블, 보안 통계. 3초마다 자동 새로고침.

### 헬스 엔드포인트
- `GET /health` -- 생존 확인 프로브 (`{"status":"ok"}`)
- `GET /ready` -- 심층 준비 상태: 메모리 및 채널 상태 확인. 200 (준비 완료), 207 (저하 상태) 또는 503 (준비 안 됨) 반환

### Prometheus (`ENABLE_PROMETHEUS=true`)
`http://localhost:9090/metrics`에서 메트릭 제공. 메시지, 도구 호출, 토큰의 카운터. 요청 시간, 도구 실행 시간, LLM 레이턴시의 히스토그램. 기본 Node.js 메트릭 (CPU, 힙, GC, 이벤트 루프).

### WebSocket 대시보드 (`ENABLE_WEBSOCKET_DASHBOARD=true`)
매초 실시간 메트릭을 푸시합니다. 인증된 연결, heartbeat 모니터링, 애플리케이션이 등록한 명령/알림 핸들러를 지원합니다. `WEBSOCKET_DASHBOARD_AUTH_TOKEN`이 설정되면 그 bearer token을 사용하고, 설정되지 않으면 same-origin 대시보드가 프로세스 범위 토큰을 자동 bootstrap 합니다.

### 메트릭 시스템
`MetricsStorage` (SQLite)가 작업 완료율, 반복 횟수, 도구 사용, 패턴 재사용을 기록합니다. `MetricsRecorder`가 세션별 메트릭을 캡처합니다. `metrics` CLI 명령으로 이력 메트릭을 표시합니다.

---

## 배포

### Docker

```bash
docker-compose up -d
```

`docker-compose.yml`에는 애플리케이션, 모니터링 스택, nginx 리버스 프록시가 포함되어 있습니다.

nginx는 먼저 만들어 둔 비밀번호를 요구한 뒤에만 포털을 공개합니다(비밀번호 파일이 없으면 시작하지 않으며, 기존 배포는 업그레이드할 때 이 단계가 필요합니다). [배포 가이드](docs/deployment/docker-compose.md#portal-password)를 참고하세요.

### 데몬 모드

```bash
# 24/7 자율 운영, 하트비트 루프와 사전 트리거 포함
node dist/index.js daemon --channel web

# 크래시 시 지수 백오프로 자동 재시작 (1초~60초, 최대 10회)
node dist/index.js daemon --channel telegram
```

### 프로덕션 체크리스트

- [ ] `NODE_ENV=production` 설정
- [ ] `LOG_LEVEL=warn` 또는 `error` 설정
- [ ] `RATE_LIMIT_ENABLED=true`를 예산 한도와 함께 설정
- [ ] 채널 허용 목록 설정 (특히 Slack -- 기본적으로 개방)
- [ ] 안전한 탐색만 원할 경우 `READ_ONLY_MODE=true` 설정
- [ ] 모니터링을 위해 `DASHBOARD_ENABLED=true` 활성화
- [ ] 메트릭 수집을 위해 `ENABLE_PROMETHEUS=true` 활성화
- [ ] 강력한 `JWT_SECRET` 생성
- [ ] 데몬 예산 한도 설정 (`RATE_LIMIT_DAILY_BUDGET_USD`)

---

## 테스트

```bash
npm test                         # 기본 전체 스위트 (안정성을 위한 배치 실행)
npm run test:watch               # 워치 모드
npm test -- --coverage           # 커버리지 포함
npm test -- src/agents/tools/file-read.test.ts  # 단일 파일 / 대상 실행
npm test -- src/dashboard/prometheus.test.ts    # 기본 러너로 대상 스위트 실행
LOCAL_SERVER_TESTS=1 npm test -- src/dashboard/prometheus.test.ts src/dashboard/websocket-server.test.ts
npm run sync:check -- --core-path /path/to/Strada.Core  # Strada.Core API 드리프트 검증
npm run test:file-build-flow     # opt-in 로컬 .NET 통합 플로우
npm run test:unity-fixture       # opt-in 로컬 Unity fixture 컴파일/테스트 플로우
npm run test:hnsw-perf           # opt-in HNSW 벤치마크 / 재현율 스위트
npm run test:portal              # 웹 포털 스모크 테스트
npm run typecheck                # TypeScript 타입 체크
npm run lint                     # ESLint
```

메모:
- `npm test` 는 이전 전체 스위트 OOM 경로를 피하기 위해 배치형 Vitest 러너와 `fork` 워커를 사용합니다.
- 실제 소켓 바인딩이 필요한 dashboard 테스트는 기본적으로 skip 됩니다. 실제 로컬 검증에는 `LOCAL_SERVER_TESTS=1` 을 사용하세요.
- `sync:check` 는 Strada.Brain 의 Strada.Core 지식을 실제 checkout 과 대조하며, CI 는 `--max-drift-score 0` 으로 이를 강제합니다.
- `test:file-build-flow`, `test:unity-fixture`, `test:hnsw-perf` 는 로컬 빌드 도구, 라이선스가 있는 Unity 에디터, 또는 무거운 벤치마크 부하가 필요하므로 의도적으로 opt-in 입니다.
- `test:unity-fixture` 는 생성된 코드가 맞아도 로컬 Unity batchmode / 라이선스 환경이 불안정하면 실패할 수 있습니다.

---

## 프로젝트 구조

```
src/
  index.ts              # CLI 진입점 (Commander.js)
  core/
    bootstrap.ts              # 전체 초기화 시퀀스 -- 헬퍼 모듈로 위임
    bootstrap-channels.ts     # 채널 초기화 로직
    bootstrap-memory.ts       # 메모리 하위 시스템 초기화
    bootstrap-providers.ts    # LLM 공급자 초기화
    bootstrap-wiring.ts       # 서비스 배선 및 의존성 주입
    bootstrap-stages.ts       # bootstrap-stages/ 디렉터리의 재내보내기
    bootstrap-stages/
      bootstrap-stages-types.ts # bootstrap 단계 공유 타입
      stage-agents.ts           # 에이전트 하위 시스템 초기화 단계
      stage-daemon.ts           # 데몬 하위 시스템 초기화 단계
      stage-finalization.ts     # 최종 시작 검사 및 준비 상태
      stage-goals.ts            # 목표 하위 시스템 초기화 단계
      stage-knowledge.ts        # 지식/RAG 초기화 단계
      stage-providers.ts        # 공급자 초기화 단계
      stage-runtime.ts          # 런타임 서비스 초기화 단계
      index.ts                  # 배럴 재내보내기
    event-bus.ts              # 분리된 이벤트 기반 통신을 위한 TypedEventBus
    tool-registry.ts          # 도구 인스턴스화 및 등록
  agents/
    orchestrator.ts                    # PAOR 에이전트 루프, 세션 관리, 스트리밍
    orchestrator-clarification.ts      # 명확화 흐름 처리
    orchestrator-context-builder.ts    # 대화 컨텍스트 조립
    orchestrator-interaction-policy.ts # 상호작용 정책 적용
    orchestrator-phase-telemetry.ts    # 단계 수준 텔레메트리 및 메트릭
    orchestrator-runtime-utils.ts      # 런타임 헬퍼 유틸리티
    orchestrator-session-persistence.ts # 세션 저장/복원 로직
    orchestrator-supervisor-routing.ts  # 슈퍼바이저 위임 라우팅
    orchestrator-text-utils.ts          # 텍스트 처리 헬퍼
    agent-state.ts      # 단계 상태 머신 (계획/행동/관찰/반성)
    paor-prompts.ts     # 단계 인식 프롬프트 빌더
    instinct-retriever.ts # 사전 학습 패턴 검색
    failure-classifier.ts # 오류 분류 및 자동 재계획 트리거
    autonomy/           # 오류 복구, 작업 계획, 자체 검증
    context/            # 시스템 프롬프트 (Strada.Core 지식 베이스)
    providers/          # Claude, OpenAI, Ollama, DeepSeek, Kimi, Qwen, MiniMax, Groq, + 기타
    tools/              # 40+ 도구 구현 및 컨트롤 플레인 상호작용 턴 (ask_user, show_plan, switch_personality 등)
    soul/               # SOUL.md 성격 로더 (핫 리로드 및 채널별 재정의 포함)
    plugins/            # 외부 플러그인 로더
    multi/
      agent-manager.ts         # 멀티 에이전트 라이프사이클 및 세션 격리
      agent-budget-tracker.ts  # 에이전트별 예산 추적
      agent-registry.ts        # 활성 에이전트의 중앙 레지스트리
      delegation/
        delegation-manager.ts  # 위임 수명 주기 관리
        delegation-tool.ts     # 에이전트용 위임 도구
        tier-router.ts         # 4단계 작업 라우팅
  profiles/             # 성격 프로필 파일: casual.md, formal.md, minimal.md
  channels/
    telegram/           # Grammy 기반 봇
    discord/            # discord.js 봇 (슬래시 명령 포함)
    slack/              # Slack Bolt (소켓 모드) + Block Kit
    teams/              # Bot Framework (CloudAdapter) 채널
    web/                # 로컬 HTTP + WebSocket 웹 채널
    cli/                # Readline REPL
  web-portal/           # React + Vite 채팅 UI (다크/라이트 테마, 파일 업로드, 스트리밍, 대시보드 탭, 사이드 패널)
  memory/
    file-memory-manager.ts   # 레거시 백엔드: JSON + TF-IDF (폴백)
    unified/
      agentdb-memory.ts        # 활성 백엔드: SQLite + HNSW, 3계층 자동 티어링
      agentdb-sqlite.ts        # SQLite 작업 및 쿼리 헬퍼
      agentdb-vector.ts        # HNSW 벡터 인덱스 작업
      agentdb-tiering.ts       # 3계층 자동 티어링 로직
      agentdb-retrieval.ts     # 메모리 검색 및 탐색
      agentdb-time.ts          # 시간 기반 감쇠 및 점수 산정
      agentdb-adapter.ts       # AgentDBMemory용 IMemoryManager 어댑터
      user-profile-store.ts    # 사용자 프로필 영속화
      session-summarizer.ts    # 세션 요약 생성
      task-execution-store.ts  # 작업 실행 이력 저장소
      hnsw-write-mutex.ts      # HNSW 동시 쓰기 보호
      sqlite-pragmas.ts        # SQLite PRAGMA 구성
      migration.ts             # 레거시 FileMemoryManager -> AgentDB 마이그레이션
      consolidation-engine.ts  # HNSW 클러스터링을 활용한 유휴 메모리 통합
      consolidation-types.ts   # 통합 타입 정의 및 인터페이스
    decay/                    # 지수적 메모리 감쇠 시스템
  rag/
    rag-pipeline.ts     # 인덱스 + 검색 + 포맷 오케스트레이션
    chunker.ts          # C# 전용 구조적 청킹
    hnsw/               # HNSW 벡터 스토어 (hnswlib-node)
    embeddings/         # OpenAI 및 Ollama 임베딩 공급자
    reranker.ts         # 가중 리랭킹 (벡터 + 키워드 + 구조)
  learning/
    pipeline/
      learning-pipeline.ts  # 패턴 감지, 본능 생성, 진화 제안
      learning-queue.ts     # 이벤트 기반 학습을 위한 직렬 비동기 프로세서
      embedding-queue.ts    # 제한된 비동기 임베딩 생성
    scoring/
      confidence-scorer.ts  # 하이브리드 가중 신뢰도 (5요소), Elo, Wilson 구간
    matching/
      pattern-matcher.ts    # 키워드 + 시맨틱 패턴 매칭
    hooks/
      error-learning-hooks.ts  # 에러/해결 캡처 후크
    storage/
      learning-storage.ts  # 본능, 트라젝토리, 패턴의 SQLite 저장소
      migrations/          # 스키마 마이그레이션 (교차 세션 출처)
    chains/
      chain-detector.ts    # 반복 도구 시퀀스 감지
      chain-synthesizer.ts # LLM 기반 복합 도구 생성
      composite-tool.ts    # 실행 가능한 복합 도구
      chain-validator.ts   # 합성 후 검증, 런타임 피드백
      chain-manager.ts     # 전체 라이프사이클 오케스트레이터
  skills/
    types.ts                  # SkillManifest, SkillEntry, SkillStatus, RegistryEntry 타입
    skill-loader.ts           # 3단계 스킬 검색 (bundled / managed / workspace)
    skill-gating.ts           # 전제 조건 게이트 검사 (bins, env, config, 스킬 의존성)
    skill-config.ts           # 스킬별 활성화/비활성화 영속화 (skills.json)
    skill-env-injector.ts     # 활성화 시 스킬 환경 변수를 process.env에 주입
    skill-manager.ts          # 고수준 라이프사이클: 로드, 활성화, 비활성화, 설치, 제거
    skill-cli.ts              # `strada skill` 하위 명령 (install, list, update, search, info 등)
    skill-registry-client.ts  # 원격 JSON 레지스트리 인덱스를 가져오고 검색
    frontmatter-parser.ts     # SKILL.md 파일에서 YAML 프론트매터 추출
  goals/
    goal-decomposer.ts  # DAG 기반 목표 분해 (사전 + 반응형)
    goal-executor.ts    # 실패 예산이 포함된 웨이브 기반 병렬 실행
    goal-validator.ts   # Kahn 알고리즘 DAG 순환 감지
    goal-storage.ts     # 목표 트리의 SQLite 영속화
    goal-progress.ts    # 진행 상황 추적 및 보고
    goal-resume.ts      # 재시작 후 중단된 목표 트리 재개
    goal-renderer.ts    # 목표 트리 시각화
  daemon/
    heartbeat-loop.ts   # 핵심 틱-평가-실행 루프
    trigger-registry.ts # 트리거 등록 및 라이프사이클
    daemon-storage.ts   # 데몬 상태의 SQLite 영속화
    daemon-events.ts    # 데몬 서브시스템의 타입 이벤트 정의
    daemon-cli.ts       # 데몬 관리 CLI 명령
    budget/
      budget-tracker.ts # 일일 USD 예산 추적
    resilience/
      circuit-breaker.ts # 지수 백오프가 포함된 트리거별 서킷 브레이커
    security/
      daemon-security-policy.ts  # 데몬의 도구 승인 요구사항
      approval-queue.ts          # 만료가 포함된 승인 요청 대기열
    dedup/
      trigger-deduplicator.ts    # 콘텐츠 + 쿨다운 중복 제거
    triggers/
      cron-trigger.ts        # Cron 표현식 스케줄링
      file-watch-trigger.ts  # 파일 시스템 변경 모니터링
      checklist-trigger.ts   # 기한 체크리스트 항목
      webhook-trigger.ts     # HTTP POST 웹훅 엔드포인트
      deploy-trigger.ts      # 승인 게이트가 포함된 배포 조건 트리거
    deployment/
      deployment-executor.ts # 롤백이 포함된 배포 실행
      readiness-checker.ts   # 배포 전 준비 상태 검증
    reporting/
      notification-router.ts # 긴급도 기반 알림 라우팅
      digest-reporter.ts     # 주기적 요약 다이제스트 생성
      digest-formatter.ts    # 채널용 다이제스트 보고서 포맷
      quiet-hours.ts         # 비긴급 알림 버퍼링
  identity/
    identity-state.ts   # 영구 에이전트 아이덴티티 (UUID, 부팅 횟수, 가동 시간)
    crash-recovery.ts   # 크래시 감지 및 복구 컨텍스트
  tasks/
    task-manager.ts     # 작업 라이프사이클 관리
    task-storage.ts     # SQLite 작업 영속화
    background-executor.ts # 목표 통합이 포함된 백그라운드 작업 실행
    message-router.ts   # 오케스트레이터로의 메시지 라우팅
    command-detector.ts # 슬래시 명령 감지
    command-handler.ts  # 명령 실행
  metrics/
    metrics-storage.ts  # SQLite 메트릭 저장소
    metrics-recorder.ts # 세션별 메트릭 캡처
    metrics-cli.ts      # CLI 메트릭 표시 명령
  utils/
    media-processor.ts  # 미디어 다운로드, 검증 (MIME/크기/매직 바이트), SSRF 보호
  security/             # 인증, RBAC, 경로 가드, 속도 제한기, 시크릿 새니타이저
  intelligence/         # C# 파싱, 프로젝트 분석, 코드 품질
  dashboard/            # HTTP, WebSocket, Prometheus 대시보드
  config/               # Zod 검증 환경 구성
  validation/           # 입력 검증 스키마
```

---

## 기여

개발 환경 설정, 코드 컨벤션, PR 가이드라인은 [CONTRIBUTING.md](CONTRIBUTING.md)를 참조하세요.

나만의 스킬을 만들고 게시하려면 [스킬 작성 가이드](CONTRIBUTING.md#creating-a-skill)를 참조하세요.

AI 코딩 어시스턴트와 함께 이 저장소에서 작업할 때 사용하는 자세한 코딩 컨벤션, 아키텍처 패턴, 에이전트 가이드라인은 [AGENTS.md](AGENTS.md)를 참조하세요.

버전 이력 및 주요 변경 사항은 [CHANGELOG.md](CHANGELOG.md)를 참조하세요.

---

## 라이선스

MIT 라이선스 - 자세한 내용은 [LICENSE](LICENSE)를 참조하세요.
