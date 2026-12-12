//! `cargo xtask web`: builds the web shell (`soulshale-web` for `wasm32-wasip1-threads` and
//! its JavaScript host) into `target/web/`, serves it locally with the headers its threads need,
//! and runs the host's smoke test under Node.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::Result;

const TARGET: &str = "wasm32-wasip1-threads";
/// The host's files copied next to the module.
const HOST_FILES: [&str; 11] = [
    "index.html",
    "style.css",
    "app.js",
    "host.js",
    "kernel.js",
    "thread.js",
    "wasi.js",
    "zip.js",
    "storage-opfs.js",
    "storage-node.js",
    "package.json",
];

/// `web [--serve <addr>] [--smoke <server folder>]`.
pub fn run(root: &Path, args: &[&str]) -> Result<()> {
    let mut serve = None;
    let mut smoke = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match *arg {
            "--serve" => serve = Some(it.next().copied().unwrap_or("127.0.0.1:8080")),
            "--smoke" => smoke = Some(*it.next().ok_or("--smoke needs a server folder")?),
            other => return Err(format!("web: unknown argument {other}")),
        }
    }
    let out = build(root)?;
    println!("web: the page is in {}", out.display());
    if let Some(folder) = smoke {
        let status = Command::new("node")
            .arg(root.join("crates/soulshale-web/web/test/smoke.mjs"))
            .arg(out.join("soulshale-web.wasm"))
            .arg(folder)
            .status()
            .map_err(|e| format!("node: {e}"))?;
        if !status.success() {
            return Err(format!("web: the smoke test failed ({status})"));
        }
    }
    if let Some(addr) = serve {
        serve_dir(&out, addr)?;
    }
    Ok(())
}

/// Builds the module with the WASI SDK (`WASI_SDK_PATH`) and copies the page next to it.
fn build(root: &Path) -> Result<PathBuf> {
    let sdk = std::env::var_os("WASI_SDK_PATH")
        .map(PathBuf::from)
        .ok_or("web: set WASI_SDK_PATH to the WASI SDK (wasi-sdk-34 or newer)")?;
    let sysroot = sdk.join("share/wasi-sysroot");
    let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()))
        .current_dir(root)
        .args(["build", "--locked", "--profile", "web", "--target", TARGET])
        .args(["-p", "soulshale-web"])
        .env("CC_wasm32_wasip1_threads", sdk.join("bin/clang"))
        .env("AR_wasm32_wasip1_threads", sdk.join("bin/llvm-ar"))
        .env(
            "CFLAGS_wasm32_wasip1_threads",
            format!("--sysroot={} -pthread", sysroot.display()),
        )
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if !status.success() {
        return Err(format!("web: the build failed ({status})"));
    }
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let out = target.join("web");
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let module = target.join(TARGET).join("web/soulshale-web.wasm");
    copy(&module, &out.join("soulshale-web.wasm"))?;
    let host = root.join("crates/soulshale-web/web");
    for name in HOST_FILES {
        copy(&host.join(name), &out.join(name))?;
    }
    Ok(out)
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
}

/// Serves `dir` on `addr` with cross-origin isolation (the threads need `SharedArrayBuffer`).
fn serve_dir(dir: &Path, addr: &str) -> Result<()> {
    let listener = TcpListener::bind(addr).map_err(|e| format!("{addr}: {e}"))?;
    println!("web: serving http://{addr}/ (Ctrl-C ends)");
    for stream in listener.incoming().flatten() {
        let dir = dir.to_owned();
        std::thread::spawn(move || {
            let _ = answer(&dir, stream);
        });
    }
    Ok(())
}

fn answer(dir: &Path, mut stream: TcpStream) -> std::io::Result<()> {
    let mut request = String::new();
    BufReader::new(&stream).read_line(&mut request)?;
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let path = path
        .split('?')
        .next()
        .unwrap_or("/")
        .trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let file = (!path.contains("..")).then(|| dir.join(path));
    let Some(body) = file.as_ref().and_then(|f| std::fs::read(f).ok()) else {
        return stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
    };
    let kind = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\n\
         Cache-Control: no-cache\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&body)
}
