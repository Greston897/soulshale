//! `updates.auto-update`: downloads a release for this platform, verifies it against the
//! release's `SHA256SUMS` and puts it next to the server program as `<name>.new`, where the
//! next start or restart picks it up (`soulshale` swaps it in, keeping `<name>.old`). A
//! single program gets the release's bare binary; a Linux archive install (`soulshale-gnu`,
//! `soulshale-x86-64-v3` next to it) gets every build of the release archive.

use soulshale_platform::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};
use soulshale_net::handover;

use super::version::Release;

/// Largest file downloaded.
const MAX_FILE: u64 = 1 << 30;
/// Largest `SHA256SUMS` read.
const MAX_SUMS: u64 = 1 << 20;
/// The builds a Linux release archive holds next to `soulshale`.
const SIBLINGS: [&str; 2] = ["soulshale-gnu", "soulshale-x86-64-v3"];

/// Downloads `release` unless it already waits as `<program>.new`.
pub(super) fn update(release: &Release) {
    let Some(program) = handover::program() else {
        log::warn!("Cannot update automatically: the server program's path is unknown");
        return;
    };
    let new = handover::new_program(&program);
    if waiting(&new, release) {
        return;
    }
    match fetch(release, &program) {
        Ok(()) => {
            let when = if handover::SUPPORTED {
                "on the next restart, or now with /soulshale restart update"
            } else {
                "on the next start"
            };
            log::info!(
                "Soulshale {} is downloaded and checked ({}); it is used {when}",
                release.version_text,
                new.display()
            );
        }
        Err(e) => log::warn!("Cannot download Soulshale {}: {e}", release.version_text),
    }
}

/// `new` exists and is `release`.
fn waiting(new: &Path, release: &Release) -> bool {
    new.is_file()
        && handover::check(new).is_ok_and(|checked| {
            checked.version.split_whitespace().nth(1) == Some(release.version_text.as_str())
        })
}

fn fetch(release: &Release, program: &Path) -> Result<(), String> {
    let dir = program
        .parent()
        .ok_or("the server program's folder is unknown")?;
    let stem = format!(
        "soulshale-{}-mc{}-{}-{}",
        release.version_text,
        release.minecraft_text,
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let siblings: Vec<&str> = SIBLINGS
        .into_iter()
        .filter(|name| dir.join(name).is_file())
        .collect();
    let archive = cfg!(target_os = "linux") && !siblings.is_empty();
    let asset = if archive {
        format!("{stem}.tar.xz")
    } else if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem
    };
    if !archive && !release_build() {
        return Err(format!(
            "this server program is not the release's {asset}; replace it yourself"
        ));
    }
    let url = release
        .asset(&asset)
        .ok_or_else(|| format!("the release has no {asset}"))?;
    let sums = release
        .asset("SHA256SUMS")
        .ok_or("the release has no SHA256SUMS")?;
    let expected = checksum(sums, &asset)?;
    log::info!("Downloading Soulshale {} ({asset})", release.version_text);
    let part = dir.join(format!("{asset}.part"));
    let result = download(url, &part).and_then(|got| {
        if got != expected {
            return Err(format!(
                "{asset} does not match its checksum (SHA-256 {got}, SHA256SUMS {expected})"
            ));
        }
        if archive {
            unpack(&part, dir, program, &siblings)
        } else {
            let new = handover::new_program(program);
            handover::keep_access(program, &part);
            fs::rename(&part, &new).map_err(|e| format!("{}: {e}", new.display()))
        }
    });
    let _ = fs::remove_file(&part);
    result?;
    let new = handover::new_program(program);
    if let Err(e) = handover::check(&new) {
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    Ok(())
}

/// This program is the bare binary of its platform's release: on Linux the static baseline
/// build (the glibc and x86-64-v3 builds come only in the archive).
fn release_build() -> bool {
    !cfg!(target_os = "linux") || (cfg!(target_env = "musl") && !cfg!(target_feature = "avx2"))
}

/// The checksum (hex) `SHA256SUMS` at `url` gives for `name`.
fn checksum(url: &str, name: &str) -> Result<String, String> {
    let sums = super::agent(Duration::from_secs(15))
        .get(url)
        .call()
        .map_err(|e| format!("SHA256SUMS: {e}"))?
        .into_body()
        .into_with_config()
        .limit(MAX_SUMS)
        .read_to_string()
        .map_err(|e| format!("SHA256SUMS: {e}"))?;
    sums.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim_start().trim_start_matches('*') == name)
        .map(|(hash, _)| hash.to_ascii_lowercase())
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| format!("SHA256SUMS names no checksum of {name}"))
}

