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

<p align="center">Trabaja con tu editor y Git en el portátil. Otra máquina indexa el código, compila el proyecto y ejecuta las pruebas.</p>
<p align="center"><a href="#install"><strong>Inicio rápido</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ Ver demo</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">Referencia</a></p>

[![Ver demo — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · **Español** · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## Qué recibe el editor

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| Ir a la definición → `double.go:2:6` | `prod-code def --symbol Double` |
| Ejecutar una prueba → `got 5` → `PASS` | `prod-code test TestDouble` |
| Compilar el paquete | `prod-code exec -- go build ./...` |

<a id="install"></a>
## Instalación

### Instalación con un agente

Copia el bloque sin modificarlo y pégalo en un agente con acceso al terminal. Te preguntará qué equipos usar.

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

[Guía del agente](../docs/agent-setup.md) · [Texto sin formato](../scripts/packaging/setup-prompt.txt)

### Prueba un equipo por SSH

Instala ambos programas con `brew install alex09x/apps/prod-code`. Los servicios no se inician. Sustituye `build-box` por un alias SSH de confianza. El servidor necesita Go y gopls. Ejecuta el comando en el portátil y deja el terminal abierto.

`prod-code setup --ssh build-box --language go`

[Añadir equipos e iniciar al entrar](../docs/workers.md)

### Configura dos equipos a mano

[Instalación manual](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

Hay [binarios](https://github.com/alex09x/prod-code/releases/latest) de cliente y servidor para GNU/Linux x86-64 y ARM64 (glibc 2.35+) y macOS con Apple Silicon. Instala Go 1.22+ y una versión compatible de `gopls` en la máquina de compilación. El portátil necesita Git.

Usa dos equipos de confianza. El cliente puede copiar código y ejecutar comandos como el usuario de la puerta de enlace. En otra terminal del portátil, sustituye `build-box` por tu host SSH, ejecuta el comando y deja la terminal abierta.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

Descarga y revisa el script en ambas máquinas antes de ejecutarlo. Comprueba el SHA-256 de la versión e instala el archivo en `~/.local/bin`.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Máquina de compilación · deja el servidor en marcha

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### Portátil · mantén abierta esta terminal

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## Ejecuta una prueba desde el portátil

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

Verás `got 5`. Abre esta carpeta en tu editor, configura `prod-code lsp --language go` como servidor de lenguaje Go con el mismo entorno y salta de `Double(3)` a su definición. El comando equivalente es

```sh
prod-code def --symbol Double
```

En `double.go`, cambia `n + 2` por `n * 2`, guarda el archivo y repite la prueba. Ahora debería pasar.

```sh
prod-code test TestDouble
```

## Una ejecución del ejemplo

El cliente y la puerta de enlace compartían una máquina Linux ARM64 y usaban la interfaz local. Cada tiempo incluye el arranque del proceso y excluye la latencia entre máquinas.

| Prueba fallida | Definición | Prueba superada |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [Reproducir](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## Editores y agentes

Para usar MCP, inicia `prod-code mcp` por stdio en el directorio del proyecto con `PROD_CODE_REMOTE` definido. Llama a `code_definition` con `{"symbol":"Double"}`. El servidor necesita las herramientas de cada lenguaje. La guía de referencia cubre Rust, Go, C/C++, Python, TypeScript y Swift, la configuración, las mediciones y los límites.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## Cómo citar

Para citar todas las versiones archivadas, usa [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284). Para la versión v0.4.2, consulta [CITATION.cff](../CITATION.cff) o copia la siguiente entrada de BibTeX.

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

## Licencia

Puedes usar prod-code bajo la licencia [MIT](../LICENSE-MIT) o [Apache 2.0](../LICENSE-APACHE), a tu elección.
