<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · **Español** · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

Edita en el portátil. Otra máquina guarda una copia del proyecto, responde a consultas sobre el código y ejecuta las pruebas. En este ejemplo de Go verás fallar una prueba, saltarás a la definición y corregirás una línea.

<a id="install"></a>
## Instalación

Hay [binarios](https://github.com/alex09x/prod-code/releases/latest) de cliente y servidor para GNU/Linux x86-64 y ARM64 (glibc 2.35+) y macOS con Apple Silicon. Instala Go 1.22+ y una versión compatible de `gopls` en la máquina de compilación. El portátil necesita Git.

Usa una red privada de confianza. Los clientes pueden subir código y ejecutar comandos con la cuenta del servidor. Limita el puerto TCP 9400 a clientes de confianza. En ambas máquinas, sustituye `192.0.2.10` por la IP privada de la máquina de compilación.

Descarga y revisa el script en ambas máquinas antes de ejecutarlo. Comprueba el SHA-256 de la versión e instala el archivo en `~/.local/bin`.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Máquina de compilación · deja el servidor en marcha

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### Portátil · mantén abierta esta terminal

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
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

## Editores y agentes

Para usar MCP, inicia `prod-code mcp` por stdio en el directorio del proyecto con `PROD_CODE_REMOTE` definido. Llama a `code_definition` con `{"symbol":"Double"}`. El servidor necesita las herramientas de cada lenguaje. La guía de referencia cubre Rust, Go, C/C++, Python, TypeScript y Swift, la configuración, las mediciones y los límites.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
