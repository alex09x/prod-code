<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · **Deutsch** · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

Du bearbeitest den Code auf dem Laptop. Ein zweiter Rechner hält eine Kopie des Projekts bereit, beantwortet Codeanfragen und führt Tests aus. Im Go-Beispiel schlägt ein Test fehl. Du springst zur Definition und korrigierst eine Zeile.

<a id="install"></a>
## Installation

Für Client und Gateway gibt es [Binärdateien](https://github.com/alex09x/prod-code/releases/latest) für GNU/Linux auf x86-64 und ARM64 (glibc 2.35+) sowie macOS auf Apple Silicon. Installiere Go 1.22+ und ein passendes `gopls` auf dem Build-Rechner. Auf dem Laptop brauchst du Git.

Verwende ein vertrauenswürdiges privates Netz. Clients können Quellcode hochladen und Befehle mit den Rechten des Gateway-Benutzers ausführen. Gib TCP-Port 9400 nur für vertrauenswürdige Clients frei. Ersetze `192.0.2.10` auf beiden Rechnern durch die private IP des Build-Rechners.

Lade das Skript auf beiden Rechnern herunter und lies es vor dem Start. Es prüft die SHA-256-Summe des Releases und installiert die Datei in `~/.local/bin`.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Build-Rechner · lass das Gateway laufen

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### Laptop · lass dieses Terminal offen

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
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

## Editoren und Agenten

Starte für MCP im Projektverzeichnis `prod-code mcp` über stdio mit gesetztem `PROD_CODE_REMOTE`. Rufe `code_definition` mit `{"symbol":"Double"}` auf. Das Gateway braucht die Werkzeuge der jeweiligen Sprache. Die Referenz behandelt Rust, Go, C/C++, Python, TypeScript und Swift sowie Konfiguration, Messwerte und Einschränkungen.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
