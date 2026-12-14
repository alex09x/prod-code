/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Check a selected gateway before sending it a user's checkout.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{path::Path, process::Output, time::Duration};
use tokio::process::Command;

pub async fn run(cli: &crate::Cli, explicit: bool, language: Option<&str>) -> Result<()> {
    ensure!(
        explicit && !cli.remote.contains(',') && cli.remote != "auto",
        "doctor requires one explicit --remote HOST:PORT"
    );
    ensure!(
        cli.pin_node.as_deref().is_none_or(|v| v == "remote"),
        "doctor pins --remote. Remove the conflicting --pin-node setting"
    );
    let address = tokio::net::lookup_host(&cli.remote)
        .await?
        .next()
        .context("no address for the requested gateway")?
        .to_string();
    probe(&address, language, None).await
}

async fn call(dir: &Path, address: &str, args: &[&str]) -> Result<Output> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.current_dir(dir)
        .env_remove("PROD_CODE_CLUSTER")
        .args(["--remote", address, "--pin-node", "remote"])
        .args(args)
        .kill_on_drop(true);
    let limit = if args[0] == "status" { 12 } else { 120 };
    let output = tokio::time::timeout(Duration::from_secs(limit), cmd.output())
        .await
        .with_context(|| format!("{} timed out on {address}", args[0]))??;
    ensure!(
        output.status.success() || args[0] == "test",
        "{} on {address} failed: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

fn executor(report: &Value, address: &str) -> Result<String> {
    let execution = &report["execution"];
    ensure!(
        execution["node"] == address
            && execution["requested"] == address
            && execution["relocations"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "execution did not stay on {address}"
    );
    Ok(execution["gateway_node"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("gateway did not confirm the executor. Upgrade the gateway")?
        .to_owned())
}

pub(crate) async fn probe(address: &str, language: Option<&str>, pid: Option<u32>) -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("prod-code-doctor-")
        .tempdir()?;
    let root = dir.path();
    let result = call(root, address, &["status", "--json"]).await?;
    let status: Value = serde_json::from_slice(&result.stdout)?;
    ensure!(
        status["remote"] == address,
        "status came from an unexpected node"
    );
    let version = status["version"].as_str().unwrap_or("unknown");
    if let Some(pid) = pid {
        ensure!(
            status["server_pid"] == pid && version == env!("CARGO_PKG_VERSION"),
            "the forwarded gateway does not match the trial process"
        );
    }
    println!(
        "Gateway {address} · {version} · {}",
        status["detected_engines"]
    );
    ensure!(
        status["healthy"] == true,
        "gateway under pressure: {}",
        status["pressure"]
    );
    let Some(language) = language else {
        return Ok(());
    };
    let rust = language == "rust";
    let tools = if rust {
        "Rust, Mitts and ridx with ridx-driver"
    } else {
        "Go and gopls"
    };
    ensure!(
        status["detected_engines"]
            .as_array()
            .is_some_and(|engines| engines
                .iter()
                .any(|e| e.as_str().and_then(|s| s.split_whitespace().next()) == Some(language))),
        "install {tools} on the gateway"
    );
    ensure!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .await
            .context("install Git on the client")?
            .success(),
        "git init failed"
    );
    let (file, symbol, test, source) = if rust {
        std::fs::create_dir(root.join("src"))?;
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname='doctor_sample'\nversion='0.1.0'\nedition='2021'\n",
        )?;
        (
            "src/lib.rs",
            "double",
            "doctor_double",
            "pub fn double(n:i32)->i32 { n + 2 }\n#[test]\nfn doctor_double(){assert_eq!(double(3),6,\"doctor expected six\");}\n",
        )
    } else {
        std::fs::write(
            root.join("go.mod"),
            "module example.org/doctor\n\ngo 1.22\n",
        )?;
        std::fs::write(
            root.join("double_test.go"),
            "package doctor\nimport \"testing\"\nfunc TestDouble(t *testing.T){ if Double(3)!=6 { t.Fatal(\"doctor expected six\") } }\n",
        )?;
        (
            "double.go",
            "Double",
            "TestDouble",
            "package doctor\nfunc Double(n int) int { return n + 2 }\n",
        )
    };
    std::fs::write(root.join(file), source)?;
    let mut first = None;
    for fixed in [false, true] {
        let output = call(root, address, &["test", test, "--json"]).await?;
        let report: Value = serde_json::from_slice(&output.stdout).with_context(|| {
            format!(
                "check {tools} on {address}: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        })?;
        let node = executor(&report, address)?;
        if fixed {
            ensure!(
                first.as_ref() == Some(&node)
                    && output.status.success()
                    && report["exit_code"] == 0
                    && report["tests_passed"].as_u64().unwrap_or(0) > 0,
                "fixed test did not pass on the same executor: {}",
                report["tail"]
            );
            println!("PASS {test} · executor {node}");
            break;
        }
        ensure!(
            !output.status.success() && report.to_string().contains("doctor expected six"),
            "expected a failing assertion. Check {tools} on {node}: {}",
            report["tail"]
        );
        println!("Expected failure · {test} · executor {node}");
        first = Some(node);
        let found = call(root, address, &["def", "--symbol", symbol]).await?;
        let definition = String::from_utf8_lossy(&found.stdout);
        ensure!(
            definition.contains(file),
            "missing {symbol} in {file}. Check {tools}"
        );
        println!("{symbol} → {file}");
        std::fs::write(root.join(file), source.replace("n + 2", "n * 2"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn doctor_refuses_relocated_or_unconfirmed_results() {
        let mut report = json!({"execution":{"node":"a","requested":"a","relocations":[]}});
        assert!(executor(&report, "a").is_err());
        report["execution"]["gateway_node"] = json!("gateway");
        assert_eq!(executor(&report, "a").unwrap(), "gateway");
        report["execution"]["relocations"] = json!([{"to":"b"}]);
        assert!(executor(&report, "a").is_err());
    }
}
