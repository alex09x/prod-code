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

<p align="center">احتفظ بالمحرر ونسخة Git على حاسوبك المحمول. يتولى جهاز آخر فهرسة الشيفرة وبناء المشروع وتشغيل الاختبارات.</p>
<p align="center"><a href="#install"><strong>البدء السريع</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ شاهد العرض</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">المرجع</a></p>

[![شاهد العرض — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · **العربية**

## ما الذي يعود إلى المحرر؟

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| الانتقال إلى التعريف → `double.go:2:6` | `prod-code def --symbol Double` |
| تشغيل اختبار واحد → `got 5` → `PASS` | `prod-code test TestDouble` |
| بناء الحزمة | `prod-code exec -- go build ./...` |

<a id="install"></a>
## التثبيت

### التثبيت بمساعدة وكيل

انسخ النص التالي كما هو إلى وكيل يمكنه استخدام الطرفية. سيسألك عن الأجهزة التي تريد استخدامها.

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

[دليل الوكيل](../docs/agent-setup.md) · [نص عادي](../scripts/packaging/setup-prompt.txt)

### تجربة جهاز واحد عبر SSH

ثبّت البرنامجين بالأمر `brew install alex09x/apps/prod-code`. لن تبدأ الخدمات تلقائيًا. استبدل `build-box` باسم SSH مستعار موثوق. يحتاج الخادم إلى Go وgopls. نفّذ الأمر التالي على الحاسوب المحمول واترك الطرفية مفتوحة.

`prod-code setup --ssh build-box --language go`

[إضافة أجهزة والتشغيل عند تسجيل الدخول](../docs/workers.md)

### إعداد جهازين يدويًا

[التثبيت اليدوي](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

تتوفر [ملفات تنفيذية](https://github.com/alex09x/prod-code/releases/latest) للعميل والبوابة على GNU/Linux بمعماريتي x86-64 وARM64 مع glibc 2.35+، وعلى macOS بمعالجات Apple Silicon. ثبّت Go 1.22+ وإصدارًا متوافقًا من `gopls` على جهاز البناء. يحتاج الحاسوب المحمول إلى Git.

استخدم جهازين موثوقين. يمكن للعميل نسخ الشيفرة وتنفيذ الأوامر بصلاحيات مستخدم البوابة. افتح طرفية أخرى على الحاسوب المحمول واستبدل `build-box` باسم مضيف SSH ثم نفّذ الأمر التالي واترك الطرفية مفتوحة.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

نزّل السكربت على الجهازين وراجعه قبل تشغيله. يتحقق من قيمة SHA-256 للإصدار ويثبّت الملف في `~/.local/bin`.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### جهاز البناء · اترك البوابة قيد التشغيل

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### الحاسوب المحمول · أبقِ هذه الطرفية مفتوحة

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## شغّل اختبارًا واحدًا من الحاسوب المحمول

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

ستظهر رسالة `got 5`. افتح المجلد في محرّرك واضبط `prod-code lsp --language go` ليكون خادم لغة Go في البيئة نفسها، ثم انتقل من `Double(3)` إلى تعريفها. والأمر المكافئ في الطرفية هو

```sh
prod-code def --symbol Double
```

في ملف `double.go` استبدل التعبير `n + 2` بالتعبير `n * 2` واحفظ الملف ثم أعد تشغيل الاختبار نفسه. من المفترض أن ينجح الآن.

```sh
prod-code test TestDouble
```

## نتائج تشغيل المثال مرة واحدة

عمل العميل والبوابة على جهاز Linux ARM64 واحد عبر واجهة الاسترجاع المحلية. تشمل مدة كل أمر بدء العملية ولا تشمل زمن انتقال الشبكة بين جهازين.

| الاختبار قبل الإصلاح | التعريف | الاختبار بعد الإصلاح |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [إعادة التجربة](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## المحرّرات والوكلاء

لاستخدام MCP اضبط `PROD_CODE_REMOTE` في مجلد المشروع وشغّل `prod-code mcp` عبر stdio. استدعِ `code_definition` بالوسيط `{"symbol":"Double"}`. تحتاج البوابة إلى أدوات كل لغة. يغطّي الدليل المرجعي لغات Rust وGo وC/C++ وPython وTypeScript وSwift والإعدادات والقياسات والقيود.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## الاقتباس

للاستشهاد بجميع الإصدارات المؤرشفة، استخدم [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284). وللاستشهاد بالإصدار v0.4.2، راجع [CITATION.cff](../CITATION.cff) أو انسخ سجل BibTeX أدناه.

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

## الترخيص

يمكنك استخدام prod-code بموجب ترخيص [MIT](../LICENSE-MIT) أو [Apache 2.0](../LICENSE-APACHE) حسب اختيارك.
