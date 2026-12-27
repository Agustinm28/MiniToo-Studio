//! Tells the app its version and commit, and puts the icon and the version in the Windows
//! executable, as a compiled resource that the MSVC linker takes as it is.

use std::{env, fs, path::Path, process::Command};

const ICON: &str = "assets/minitoo-studio.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    // the systems with all the desktop integrations
    println!("cargo:rustc-check-cfg=cfg(desktop)");
    if env::var("CARGO_CFG_TARGET_OS").is_ok_and(|v| v == "windows" || v == "linux") {
        println!("cargo:rustc-cfg=desktop");
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    println!("cargo:rustc-env=MINITOO_VERSION={version}{}", commit().map(|c| format!(" · {c}")).unwrap_or_default());
    let is = |key: &str, value: &str| env::var(key).is_ok_and(|v| v == value);
    if is("CARGO_CFG_TARGET_OS", "windows") && is("CARGO_CFG_TARGET_ENV", "msvc") {
        let res = Path::new(&env::var("OUT_DIR").unwrap()).join("app.res");
        let mut all = resource(&fs::read(ICON).unwrap());
        entry(&mut all, 16, 1, &version_info(&version));
        fs::write(&res, all).unwrap();
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8(out.stdout).ok()?.trim().to_string())
}

/// The commit this is built from, with a `+` if files have changed since; `None` without git.
fn commit() -> Option<String> {
    let hash = git(&["rev-parse", "--short", "HEAD"])?;
    let log = git(&["rev-parse", "--git-path", "logs/HEAD"]).filter(|p| Path::new(p).exists());
    for path in ["src", "locales", "assets", "Cargo.toml"].into_iter().chain(log.as_deref()) {
        println!("cargo:rerun-if-changed={path}");
    }
    let changed = !git(&["status", "--porcelain"])?.is_empty();
    Some(if changed { hash + "+" } else { hash })
}

/// A `VS_VERSIONINFO`, for the properties of the file.
fn version_info(version: &str) -> Vec<u8> {
    let mut n = version.split(['.', '-', '+']).map(|p| p.parse::<u16>().unwrap_or(0));
    let mut next = || n.next().unwrap_or(0) as u32;
    let (high, low) = (next() << 16 | next(), next() << 16);
    // signature, its version, file and product version, mask, flags, Windows, application
    let fixed = [0xfeef04bd, 0x10000, high, low, high, low, 0x3f, 0, 0x40004, 1, 0, 0, 0];
    let fixed: Vec<u8> = fixed.into_iter().flat_map(u32::to_le_bytes).collect();
    let texts = [("FileDescription", "MiniToo Studio"), ("ProductName", "MiniToo Studio"), ("FileVersion", version), ("ProductVersion", version)];
    let texts: Vec<Vec<u8>> = texts.iter().map(|(key, text)| block(key, 1, &wide(text), text.len() + 1, &[])).collect();
    let table = block("StringFileInfo", 1, &[], 0, &[block("000004b0", 1, &[], 0, &texts)]);
    // no language, UTF-16
    let codes = block("VarFileInfo", 1, &[], 0, &[block("Translation", 0, &[0, 0, 0xb0, 4], 4, &[])]);
    block("VS_VERSION_INFO", 0, &fixed, fixed.len(), &[table, codes])
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// `count`: length of the value, in letters if it is a text (`kind` 1).
fn block(key: &str, kind: u16, value: &[u8], count: usize, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = [0, count as u16, kind].map(u16::to_le_bytes).concat();
    out.extend(wide(key));
    for part in std::iter::once(value).chain(children.iter().map(Vec::as_slice)) {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(part);
    }
    let length = out.len() as u16;
    out[..2].copy_from_slice(&length.to_le_bytes());
    out
}

/// Every image of the `.ico` as an `RT_ICON`, and the `RT_GROUP_ICON` that lists them.
fn resource(ico: &[u8]) -> Vec<u8> {
    let number = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;
    let mut out = Vec::new();
    entry(&mut out, 0, 0, &[]); // how a 32-bit resource file starts
    let mut group = ico[..6].to_vec();
    for i in 0..u16::from_le_bytes([ico[4], ico[5]]) {
        let at = 6 + 16 * i as usize;
        let (size, start) = (number(at + 8), number(at + 12));
        entry(&mut out, 3, i + 1, &ico[start..start + size]);
        // the same entry, with the number of the resource in place of the offset
        group.extend(&ico[at..at + 12]);
        group.extend((i + 1).to_le_bytes());
    }
    entry(&mut out, 14, 1, &group);
    out
}

fn entry(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // of this header
    for id in [kind, name] {
        out.extend([0xff, 0xff]);
        out.extend(id.to_le_bytes());
    }
    out.extend([0; 16]); // version, flags, language
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
