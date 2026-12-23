//! Puts the icon in the Windows executable, as a compiled resource that the MSVC linker takes as it is.

use std::{env, fs, path::Path};

const ICON: &str = "assets/minitoo-studio.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    let is = |key: &str, value: &str| env::var(key).is_ok_and(|v| v == value);
    if is("CARGO_CFG_TARGET_OS", "windows") && is("CARGO_CFG_TARGET_ENV", "msvc") {
        let res = Path::new(&env::var("OUT_DIR").unwrap()).join("icon.res");
        fs::write(&res, resource(&fs::read(ICON).unwrap())).unwrap();
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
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
