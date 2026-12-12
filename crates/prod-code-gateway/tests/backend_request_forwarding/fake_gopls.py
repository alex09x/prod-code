#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
#
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
import json
import os
import sys

log = open(os.environ["FAKE_GOPLS_LOG"], "a", buffering=1)

def read_frame():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line == b"\r\n":
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    return json.loads(sys.stdin.buffer.read(length))

def write_raw(body):
    encoded = body.encode()
    sys.stdout.buffer.write(b"Content-Length: " + str(len(encoded)).encode() + b"\r\n\r\n" + encoded)
    sys.stdout.buffer.flush()

def write(value):
    write_raw(json.dumps(value, separators=(",", ":")))

while True:
    message = read_frame()
    if message is None:
        break
    log.write(json.dumps(message, separators=(",", ":")) + "\n")
    if message.get("method") == "initialize":
        if message.get("params", {}).get("processId") is not None:
            write_raw("not json")
            break
        write({"jsonrpc":"2.0", "id":message["id"], "result":{"capabilities":{}}})
    elif message.get("method") == "test/trigger":
        write({"jsonrpc":"2.0", "id":700, "method":"window/workDoneProgress/create", "params":{}})
        write({"jsonrpc":"2.0", "id":"capability", "method":"client/registerCapability", "params":{}})
        write({"jsonrpc":"2.0", "id":19, "method":"workspace/configuration", "params":{"items":[{}]}})
        write({"jsonrpc":"2.0", "method":"window/logMessage", "params":{"type":3, "message":"notice"}})
        write_raw('{"jsonrpc":"2.0","method":"window/logMessage","params":')
        write({"jsonrpc":"2.0", "method":"window/workDoneProgress/create", "params":{}})
        write({"jsonrpc":"2.0", "id":None, "method":"client/registerCapability", "params":{}})
        write({"jsonrpc":"2.0", "id":"unknown", "method":"workspace/unknown", "params":{}})
        write({"jsonrpc":"2.0", "id":700, "result":{"from":"fake"}})
    elif message.get("method") in ("textDocument/diagnostic", "textDocument/hover"):
        case = message.get("params", {}).get("case")
        if case == "error":
            write({"jsonrpc":"2.0", "id":message["id"], "error":{"code":-32603, "message":"boom"}})
        elif case == "unchanged":
            write({"jsonrpc":"2.0", "id":message["id"], "result":{"kind":"unchanged", "resultId":"1"}})
        elif case == "no-items":
            write({"jsonrpc":"2.0", "id":message["id"], "result":{"kind":""}})
        else:
            write({"jsonrpc":"2.0", "id":message["id"], "result":{"kind":"", "items":[]}})
