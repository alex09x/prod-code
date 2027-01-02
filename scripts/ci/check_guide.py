# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check installation instructions without fetching a future release."""
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote

from publish import EXPECTED, TRIPLETS, digest

ROOT = Path(__file__).resolve().parents[2]
SITE = "https://github.com/alex09x/prod-code/"
LANGS = ["ru", "zh-CN", "es", "pt-BR", "ja", "de", "fr", "ko", "ar"]
GUIDES = ["README.md"] + [f"readme/README.{lang}.md" for lang in LANGS]
LINKS = re.compile(r"\]\(([^)\s]+)\)")
BLOCKS = re.compile(r"```sh\n(.*?)\n```", re.DOTALL)


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def check_links(path, text):
    for url in LINKS.findall(re.sub(r"```.*?```", "", text, flags=re.DOTALL)):
        if url.startswith(SITE + "blob/main/"):
            target = ROOT / url.removeprefix(SITE + "blob/main/")
        elif "://" in url or url.startswith("mailto:"):
            continue
        else:
            target = path.parent / unquote(url.split("#")[0])
        require(target.resolve().is_relative_to(ROOT) and target.exists(),
                f"{path.name}: missing {url}")


def technical(text):
    return sorted(re.findall(r"`([^`\n]+)`", BLOCKS.sub("", text)))


def guides():
    source = ROOT / "README.md"
    sha = digest(source)
    english = source.read_text()
    prompt = (ROOT / "scripts/packaging/setup-prompt.txt").read_text().rstrip()
    require(SITE + "blob/main/docs/agent-setup.md" in prompt, "missing agent guide URL")
    fence = f"```text\n{prompt}\n```"
    agent = ROOT / "docs/agent-setup.md"
    guide = agent.read_text()
    check_links(agent, guide)
    require(fence in guide, "agent guide and plain text prompt differ")
    blocks = BLOCKS.findall(english)
    trial = ("brew install alex09x/apps/prod-code\n"
             "prod-code --version\n"
             "prod-code setup --ssh build-box --language go")
    subprocess.run(["sh", "-n"], input=trial, text=True, check=True)
    require(len(blocks) == 6, "expected six example blocks")
    for block in blocks:
        subprocess.run(["sh", "-n"], input=block, text=True, check=True)
    for expected in [
        'export PATH="$HOME/.local/bin:$PATH"', "sh install.sh server",
        'prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"',
        "sh install.sh client", "export PROD_CODE_REMOTE=127.0.0.1:19400",
        "export PROD_CODE_PIN_NODE=remote",
        "`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`",
        "prod-code status", "prod-code def --symbol Double", "prod-code test TestDouble",
    ]:
        require(expected in english.splitlines(), f"missing example: {expected}")
    command, url = blocks[0].splitlines()[0].rsplit(" ", 1)
    require(command == "curl -fsSLo install.sh" and url == "https://prod.codes/install.sh",
            "installer command or path changed")
    require(blocks[3].endswith("\n" + blocks[5]), "repeat the same test")
    for cmd in ["prod-code lsp --language go", "prod-code mcp", "code_definition"]:
        require(cmd in technical(english), f"missing {cmd}")
    for name in GUIDES:
        path = ROOT / name
        text = path.read_text()
        check_links(path, text)
        require(fence in text, f"{name}: missing or stale agent prompt")
        require(f"```bash\n{trial}\n```" in "\n".join(text.splitlines()[:80]),
                f"{name}: missing Homebrew and SSH quick start in the first 80 lines")
        for other in GUIDES:
            if other != name:
                require(f"]({SITE}blob/main/{other})" in text, f"{name}: missing {other}")
        require(SITE + "releases/latest)" in text, f"{name}: download link")
        if name != "README.md":
            require(text.startswith(f"<!-- translation-source: sha256:{sha} -->\n"
                                    f"[English @ {sha[:8]}](../README.md)"), f"{name}: stale")
            require(BLOCKS.findall(text) == blocks and technical(text) == technical(english),
                    f"{name}: commands differ")
            require(text.count("\n##") == english.count("\n##"), f"{name}: headings")
    return blocks


def distribution(staged=None):
    for name in ["docs/distribution.md", "REFERENCE.md", "editors/zed/README.md",
                 "readme/TRANSLATING.md"]:
        path = ROOT / name
        check_links(path, path.read_text())
    table = (ROOT / "docs/distribution.md").read_text()
    assets = re.findall(r"`(prod-code-[a-z0-9_-]+)`", table.split("## Check")[0])
    require(sorted(assets) == sorted(EXPECTED), "download table differs from publisher")
    workflow = (ROOT / ".github/workflows/release.yml").read_text()
    installer = (ROOT / "scripts/packaging/install.sh").read_text()
    for triplet in TRIPLETS:
        require(f"target: {triplet}" in workflow and f"target={triplet} ;;" in installer,
                f"missing platform {triplet}")
    if staged:
        require({p.name for p in staged.iterdir()} == EXPECTED | {"SHA256SUMS"},
                "staged assets differ from documentation")
        lines = (staged / "SHA256SUMS").read_text().splitlines()
        require(sorted(lines) == sorted(f"{digest(staged / a)}  {a}" for a in assets),
                "staged checksums differ")


if __name__ == "__main__":
    guides()
    distribution(Path(sys.argv[1]) if len(sys.argv) > 1 else None)
    print("Checked 10 guides, 3 platforms and 6 native filenames")
