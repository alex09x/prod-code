<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · **Français** · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

Modifiez le code sur votre portable. Une seconde machine conserve une copie du projet, répond aux requêtes sur le code et lance les tests. Dans cet exemple en Go, vous partirez d’un test en échec pour rejoindre la définition et corriger une ligne.

<a id="install"></a>
## Installation

Les [binaires](https://github.com/alex09x/prod-code/releases/latest) du client et de la passerelle sont disponibles pour GNU/Linux x86-64 et ARM64 (glibc 2.35+) et macOS sur Apple Silicon. Installez Go 1.22+ et une version compatible de `gopls` sur la machine de compilation. Le portable doit disposer de Git.

Utilisez un réseau privé de confiance. Les clients peuvent envoyer du code et exécuter des commandes avec le compte de la passerelle. Réservez le port TCP 9400 aux clients de confiance. Sur les deux machines, remplacez `192.0.2.10` par l’IP privée de la machine de compilation.

Téléchargez et lisez le script sur chaque machine avant de le lancer. Il vérifie la somme SHA-256 de la version et installe le fichier dans `~/.local/bin`.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Machine de compilation · laissez tourner la passerelle

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### Portable · gardez ce terminal ouvert

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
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

## Éditeurs et agents

Pour MCP, lancez `prod-code mcp` via stdio dans le dossier du projet après avoir défini `PROD_CODE_REMOTE`. Appelez `code_definition` avec `{"symbol":"Double"}`. Installez les outils de chaque langage sur la passerelle. Le guide de référence couvre Rust, Go, C/C++, Python, TypeScript et Swift, la configuration, les mesures et les limites.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
