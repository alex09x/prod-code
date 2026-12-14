# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Run individual navigation reproductions against a source-built pair on a Linux node."""
import argparse
import os
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

BIN = Path(os.environ.get("PROD_CODE_TEST_BIN", "target/debug")).resolve()
MANIFEST = '[package]\nname="example"\nversion="0.1.0"\nedition="2021"\n'


def write(root, files):
    for name, content in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
    for args in [["init", "-q"], ["add", "."], ["-c", "user.name=fixture",
                 "-c", "user.email=test@example.invalid", "commit", "-qm", "fixture"]]:
        subprocess.run(["git", *args], cwd=root, check=True)


@contextmanager
def gateway(work):
    env = {k: v for k, v in os.environ.items() if not k.startswith("PROD_CODE_")}
    env.update(PROD_CODE_BIND="127.0.0.1:0", PROD_CODE_PEERS="",
               PROD_CODE_STORAGE=str(work / "storage"), XDG_CONFIG_HOME=str(work))
    log = work / "server.log"
    with log.open("w") as output:
        server = subprocess.Popen([BIN / "prod-code-server"], cwd=work, env=env,
                                  stdout=output, stderr=subprocess.STDOUT)
        try:
            for _ in range(150):
                addresses = [s.split("listening on ")[-1].strip()
                             for s in log.read_text().splitlines() if "listening on 127.0.0.1:" in s]
                if addresses:
                    env.update(PROD_CODE_REMOTE=addresses[-1], PROD_CODE_PIN_NODE="remote")
                    yield env
                    return
                time.sleep(0.1)
            raise RuntimeError("gateway did not start")
        finally:
            server.terminate()
            server.wait(timeout=20)


def query(root, env, *args, timeout=25):
    started = time.monotonic()
    result = subprocess.run([BIN / "prod-code", "def", *args], cwd=root, env=env,
                            text=True, capture_output=True, check=False, timeout=timeout)
    elapsed = time.monotonic() - started
    print("def", *args, f"exit={result.returncode} {elapsed:.3f}s", flush=True)
    print(result.stdout[:360], result.stderr[:210], flush=True)
    return result, elapsed


def trait_methods(root, env):
    write(root, {"Cargo.toml": MANIFEST, "src/lib.rs": """pub trait Manager {
    fn cancel(&self);
    fn submit(&self);
    fn process(&self);
}
pub struct Local;
impl Manager for Local {
    fn cancel(&self) {}
    fn submit(&self) { println!("sent"); }
    fn process(&self) { println!("done"); }
}
"""})
    for line, method in [(9, "submit"), (10, "process")]:
        for args in [("--symbol", f"Local::{method}"), ("src/lib.rs", str(line), "8")]:
            result, _ = query(root, env, *args)
            assert result.returncode == 0 and f"lib.rs:{line}:8" in result.stdout
            assert f"fn {method}(&self)" in result.stdout and "fn cancel" not in result.stdout


def iterator_method(root, env):
    write(root, {"Cargo.toml": MANIFEST + '[dependencies]\nnuid="=0.5.0"\n',
                 "src/lib.rs": """pub struct SampleSequence;
impl Iterator for SampleSequence {
    type Item = String;
    fn next(&mut self) -> Option<String> { Some(nuid::next().to_string()) }
}
"""})
    subprocess.run(["mitts", "check"], cwd=root, env=env, check=True, timeout=120)
    for tail in [[], ["--symbol", "SampleSequence"]]:
        result, _ = query(root, env, "--no-body", "--symbol", "SampleSequence::next", *tail)
        assert result.returncode == 0 and "src/lib.rs:4:8" in result.stdout
        assert "nuid-0.5.0" not in result.stdout


def git_dependency(root, env):
    dep = root.parent / "records"
    dep.mkdir()
    write(dep, {"Cargo.toml": MANIFEST.replace("example", "records"),
                "src/lib.rs": """pub struct RecordType;
pub struct RemoteCollection;
impl RemoteCollection {
    pub fn add(&self, _record: RecordType) {}
    pub fn new_param() -> Self { Self }
}
"""})
    write(root, {"Cargo.toml": MANIFEST + f'[dependencies]\nrecords={{git="{dep.as_uri()}"}}\n',
                 "src/lib.rs": """use records::{RecordType, RemoteCollection};
pub fn store() { RemoteCollection::new_param().add(RecordType); }
"""})
    result, elapsed = query(root, env, "--symbol", "RemoteCollection::add",
                            "--symbol", "RecordType", "--symbol", "RemoteCollection::new_param")
    sections = result.stdout.split("=== [")
    assert elapsed < 12 and len(sections) == 4, result.stdout
    for section, line, name in zip(sections[1:], (4, 1, 5), ("fn add", "struct RecordType", "fn new_param"), strict=True):
        assert "Definition:" in section and f"src/lib.rs:{line}:" in section, section
        assert name in section, section
        print(name, line)


def monorepo(root, env):
    write(root, {
        "package.json": '{"private":true,"workspaces":["packages/*"]}',
        "tsconfig.json": '{"include":["packages/**/*.ts"]}',
        "packages/core/package.json": '{"name":"core"}',
        "packages/core/index.ts": "export function readLedger() { return 27; }\n",
        "packages/app/package.json": '{"name":"app"}',
        "packages/app/index.ts": "import {readLedger} from '../core';\nreadLedger();\n",
    })
    result, elapsed = query(root, env, "--symbol", "readLedger", timeout=10)
    assert elapsed < 10 and result.returncode == 0
    assert "packages/core/index.ts:1:" in result.stdout


def typescript_class(root, env):
    write(root, {
        "package.json": '{"name":"example"}',
        "tsconfig.json": '{"compilerOptions":{"target":"ES2022"}}',
        "index.ts": "export class Example {\n  #run() { return 42; }\n  run() { return this.#run(); }\n}\n",
    })
    for symbol, line in [("Example", 1), ("Example::#run", 2)]:
        result, elapsed = query(root, env, "--symbol", symbol, timeout=10)
        assert elapsed < 10 and result.returncode == 0 and f"index.ts:{line}:" in result.stdout


def typescript_batch(root, env):
    names = [f"computeItem{i:02}" for i in range(15)]
    files = {f"src/{name}.ts": f"export function {name}() {{ return {i}; }}\n"
             for i, name in enumerate(names)}
    files.update({"package.json": '{"name":"example"}', "tsconfig.json": '{"include":["src"]}'})
    write(root, files)
    args = [word for name in names for word in ("--symbol", name)]
    result, elapsed = query(root, env, *args, timeout=10)
    assert elapsed < 10 and result.returncode == 0, result.stdout
    sections = result.stdout.split("=== [")[1:]
    assert len(sections) == len(names), result.stdout
    for section, name in zip(sections, names, strict=True):
        assert f"src/{name}.ts:1:" in section, section


CASES = {"2196": trait_methods, "2204": iterator_method, "2205": git_dependency,
         "2194": monorepo, "2212": typescript_class, "2213": typescript_batch}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("issue", choices=CASES)
    issue = parser.parse_args().issue
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        root = work / "example"
        root.mkdir()
        with gateway(work) as env:
            CASES[issue](root, env)
        print(f"#{issue} passed")
