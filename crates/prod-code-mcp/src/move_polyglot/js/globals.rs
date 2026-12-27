/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The names that are there without an import, and the modules that bring the same things.

/// What JavaScript, TypeScript, Node and the browsers have by themselves.
const NAMES: &str = " AbortController AbortSignal AggregateError Animation Array ArrayBuffer ArrayLike \
    Atomics Audio Awaited BigInt Blob Boolean BroadcastChannel Buffer Cache CacheStorage Capitalize \
    ClipboardItem CloseEvent Comment CompressionStream Crypto CryptoKey CustomEvent DOMException DOMRect \
    DataTransfer DataView Date DecompressionStream Document DocumentFragment DragEvent Element Error \
    ErrorEvent Event EventSource EventTarget Exclude Extract File FileList FileReader \
    FinalizationRegistry Float32Array Float64Array FocusEvent FontFace FormData Function Gamepad \
    Generator HTMLElement Headers History IDBDatabase Image ImageBitmap ImageData InstanceType \
    IntersectionObserver Intl Iterable Iterator JSON KeyboardEvent Location Lock Lowercase Map Math \
    MediaRecorder MediaStream MessageChannel MessageEvent MessagePort MouseEvent MutationObserver \
    Navigator Node NodeList NoInfer NonNullable Notification Number Object Omit Option Parameters Partial \
    Path2D PaymentRequest Performance PerformanceObserver Pick Plugin PointerEvent ProgressEvent Promise \
    PromiseLike PropertyKey Proxy Range RangeError ReadableStream Readonly ReadonlyArray ReadonlyMap \
    ReadonlySet Record ReferenceError Reflect RegExp Report Request Required ResizeObserver Response \
    ReturnType SVGElement Screen Selection ServiceWorker Set SharedArrayBuffer SharedWorker Storage \
    StorageEvent String SubtleCrypto Symbol SyntaxError Text TextDecoder TextEncoder ThisType Touch \
    TouchEvent TransformStream TypeError URIError URL URLSearchParams Uint8Array Uncapitalize Uppercase \
    WeakMap WeakRef WeakSet WebAssembly WebSocket WheelEvent Worker WritableStream XMLHttpRequest \
    addEventListener alert atob blur btoa caches cancelAnimationFrame cancelIdleCallback clearImmediate \
    clearInterval clearTimeout close confirm console createImageBitmap crypto customElements \
    decodeURIComponent devicePixelRatio dispatchEvent document encodeURIComponent escape eval event fetch \
    find focus frames getComputedStyle getSelection global globalThis history indexedDB innerHeight \
    innerWidth isFinite isNaN localStorage location matchMedia moveBy moveTo name navigator open opener \
    origin parent parseFloat parseInt performance postMessage print process prompt queueMicrotask \
    removeEventListener reportError requestAnimationFrame requestIdleCallback require resizeBy resizeTo \
    screen scroll scrollBy scrollTo scrollX scrollY self sessionStorage setImmediate setInterval \
    setTimeout speechSynthesis status stop structuredClone top unescape window ";

pub(super) fn is_global(name: &str) -> bool {
    NAMES.contains(&format!(" {name} "))
}

/// The modules of Node, which can be named without `node:`.
const OF_NODE: &str = " assert async_hooks buffer child_process cluster console constants crypto dgram \
    diagnostics_channel dns events fs http http2 https inspector module net os path perf_hooks process \
    punycode querystring readline repl stream string_decoder timers tls trace_events tty url util v8 vm \
    wasi worker_threads zlib ";

/// Whether `import x from` and `import * as x from` bring the same of `module`. A package can have a
/// default export beside the others: `api.get` is there by the one and not by the other.
pub(super) fn is_one_thing(module: &str) -> bool {
    let name = module.trim_start_matches("node:");
    let first = name.split('/').next().unwrap_or(name);
    OF_NODE.contains(&format!(" {first} ")) || ["react", "react-dom"].contains(&first)
}

/// Whether the export `entry` of `module` is what every file has as `name` without an import:
/// `import process from "node:process"`.
pub(super) fn is_global_of(module: &str, entry: &str, name: &str) -> bool {
    let names: &[&str] = match module.trim_start_matches("node:") {
        "process" => return name == "process",
        "console" => return name == "console",
        "crypto" => return name == "crypto" && entry == "webcrypto",
        "buffer" => &["Buffer", "Blob", "File", "atob", "btoa"],
        "events" => &["EventTarget"],
        "perf_hooks" => &["performance", "PerformanceObserver"],
        "stream/web" => &[
            "CompressionStream",
            "DecompressionStream",
            "ReadableStream",
            "TransformStream",
            "WritableStream",
        ],
        "timers" => &[
            "clearImmediate",
            "clearInterval",
            "clearTimeout",
            "setImmediate",
            "setInterval",
            "setTimeout",
        ],
        "url" => &["URL", "URLSearchParams"],
        "util" => &["TextDecoder", "TextEncoder"],
        "worker_threads" => &["BroadcastChannel", "MessageChannel", "MessagePort"],
        _ => &[],
    };
    entry == name && names.contains(&name)
}
