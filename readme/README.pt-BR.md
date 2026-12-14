<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · **Português (Brasil)** · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

Edite no notebook. Uma segunda máquina mantém uma cópia do projeto, responde a consultas sobre o código e executa testes. Neste exemplo em Go, você verá um teste falhar, irá até a definição e corrigirá uma linha.

<a id="install"></a>
## Instalação

Há [binários](https://github.com/alex09x/prod-code/releases/latest) de cliente e servidor para GNU/Linux x86-64 e ARM64 (glibc 2.35+) e macOS com Apple Silicon. Instale Go 1.22+ e uma versão compatível do `gopls` na máquina de compilação. O notebook precisa do Git.

Use uma rede privada confiável. Os clientes podem enviar código e executar comandos com a conta do servidor. Restrinja a porta TCP 9400 a clientes confiáveis. Nas duas máquinas, substitua `192.0.2.10` pelo IP privado da máquina de compilação.

Baixe e leia o script nas duas máquinas antes de executá-lo. Ele verifica o SHA-256 da versão e instala o arquivo em `~/.local/bin`.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Máquina de compilação · mantenha o servidor em execução

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### Notebook · deixe este terminal aberto

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
prod-code status
```

## Execute um teste pelo notebook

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

O resultado esperado é `got 5`. Abra a pasta no editor, configure `prod-code lsp --language go` como servidor de linguagem Go com o mesmo ambiente e vá de `Double(3)` até a definição. No terminal, use

```sh
prod-code def --symbol Double
```

Em `double.go`, troque `n + 2` por `n * 2`, salve e repita o teste. Agora ele deve passar.

```sh
prod-code test TestDouble
```

## Editores e agentes

Para usar MCP, inicie `prod-code mcp` via stdio na pasta do projeto com `PROD_CODE_REMOTE` definido. Chame `code_definition` com `{"symbol":"Double"}`. O servidor precisa das ferramentas de cada linguagem. O guia de referência aborda Rust, Go, C/C++, Python, TypeScript e Swift, configuração, medições e limitações.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
