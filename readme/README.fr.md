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

<p align="center">Gardez votre éditeur et votre dépôt Git sur le portable. Une autre machine indexe le code, compile le projet et exécute les tests.</p>
<p align="center"><a href="#install"><strong>Démarrage rapide</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ Voir la démo</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">Référence</a></p>

[![Voir la démo — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · **Français** · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## Ce que reçoit l’éditeur

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| Aller à la définition → `double.go:2:6` | `prod-code def --symbol Double` |
| Lancer un test → `got 5` → `PASS` | `prod-code test TestDouble` |
| Compiler le paquet | `prod-code exec -- go build ./...` |

<a id="install"></a>
## Installation

### Installation avec un agent

Collez ce bloc tel quel dans la conversation avec un agent qui a accès au terminal. Il vous demandera quelles machines utiliser.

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

[Guide de l’agent](../docs/agent-setup.md) · [Texte brut](../scripts/packaging/setup-prompt.txt)

### Essai sur une machine via SSH

Installez les deux programmes avec `brew install alex09x/apps/prod-code`. Les services restent arrêtés. Remplacez `build-box` par un alias SSH de confiance. Installez Go et gopls sur le serveur. Lancez la commande sur le portable et laissez le terminal ouvert.

`prod-code setup --ssh build-box --language go`

[Ajouter des machines et démarrer à la connexion](../docs/workers.md)

### Configuration manuelle de deux machines

[Installation manuelle](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

Les [binaires](https://github.com/alex09x/prod-code/releases/latest) du client et de la passerelle sont disponibles pour GNU/Linux x86-64 et ARM64 (glibc 2.35+) et macOS sur Apple Silicon. Installez Go 1.22+ et une version compatible de `gopls` sur la machine de compilation. Le portable doit disposer de Git.

Utilisez deux machines de confiance. Le client peut copier le code et exécuter des commandes avec les droits du compte de la passerelle. Dans un autre terminal du portable, remplacez `build-box` par votre hôte SSH, lancez la commande et laissez le terminal ouvert.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

Téléchargez et lisez le script sur chaque machine avant de le lancer. Il vérifie la somme SHA-256 de la version et installe le fichier dans `~/.local/bin`.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Machine de compilation · laissez tourner la passerelle

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### Portable · gardez ce terminal ouvert

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## Lancer un test depuis le portable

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

Vous devriez voir `got 5`. Ouvrez le dossier dans votre éditeur, configurez `prod-code lsp --language go` comme serveur de langage Go avec le même environnement et passez de `Double(3)` à sa définition. La commande équivalente est

```sh
prod-code def --symbol Double
```

Dans `double.go`, remplacez `n + 2` par `n * 2`, enregistrez et relancez le test. Il devrait réussir.

```sh
prod-code test TestDouble
```

## Une exécution de cet exemple

Le client et la passerelle communiquaient par boucle locale sur une même machine Linux ARM64. Chaque durée inclut le démarrage du processus et exclut la latence réseau entre machines.

| Test en échec | Définition | Test réussi |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [Reproduire](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## Éditeurs et agents

Pour MCP, lancez `prod-code mcp` via stdio dans le dossier du projet après avoir défini `PROD_CODE_REMOTE`. Appelez `code_definition` avec `{"symbol":"Double"}`. Installez les outils de chaque langage sur la passerelle. Le guide de référence couvre Rust, Go, C/C++, Python, TypeScript et Swift, la configuration, les mesures et les limites.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## Citation

Pour citer toutes les versions archivées, utilisez le [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284). Pour la version v0.4.2, consultez [CITATION.cff](../CITATION.cff) ou copiez l’entrée BibTeX ci-dessous.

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

## Licence

Vous pouvez utiliser prod-code sous la licence [MIT](../LICENSE-MIT) ou [Apache 2.0](../LICENSE-APACHE), au choix.
