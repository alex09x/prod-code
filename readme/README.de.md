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

<p align="center">Editor und Git bleiben auf dem Laptop. Ein zweiter Rechner indexiert den Code, baut das Projekt und führt die Tests aus.</p>
<p align="center"><a href="#install"><strong>Schnellstart</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ Demo ansehen</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">Referenz</a></p>

[![Demo ansehen — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · **Deutsch** · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## Was im Editor ankommt

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| Zur Definition springen → `double.go:2:6` | `prod-code def --symbol Double` |
| Einen Test ausführen → `got 5` → `PASS` | `prod-code test TestDouble` |
| Paket bauen | `prod-code exec -- go build ./...` |

<a id="install"></a>
## Installation

### Installation mit einem Agenten

Kopiere den Block unverändert in den Chat eines Agenten mit Terminalzugriff. Er fragt, welche Rechner er verwenden soll.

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

[Anleitung für Agenten](../docs/agent-setup.md) · [Klartext](../scripts/packaging/setup-prompt.txt)

### Einen Rechner über SSH testen

Installiere beide Programme mit `brew install alex09x/apps/prod-code`. Die Dienste bleiben gestoppt. Ersetze `build-box` durch einen vertrauten SSH-Alias. Auf dem Zielrechner brauchst du Go und gopls. Führe den Befehl auf dem Laptop aus und lass das Terminal offen.

`prod-code setup --ssh build-box --language go`

[Weitere Rechner und Autostart](../docs/workers.md)

### Zwei Rechner manuell einrichten

[Manuelle Installation](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

Für Client und Gateway gibt es [Binärdateien](https://github.com/alex09x/prod-code/releases/latest) für GNU/Linux auf x86-64 und ARM64 (glibc 2.35+) sowie macOS auf Apple Silicon. Installiere Go 1.22+ und ein passendes `gopls` auf dem Build-Rechner. Auf dem Laptop brauchst du Git.

Nutze zwei vertrauenswürdige Rechner. Der Client kann Quellcode kopieren und Befehle als Gateway-Benutzer ausführen. Ersetze `build-box` in einem zweiten Terminal auf dem Laptop durch deinen SSH-Host, starte den folgenden Befehl und lass das Terminal offen.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

Lade das Skript auf beiden Rechnern herunter und lies es vor dem Start. Es prüft die SHA-256-Summe des Releases und installiert die Datei in `~/.local/bin`.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Build-Rechner · lass das Gateway laufen

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### Laptop · lass dieses Terminal offen

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## Einen Test vom Laptop aus starten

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

Du solltest `got 5` sehen. Öffne den Ordner im Editor, richte `prod-code lsp --language go` mit derselben Umgebung als Go-Sprachserver ein und springe von `Double(3)` zur Definition. Im Terminal geht das so

```sh
prod-code def --symbol Double
```

Ersetze in `double.go` den Ausdruck `n + 2` durch `n * 2`, speichere die Datei und wiederhole den Test. Jetzt sollte er bestehen.

```sh
prod-code test TestDouble
```

## Ein Durchlauf des Beispiels

Client und Gateway liefen auf demselben Linux-ARM64-Rechner über Loopback. Die Zeiten je Befehl enthalten den Prozessstart und keine Netzwerklatenz zwischen Rechnern.

| Test vor der Korrektur | Definition | Test danach |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [Nachvollziehen](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## Editoren und Agenten

Starte für MCP im Projektverzeichnis `prod-code mcp` über stdio mit gesetztem `PROD_CODE_REMOTE`. Rufe `code_definition` mit `{"symbol":"Double"}` auf. Das Gateway braucht die Werkzeuge der jeweiligen Sprache. Die Referenz behandelt Rust, Go, C/C++, Python, TypeScript und Swift sowie Konfiguration, Messwerte und Einschränkungen.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## Zitieren

Für alle archivierten Versionen gilt [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284). Für v0.4.2 verwenden Sie [CITATION.cff](../CITATION.cff) oder den folgenden BibTeX-Eintrag.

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

## Lizenz

Sie können prod-code wahlweise unter [MIT](../LICENSE-MIT) oder [Apache 2.0](../LICENSE-APACHE) verwenden.