/// Downloads `url` to `to`; returns its SHA-256 (hex).
fn download(url: &str, to: &Path) -> Result<String, String> {
    let mut file = std::io::BufWriter::with_capacity(
        256 * 1024,
        fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?,
    );
    let mut body = super::agent(Duration::from_secs(60))
        .get(url)
        .call()
        .map_err(|e| e.to_string())?
        .into_body()
        .into_with_config()
        .limit(MAX_FILE)
        .reader();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = body.read(&mut buf).map_err(|e| e.to_string())?;
        let Some(chunk) = buf.get(..n).filter(|c| !c.is_empty()) else {
            break;
        };
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|e| format!("{}: {e}", to.display()))?;
    }
    file.flush().map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut hex, b| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
            hex
        }))
}

/// Unpacks the builds of the release archive `archive` that `dir` holds (`soulshale` and
/// `siblings`) as `<name>.new`; `program` must be one of them.
#[cfg(target_os = "linux")]
fn unpack(archive: &Path, dir: &Path, program: &Path, siblings: &[&str]) -> Result<(), String> {
    /// The program's name in the release archives.
    const BASE: &str = "soulshale";
    let mut names: Vec<&str> = siblings.to_vec();
    if dir.join(BASE).is_file() {
        names.push(BASE);
    }
    if !program
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| names.contains(&n))
    {
        return Err(format!(
            "{} is not one of the archive's programs; replace it yourself",
            program.display()
        ));
    }
    let file = fs::File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let (reader, mut writer) = std::io::pipe().map_err(|e| e.to_string())?;
    let unxz = soulshale_platform::thread::named("Update unpack".to_owned())
        .spawn(move || {
            let mut input = std::io::BufReader::new(file);
            lzma_rs::xz_decompress(&mut input, &mut writer).map_err(|e| e.to_string())
        })
        .map_err(|e| e.to_string())?;
    let mut reader = reader;
    let written = extract(&mut reader, dir, &names);
    // Read to the end so the decoder finishes (and checks the archive's own checksum).
    let drained = written
        .as_ref()
        .ok()
        .map(|_| std::io::copy(&mut reader, &mut std::io::sink()));
    drop(reader);
    let unxz_result = unxz
        .join()
        .unwrap_or_else(|_| Err("the unpacking thread panicked".to_owned()));
    let result = written.and_then(|written| {
        if let Some(Err(e)) = drained {
            return Err(e.to_string());
        }
        unxz_result?;
        if written.len() != names.len() {
            return Err(format!("the archive lacks one of {}", names.join(", ")));
        }
        Ok(written)
    });
    for name in &names {
        let part = dir.join(format!("{name}.new.part"));
        if result.is_ok() {
            let new = dir.join(format!("{name}.new"));
            fs::rename(&part, &new).map_err(|e| format!("{}: {e}", new.display()))?;
        } else {
            let _ = fs::remove_file(part);
        }
    }
    result.map(|_| ())
}

#[cfg(not(target_os = "linux"))]
fn unpack(_archive: &Path, _dir: &Path, _program: &Path, _siblings: &[&str]) -> Result<(), String> {
    Err("release archives are unpacked only on Linux".to_owned())
}

/// Writes the files of the tar stream `tar` named in `names` to `<dir>/<name>.new.part`;
/// returns the names written.
#[cfg(target_os = "linux")]
fn extract(tar: &mut impl Read, dir: &Path, names: &[&str]) -> Result<Vec<String>, String> {
    let mut written = Vec::new();
    let mut archive = tar::Archive::new(tar);
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(|e| e.to_string())?;
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| names.contains(n))
            .map(str::to_owned)
        else {
            continue;
        };
        if written.contains(&name) {
            continue;
        }
        let part = dir.join(format!("{name}.new.part"));
        let mut out = fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", part.display()))?;
        out.sync_all()
            .map_err(|e| format!("{}: {e}", part.display()))?;
        handover::keep_access(&dir.join(&name), &part);
        written.push(name);
    }
    Ok(written)
}
