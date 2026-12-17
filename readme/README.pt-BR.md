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

<p align="center">Mantenha o editor e o Git no notebook. Outra máquina indexa o código, compila o projeto e executa os testes.</p>
<p align="center"><a href="#install"><strong>Início rápido</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ Ver demonstração</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">Referência</a></p>

[![Ver demonstração — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · **Português (Brasil)** · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## O que volta ao editor

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| Ir para a definição → `double.go:2:6` | `prod-code def --symbol Double` |
| Executar um teste → `got 5` → `PASS` | `prod-code test TestDouble` |
| Compilar o pacote | `prod-code exec -- go build ./...` |

<a id="install"></a>
## Instalação

### Instalação com um agente

Cole o bloco sem alterações em um agente com acesso ao terminal. Ele vai perguntar quais máquinas usar.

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

[Guia do agente](../docs/agent-setup.md) · [Texto simples](../scripts/packaging/setup-prompt.txt)

### Teste uma máquina por SSH

Instale os dois programas com `brew install alex09x/apps/prod-code`. Os serviços não iniciam automaticamente. Substitua `build-box` por um alias SSH de confiança. O servidor precisa de Go e gopls. Execute o comando no notebook e mantenha o terminal aberto.

`prod-code setup --ssh build-box --language go`

[Adicionar máquinas e iniciar ao entrar](../docs/workers.md)

### Configuração manual de duas máquinas

[Instalação manual](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

Há [binários](https://github.com/alex09x/prod-code/releases/latest) de cliente e servidor para GNU/Linux x86-64 e ARM64 (glibc 2.35+) e macOS com Apple Silicon. Instale Go 1.22+ e uma versão compatível do `gopls` na máquina de compilação. O notebook precisa do Git.

Use duas máquinas confiáveis. O cliente pode copiar código e executar comandos como o usuário do gateway. Em outro terminal do notebook, troque `build-box` pelo host SSH, execute o comando e deixe o terminal aberto.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

Baixe e leia o script nas duas máquinas antes de executá-lo. Ele verifica o SHA-256 da versão e instala o arquivo em `~/.local/bin`.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Máquina de compilação · mantenha o servidor em execução

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### Notebook · deixe este terminal aberto

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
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

## Uma execução do exemplo

Cliente e gateway rodaram na mesma máquina Linux ARM64 via loopback. Os tempos incluem a inicialização de cada processo e excluem a latência entre máquinas.

| Teste com falha | Definição | Teste aprovado |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [Reproduzir](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## Editores e agentes

Para usar MCP, inicie `prod-code mcp` via stdio na pasta do projeto com `PROD_CODE_REMOTE` definido. Chame `code_definition` com `{"symbol":"Double"}`. O servidor precisa das ferramentas de cada linguagem. O guia de referência aborda Rust, Go, C/C++, Python, TypeScript e Swift, configuração, medições e limitações.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## Como citar

Para citar todas as versões arquivadas, use o [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284). Para a versão v0.4.2, consulte [CITATION.cff](../CITATION.cff) ou copie a entrada BibTeX abaixo.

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

## Licença

Você pode usar o prod-code sob a licença [MIT](../LICENSE-MIT) ou [Apache 2.0](../LICENSE-APACHE), à sua escolha.
