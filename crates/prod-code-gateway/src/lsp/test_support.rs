/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_engine_generic::{GenericLspConfig, GenericLspEngine};
use serde_json::Value;
use std::path::Path;

/// A framed local server with explicit answers and an ordered notification transcript. An
/// answer given as a JSON array is a sequence: one element per request, the last repeating.
pub(crate) async fn server(root: &Path, responses: Value) -> GenericLspEngine {
    GenericLspEngine::spawn(
        root,
        GenericLspConfig {
            command: "python3".into(),
            args: scripted_server_args(root, responses),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

/// The scripted server started as Rust Intelligence: its command is an executable named `ridx`
/// that runs it, which is how the gateway tells a ridx configuration from another server.
#[cfg(unix)]
pub(crate) async fn ridx_server(root: &Path) -> GenericLspEngine {
    ridx_server_answering(root, serde_json::json!({}), Default::default()).await
}

/// [`ridx_server`] with its answers, and the settings of its engine. An `initialize` answer
/// replaces the capabilities, and `<method>@started` answers a method once the server has been
/// told of a changed workspace folder.
#[cfg(unix)]
pub(crate) async fn ridx_server_answering(
    root: &Path,
    responses: Value,
    settings: GenericLspConfig,
) -> GenericLspEngine {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join(".scripted-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ridx = bin.join("ridx");
    std::fs::write(&ridx, "#!/bin/sh\nexec python3 \"$@\"\n").unwrap();
    std::fs::set_permissions(&ridx, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = GenericLspConfig {
        command: ridx.to_string_lossy().into_owned(),
        args: scripted_server_args(root, responses),
        ..settings
    };
    assert!(config.is_ridx(), "{}", config.command);
    GenericLspEngine::spawn(root, config).await.unwrap()
}

/// The arguments that run the scripted server under `python3`: its script and its answers,
/// written under `root`. The notifications it received are answered to `test/events`.
pub(crate) fn scripted_server_args(root: &Path, responses: Value) -> Vec<String> {
    let script = root.join("scripted-server.py");
    let answers = root.join("answers.json");
    std::fs::write(&answers, responses.to_string()).unwrap();
    std::fs::write(&script, r#"import json, sys
answers = json.load(open(sys.argv[1]))
events = []
started = False
def send(value):
    body = json.dumps(value).encode()
    sys.stdout.buffer.write(b'Content-Length: %d\r\n\r\n' % len(body) + body)
    sys.stdout.buffer.flush()
while True:
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line: sys.exit(0)
        if not line.strip(): break
        if line.lower().startswith(b'content-length:'): length = int(line.split(b':',1)[1])
    msg = json.loads(sys.stdin.buffer.read(length))
    method = msg.get('method', '')
    if 'id' not in msg:
        events.append({'method':method, 'params':msg.get('params')})
        if method == 'workspace/didChangeWorkspaceFolders': started = True
        continue
    if method == 'initialize':
        answer = answers.get('initialize', {'result':{'capabilities':{'diagnosticProvider':{'interFileDependencies':False,'workspaceDiagnostics':False}}}})
    elif method == 'test/events': answer = {'result':events}
    else:
        if isinstance(answers.get(method), dict) and answers[method].get('hang'): continue
        answer = answers.get(method + '@started' if started and method + '@started' in answers else method, {'result':None})
        # A list is a sequence of answers, one per request; the last one repeats.
        if isinstance(answer, list): answer = answer.pop(0) if len(answer) > 1 else answer[0]
    send(dict({'jsonrpc':'2.0','id':msg['id']}, **answer))
"#).unwrap();
    vec![
        script.to_string_lossy().into_owned(),
        answers.to_string_lossy().into_owned(),
    ]
}
