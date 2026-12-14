/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Install a per-user login definition only on explicit request.
use super::*;
use std::io::Write;
use std::process::Command;

const MARK: &str = "Managed by prod-code node autostart";
const UNIT: &str = "prod-code-coordinator.service";
const LABEL: &str = "codes.prod.coordinator";

fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn definition(mac: bool, executable: &Path, home: &Path) -> Result<String> {
    let exe = executable.to_str().context("non-UTF8 executable path")?;
    let parent = executable
        .parent()
        .and_then(Path::to_str)
        .context("missing installation directory")?;
    let user = home.to_str().context("non-UTF8 home")?;
    ensure!(
        ![exe, user]
            .iter()
            .any(|v| v.chars().any(char::is_control) || v.contains(':')),
        "unsupported path for user service"
    );
    let path = format!(
        "{parent}:{user}/.local/bin:{user}/.cargo/bin:{user}/go/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
    );
    if mac {
        return Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- {MARK} -->
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{}</string><string>node</string><string>serve</string></array>
<key>EnvironmentVariables</key><dict><key>PATH</key><string>{}</string></dict>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>ThrottleInterval</key><integer>15</integer>
<key>StandardErrorPath</key><string>{}/.prod-code/nodes/coordinator.log</string>
</dict></plist>
"#,
            xml(exe),
            xml(&path),
            xml(user)
        ));
    }
    let escape = |text: &str| {
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    };
    Ok(format!(
        r#"# {MARK}
[Unit]
Description=prod-code worker coordinator
[Service]
ExecStart="{}" node serve
Environment="PATH={}"
Restart=on-failure
RestartSec=15
UMask=0077
[Install]
WantedBy=default.target
"#,
        escape(exe).replace('$', "$$"),
        escape(&path)
    ))
}

fn systemd(args: &[&str]) -> Result<()> {
    let result = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()?;
    ensure!(
        result.success(),
        "systemctl --user failed. Check the login session and user manager"
    );
    Ok(())
}

fn managed(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            ensure!(
                info.is_file()
                    && fs::read_to_string(path)?
                        .lines()
                        .take(2)
                        .any(|s| s == format!("# {MARK}") || s == format!("<!-- {MARK} -->")),
                "refusing to replace an unrelated file at {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn configure(mode: &str) -> Result<()> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is required")?);
    let mac = cfg!(target_os = "macos");
    let path = if mac {
        home.join(format!("Library/LaunchAgents/{LABEL}.plist"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"))
            .join("systemd/user")
            .join(UNIT)
    };
    let present = managed(&path)?;
    match mode {
        "status" => println!(
            "{}: {}",
            path.display(),
            if present { "installed" } else { "absent" }
        ),
        "enable" => {
            let parent = path.parent().context("no service directory")?;
            fs::create_dir_all(parent)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            temp.write_all(definition(mac, &std::env::current_exe()?, &home)?.as_bytes())?;
            if present {
                temp.persist(&path)?;
            } else {
                temp.persist_noclobber(&path)?;
            }
            if !mac {
                systemd(&["daemon-reload"])?;
                systemd(&["enable", UNIT])?;
            }
            println!("Enabled for the next login. Run prod-code node start for this session.");
        }
        "disable" if present => {
            if !mac {
                systemd(&["disable", UNIT])?;
            }
            fs::remove_file(&path)?;
            if !mac {
                systemd(&["daemon-reload"])?;
            }
            println!("Login startup removed. Run prod-code node stop to end the current session.");
        }
        "disable" => println!("Already disabled"),
        _ => bail!("expected enable, disable or status"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn login_definitions_escape_paths_and_reject_foreign_files() {
        let exe = Path::new("/Users/demo/Tools & Builds/100%/prod-code");
        let home = Path::new("/Users/demo");
        let mac = definition(true, exe, home).unwrap();
        assert!(mac.contains("Tools &amp; Builds"));
        let linux = definition(false, exe, home).unwrap();
        assert!(linux.contains("100%%/prod-code\" node serve"));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(UNIT);
        fs::write(&file, "my service").unwrap();
        assert!(managed(&file).is_err());
        fs::write(&file, linux).unwrap();
        assert!(managed(&file).unwrap());
        fs::write(&file, mac).unwrap();
        assert!(managed(&file).unwrap());
    }
}
