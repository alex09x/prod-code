/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! One per-user supervisor for Unix workers and private OpenSSH forwards.
use super::*;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    process::Command,
    time::{sleep, timeout},
};

pub(super) async fn running(dir: &Path) -> bool {
    UnixStream::connect(dir.join("control.sock")).await.is_ok()
}

pub(super) async fn start(dir: &Path) -> Result<()> {
    if running(dir).await {
        return Ok(());
    }
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("coordinator.log"))?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.as_std_mut().process_group(0);
    let mut child = cmd
        .args(["node", "serve"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()?;
    for _ in 0..60 {
        if running(dir).await {
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    let _ = child.kill().await;
    bail!(
        "could not start the coordinator. Check {}",
        dir.join("coordinator.log").display()
    )
}

pub(super) async fn stop(dir: &Path) -> Result<()> {
    let mut stream = UnixStream::connect(dir.join("control.sock")).await?;
    stream.write_all(b"stop").await?;
    let mut ack = [0; 2];
    timeout(Duration::from_secs(10), stream.read_exact(&mut ack)).await??;
    ensure!(&ack == b"ok", "invalid shutdown acknowledgement");
    Ok(())
}

use std::os::unix::process::CommandExt;

fn command(dir: &Path, w: &Worker) -> Result<Command> {
    let path = w.socket(dir);
    let mut cmd = if let Some(alias) = &w.ssh {
        let target = w
            .remote_socket
            .clone()
            .unwrap_or_else(|| format!("127.0.0.1:{}", w.port));
        let mut ssh = Command::new("ssh");
        ssh.args([
            "-NT",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oControlMaster=no",
            "-oControlPath=none",
            "-oServerAliveInterval=10",
            "-oServerAliveCountMax=2",
            "-oExitOnForwardFailure=yes",
            "-oConnectTimeout=10",
            "-L",
            &format!("{}:{target}", path.display()),
            alias,
        ]);
        ssh
    } else {
        let binary = std::env::current_exe()?.with_file_name("prod-code-server");
        ensure!(
            binary.is_file(),
            "install prod-code-server next to prod-code"
        );
        let mut worker = Command::new(binary);
        worker
            .args(["--socket-only", "--bind", "127.0.0.1:0", "--socket-path"])
            .arg(&path)
            .arg("--storage")
            .arg(dir.join("workspaces"))
            .arg("--advertise")
            .arg(w.address().to_string());
        if !w.engines.is_empty() {
            worker.arg("--engines").arg(w.engines.join(","));
        }
        worker
    };
    cmd.as_std_mut().process_group(0);
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);
    Ok(cmd)
}

/// Terminate the private worker group, including toolchain probes that may
/// still be populating caches after the gateway returns its first status.
async fn shutdown(child: &mut tokio::process::Child) {
    let Some(pid) = child.id().filter(|id| *id > 1) else {
        return;
    };
    // SAFETY: command() puts this owned child in a new process group. Its
    // group ID is its PID and the child has not yet been reaped.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGTERM);
    }
    if timeout(Duration::from_secs(4), child.wait()).await.is_err() {
        // SAFETY: a timed-out wait leaves the child owned and unreaped.
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
        let _ = child.wait().await;
    }
}

type SharedRouter = std::sync::Arc<std::sync::Mutex<prod_code_mcp::cluster::coordinator::Router>>;

async fn status(path: &Path) -> Result<(String, prod_code_protocol::PeerInfo)> {
    use futures_util::{SinkExt, StreamExt};
    use prod_code_protocol::{ProdCodeCodec, WireMessage};
    let stream = prod_code_protocol::transport::connect_unix(path).await?;
    let mut rpc = tokio_util::codec::Framed::new(stream, ProdCodeCodec::new());
    rpc.send(WireMessage::ClusterRequest).await?;
    match rpc.next().await {
        Some(Ok(WireMessage::ClusterResponse(view))) => {
            let peer = view
                .nodes
                .into_iter()
                .find(|p| p.addr == view.this_node)
                .context("missing worker identity")?;
            let s = &peer.status;
            Ok((
                format!(
                    "{} {} {} sessions {}",
                    if s.host.pressure().is_some() {
                        "busy"
                    } else {
                        "ready"
                    },
                    s.version.as_deref().unwrap_or("unknown"),
                    s.active_sessions,
                    s.detected_engines.join(", ")
                ),
                peer,
            ))
        }
        _ => bail!("unexpected status response"),
    }
}

async fn watch(
    dir: PathBuf,
    w: Worker,
    mut quit: tokio::sync::oneshot::Receiver<()>,
    router: SharedRouter,
) {
    let update = |value| {
        router
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .update(w.address(), value)
    };
    let socket = w.socket(&dir);
    let file = dir.join(format!("{}.status", w.id));
    let mut backoff = 1;
    loop {
        let _ = fs::remove_file(&socket);
        let _ = fs::write(&file, "starting");
        match command(&dir, &w).and_then(|mut c| Ok(c.spawn()?)) {
            Err(e) => eprintln!("{}: {e}", w.name),
            Ok(mut child) => {
                let mut interval = tokio::time::interval(Duration::from_secs(5));
                let mut starting = true;
                loop {
                    tokio::select! {
                        _=&mut quit=>{
                            update(None);
                            shutdown(&mut child).await;
                            let _=fs::remove_file(&socket);
                            let _=fs::remove_file(&file);
                            return;
                        }
                        _=child.wait()=>break,
                        _=interval.tick()=>{
                            let state=match timeout(Duration::from_secs(2),status(&socket)).await {
                                Ok(Ok((s,peer)))=>{backoff=1;starting=false;update(Some(peer));s}
                                _ if starting => {
                                    interval.reset_after(Duration::from_secs(1));
                                    "starting".to_string()
                                }
                                _=>{update(None);"unavailable".to_string()},
                            };
                            let _=fs::write(&file,state);
                        }
                    }
                }
            }
        }
        update(None);
        let _ = fs::write(&file, "reconnecting");
        tokio::select! {_=&mut quit=>break,_=sleep(Duration::from_secs(backoff))=>{}}
        backoff = (backoff * 2).min(30);
    }
    let _ = fs::remove_file(socket);
    let _ = fs::remove_file(file);
}

pub(super) async fn serve(dir: &Path) -> Result<()> {
    let lock = fs::File::create(dir.join("serve.lock"))?;
    lock.try_lock().context("coordinator already running")?;
    let path = dir.join("control.sock");
    let _ = fs::remove_file(&path);
    let control = UnixListener::bind(&path)?;
    let router = SharedRouter::default();
    let mut tasks = BTreeMap::<
        u16,
        (
            Worker,
            tokio::sync::oneshot::Sender<()>,
            tokio::task::JoinHandle<()>,
        ),
    >::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let reply = loop {
        tokio::select! {
            _=tokio::signal::ctrl_c()=>break None,
            _=term.recv()=>break None,
            accepted=control.accept()=>{
                let (mut client,_)=accepted?;
                let mut buf=[0;4];
                if let Ok(Ok(_))=timeout(Duration::from_millis(500),client.read_exact(&mut buf)).await {
                    if &buf==b"stop" {break Some(client)}
                    if &buf==b"pick" {
                        let cache=router.clone();
                        tokio::spawn(async move {
                            let _=timeout(Duration::from_secs(1),prod_code_mcp::cluster::coordinator::answer(client,cache)).await;
                        });
                    }
                }
            }
            _=tick.tick()=>{
                let workers=read(dir)?;
                let ended:Vec<_>=tasks.iter().filter(|(_, (w,_,task))|!workers.contains(w)||task.is_finished()).map(|(id,_)|*id).collect();
                for id in ended {
                    if let Some((_,stop,task))=tasks.remove(&id){
                        let _=stop.send(());
                        let _=task.await;
                    }
                }
                for w in workers {
                    tasks.entry(w.id).or_insert_with(||{
                        let (tx,rx)=tokio::sync::oneshot::channel();
                        let task=tokio::spawn(watch(dir.to_owned(),w.clone(),rx,router.clone()));
                        (w,tx,task)
                    });
                }
            }
        }
    };
    let stopping = tasks.into_values().map(|(_, stop, task)| {
        let _ = stop.send(());
        task
    });
    let _ = futures_util::future::join_all(stopping).await;
    fs::remove_file(path)?;
    drop(control);
    drop(lock);
    if let Some(mut client) = reply {
        client.write_all(b"ok").await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn worker_shutdown_signals_its_probe_processes() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("sh");
        cmd.as_std_mut().process_group(0);
        let mut child=cmd.current_dir(dir.path()).kill_on_drop(true)
            .args(["-c", "trap 'wait; exit' TERM; (trap 'touch stopped; exit' TERM; touch started; while :; do sleep 1; done) & wait"])
            .spawn().unwrap();
        timeout(Duration::from_secs(4), async {
            while !dir.path().join("started").exists() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        shutdown(&mut child).await;
        assert!(dir.path().join("stopped").exists());
    }
}
