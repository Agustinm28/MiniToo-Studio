//! Start with the session: an entry in `~/.config/autostart`, hidden to the tray. The same file as
//! that of `packaging/install-desktop.sh --autostart`.

use std::path::PathBuf;

fn file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("autostart/minitoo-studio.desktop"))
}

/// Whether the entry exists and is not switched off.
pub fn enabled() -> bool {
    file().and_then(|f| std::fs::read_to_string(f).ok()).is_some_and(|t| is_on(&t))
}

fn is_on(entry: &str) -> bool {
    !entry.lines().map(|l| l.replace(' ', "").to_lowercase()).any(|l| l == "hidden=true" || l == "x-gnome-autostart-enabled=false")
}

pub fn set(on: bool) -> std::io::Result<()> {
    let file = file().ok_or(std::io::ErrorKind::NotFound)?;
    if on {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        return std::fs::write(file, entry(&program()?));
    }
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// An AppImage runs from a mount that is gone the next time.
fn program() -> std::io::Result<String> {
    match std::env::var("APPIMAGE") {
        Ok(p) => Ok(p),
        Err(_) => Ok(std::env::current_exe()?.to_string_lossy().trim_end_matches(" (deleted)").to_string()),
    }
}

fn entry(program: &str) -> String {
    // the value of a key is unescaped once more before the command line is
    let mut quoted = String::new();
    for c in program.chars() {
        match c {
            '"' | '`' | '$' => quoted.extend(['\\', '\\', c]),
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    format!("[Desktop Entry]\nType=Application\nName=MiniToo Studio\nExec=\"{quoted}\" --hidden\nIcon=minitoo-studio\nTerminal=false\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_an_entry() {
        let e = entry("/home/me/My Apps/100% $x/minitoo-studio");
        assert!(e.contains("\nExec=\"/home/me/My Apps/100%% \\\\$x/minitoo-studio\" --hidden\n"), "{e}");
        assert!(is_on(&e));
        assert!(!is_on(&(e + "Hidden = true\n")));
    }
}
