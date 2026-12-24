//! The system's name and architecture, read at run time.

/// `x86_64`, `aarch64`: as in the cards.
pub fn arch_name() -> &'static str {
    std::env::consts::ARCH
}

/// "Windows 11", "Debian 13": short, for a table.
pub fn os_name() -> String {
    #[cfg(windows)]
    {
        windows_name()
    }
    #[cfg(not(windows))]
    {
        std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| from_os_release(&t))
            .unwrap_or_else(|| std::env::consts::OS.to_string())
    }
}

/// `NAME` without "GNU/Linux" and the like, then `VERSION_ID`.
#[cfg_attr(windows, allow(dead_code))]
fn from_os_release(text: &str) -> Option<String> {
    let get = |key: &str| {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.trim().trim_matches(['"', '\'']).to_string())
            .filter(|v| !v.is_empty())
    };
    let Some(name) = get("NAME") else {
        return get("PRETTY_NAME");
    };
    let name = name.trim_end_matches(" GNU/Linux");
    let name = name.trim_end_matches(" Linux");
    Some(match get("VERSION_ID") {
        Some(v) => format!("{name} {v}"),
        None => name.to_string(),
    })
}

#[cfg(windows)]
fn windows_name() -> String {
    /// `OSVERSIONINFOW`.
    #[repr(C)]
    struct Info {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut Info) -> i32;
    }
    let mut i = Info {
        size: std::mem::size_of::<Info>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        csd: [0; 128],
    };
    // SAFETY: the structure is the one the call fills, with its size set.
    if unsafe { RtlGetVersion(&mut i) } != 0 {
        return "Windows".into();
    }
    // Windows 11 still says major version 10; the build number tells them apart.
    match (i.major, i.build) {
        (10, b) if b >= 22000 => "Windows 11".into(),
        (m, _) => format!("Windows {m}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let deb = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nNAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"\n";
        assert_eq!(from_os_release(deb).as_deref(), Some("Debian 13"));
        assert_eq!(
            from_os_release("PRETTY_NAME=Something").as_deref(),
            Some("Something")
        );
        assert_eq!(from_os_release(""), None);
        assert!(!os_name().is_empty());
    }
}
