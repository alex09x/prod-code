**English** · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

Edit on your laptop. A second machine keeps a copy of the checkout, answers code queries and runs tests. Try it below with a Go test that fails, a jump to the definition and a one-line fix.

## Install

Both roles have [native downloads](https://github.com/alex09x/prod-code/releases/latest) for GNU/Linux x86-64 and ARM64 (glibc 2.35+) and macOS on Apple Silicon. Install Go 1.22+ and a compatible `gopls` on the build machine for this example. The laptop needs Git.

Use a trusted private network. Clients can upload source and run commands as the gateway user. Restrict TCP 9400 to trusted clients. Replace `192.0.2.10` on both machines with the build machine’s private IP.

On each machine, download and inspect the script before running it. It checks the release SHA-256 and installs in `~/.local/bin`.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Build machine · leave the gateway running

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### Laptop · keep this shell open

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
prod-code status
```

## Run one test from the laptop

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

Expect `got 5`. Open this folder in your editor, use `prod-code lsp --language go` as its Go language server with the same environment and jump from `Double(3)` to its definition. The CLI equivalent is

```sh
prod-code def --symbol Double
```

In `double.go`, change `n + 2` to `n * 2`, save and run the same test again. Expect a pass.

```sh
prod-code test TestDouble
```

## Editors and agents

For MCP, launch `prod-code mcp` over stdio in the checkout with `PROD_CODE_REMOTE` set. Call `code_definition` with `{"symbol":"Double"}`. The gateway needs the tools for each language. See the reference for Rust, Go, C/C++, Python, TypeScript and Swift, configuration, measurements and limitations.

[docs/distribution.md](docs/distribution.md) · [REFERENCE.md](REFERENCE.md) · [editors/zed/README.md](editors/zed/README.md) · [editors/pi](editors/pi) · [CONTRIBUTING.md](CONTRIBUTING.md) · [LICENSE-MIT](LICENSE-MIT) · [LICENSE-APACHE](LICENSE-APACHE)
