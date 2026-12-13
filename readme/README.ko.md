<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · **한국어** · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

노트북에서 코드를 편집하세요. 다른 컴퓨터가 프로젝트 사본을 보관하고 코드 조회에 응답하며 테스트를 실행합니다. Go 테스트가 실패하면 함수 정의로 이동해 한 줄을 고쳐 봅니다.

<a id="install"></a>
## 설치

클라이언트와 게이트웨이 모두 GNU/Linux x86-64 및 ARM64(glibc 2.35+), Apple Silicon 기반 macOS용 [바이너리](https://github.com/alex09x/prod-code/releases/latest)를 제공합니다. 빌드 머신에 Go 1.22+와 호환되는 `gopls`를 설치하세요. 노트북에는 Git이 필요합니다.

신뢰할 수 있는 사설 네트워크를 사용하세요. 클라이언트는 소스 코드를 올리고 게이트웨이 사용자 권한으로 명령을 실행할 수 있습니다. 신뢰하는 클라이언트에만 TCP 9400 포트를 허용하세요. 두 컴퓨터 모두에서 `192.0.2.10`을 빌드 머신의 사설 IP로 바꾸세요.

두 컴퓨터에서 스크립트를 내려받고 내용을 확인한 뒤 실행하세요. 릴리스의 SHA-256을 검증하고 `~/.local/bin`에 설치합니다.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### 빌드 머신 · 게이트웨이를 계속 실행하세요

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### 노트북 · 이 터미널을 열어 두세요

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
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

## 편집기와 에이전트

MCP를 사용하려면 프로젝트 디렉터리에서 `PROD_CODE_REMOTE`를 설정하고 stdio로 `prod-code mcp`를 실행하세요. `{"symbol":"Double"}` 인수로 `code_definition`을 호출하세요. 게이트웨이에는 언어별 도구가 필요합니다. 참조 문서에서 Rust, Go, C/C++, Python, TypeScript, Swift 지원 범위와 설정, 측정값, 제약 사항을 확인하세요.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
