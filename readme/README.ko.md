<!-- translation-source: sha256:4cea71980a327ecff8a0b8af3495770414678d1e521382c79ecb2823f8241cfb -->
[English @ 4cea7198](../README.md)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../assets/ignite-dark.svg">
    <img src="../assets/ignite-light.svg" width="308" alt="prod-code">
  </picture>
</p>
<h1 align="center">Code&nbsp;here. Build&nbsp;there.</h1>
[![Indexed on TensorBlock MCP Index](https://mcp-index.tensorblock.co/v1/servers/github-alex09x-prod-code-4848bdd7/badge.svg)](https://www.tensorblock.co/mcp/servers/github-alex09x-prod-code-4848bdd7)

<p align="center">편집기와 Git 작업 트리는 노트북에 두세요. 다른 컴퓨터가 코드 색인과 빌드, 테스트를 처리합니다.</p>
<p align="center"><a href="#install"><strong>빠른 시작</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ 데모 보기</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">참조 문서</a></p>

[![데모 보기 — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · **한국어** · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## 편집기로 돌아오는 결과

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| 정의로 이동 → `double.go:2:6` | `prod-code def --symbol Double` |
| 테스트 하나 실행 → `got 5` → `PASS` | `prod-code test TestDouble` |
| 패키지 빌드 | `prod-code exec -- go build ./...` |

<a id="install"></a>
## 설치

### 에이전트에게 설치 요청하기

터미널을 사용할 수 있는 에이전트에게 아래 내용을 그대로 붙여 넣으세요. 에이전트가 사용할 컴퓨터를 물어봅니다.

```text
Install prod-code on this computer and the build hosts I choose.
Follow https://github.com/alex09x/prod-code/blob/main/docs/agent-setup.md
Ask for my SSH aliases, language, editor and whether I want a trial
or a persistent setup. Show the plan and ask before making changes.
Use existing SSH trust and matching verified releases. Keep gateways
private. Never request secrets in chat or overwrite unrelated settings.
Test each host with a disposable project before using my repositories.
Report the executor, definition and test results, failures and rollback.
```

[에이전트 안내서](../docs/agent-setup.md) · [일반 텍스트](../scripts/packaging/setup-prompt.txt)

### SSH로 호스트 한 대에서 시험하기

다음 명령으로 두 프로그램을 설치하세요 `brew install alex09x/apps/prod-code`. 서비스는 시작되지 않습니다. `build-box` 을 신뢰하는 SSH 별칭으로 바꾸세요. 호스트에는 Go와 gopls가 필요합니다. 노트북에서 다음 명령을 실행하고 터미널을 열어 두세요.

`prod-code setup --ssh build-box --language go`

[호스트 추가 및 로그인 시 시작](../docs/workers.md)

### 두 컴퓨터를 직접 설정하기

[수동 설치](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

클라이언트와 게이트웨이 모두 GNU/Linux x86-64 및 ARM64(glibc 2.35+), Apple Silicon 기반 macOS용 [바이너리](https://github.com/alex09x/prod-code/releases/latest)를 제공합니다. 빌드 머신에 Go 1.22+와 호환되는 `gopls`를 설치하세요. 노트북에는 Git이 필요합니다.

신뢰할 수 있는 두 컴퓨터를 사용하세요. 클라이언트는 코드를 복사하고 게이트웨이 사용자 권한으로 명령을 실행할 수 있습니다. 노트북의 별도 터미널에서 `build-box` 대신 SSH 호스트 이름을 넣고 다음 명령을 실행한 채로 두세요.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

두 컴퓨터에서 스크립트를 내려받고 내용을 확인한 뒤 실행하세요. 릴리스의 SHA-256을 검증하고 `~/.local/bin`에 설치합니다.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### 빌드 머신 · 게이트웨이를 계속 실행하세요

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### 노트북 · 이 터미널을 열어 두세요

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## 노트북에서 테스트 하나 실행하기

```sh
mkdir pc-demo && cd pc-demo
git init -q
printf 'module example.org/demo\n\ngo 1.22\n' > go.mod
printf 'package demo\nfunc Double(n int) int { return n + 2 }\n' > double.go
cat > double_test.go <<'GO'
package demo
import "testing"
func TestDouble(t *testing.T) {
    if got := Double(3); got != 6 { t.Fatalf("got %d", got) }
}
GO
prod-code test TestDouble
```

`got 5`가 표시됩니다. 편집기에서 이 폴더를 열고 같은 환경에서 `prod-code lsp --language go`를 Go 언어 서버로 설정하세요. `Double(3)`에서 정의로 이동하세요. 터미널에서는 다음 명령을 사용합니다.

```sh
prod-code def --symbol Double
```

`double.go`에서 `n + 2`를 `n * 2`로 바꾸고 저장한 뒤 같은 테스트를 다시 실행하세요. 이번에는 통과해야 합니다.

```sh
prod-code test TestDouble
```

## 예제 1회 실행 결과

클라이언트와 게이트웨이를 같은 Linux ARM64 컴퓨터에서 루프백으로 연결했습니다. 각 명령의 실행 시간에는 프로세스 시작 시간이 포함되며 컴퓨터 간 네트워크 지연은 제외됩니다.

| 수정 전 테스트 | 정의 검색 | 수정 후 테스트 |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [재현 방법](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## 편집기와 에이전트

MCP를 사용하려면 프로젝트 디렉터리에서 `PROD_CODE_REMOTE`를 설정하고 stdio로 `prod-code mcp`를 실행하세요. `{"symbol":"Double"}` 인수로 `code_definition`을 호출하세요. 게이트웨이에는 언어별 도구가 필요합니다. 참조 문서에서 Rust, Go, C/C++, Python, TypeScript, Swift 지원 범위와 설정, 측정값, 제약 사항을 확인하세요.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## 인용 방법

보관된 모든 버전을 함께 인용하려면 [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284)를 사용하세요. v0.4.2를 인용하려면 [CITATION.cff](../CITATION.cff)를 참조하거나 아래 BibTeX 항목을 복사하세요.

```bibtex
@software{panasenko_2026_25305077,
  author       = {Panasenko, Alexander},
  title        = {prod-code — Remote Code Intelligence for Fleets of Coding Agents},
  month        = dec,
  year         = 2026,
  publisher    = {Zenodo},
  version      = {0.4.2},
  doi          = {10.5281/zenodo.25305077},
  url          = {https://doi.org/10.5281/zenodo.25305077},
}
```

## 라이선스

[MIT](../LICENSE-MIT) 또는 [Apache 2.0](../LICENSE-APACHE) 중 하나를 선택하여 prod-code를 사용할 수 있습니다.
