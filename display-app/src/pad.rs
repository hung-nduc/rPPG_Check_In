//! The game controller's D-pad under WebKitGTK. The kiosk's 8BitDo Ultimate 2C reports its D-pad
//! as a "hat" axis, which WebKit ignores unless libmanette has a mapping that turns it into
//! buttons, and libmanette's own list does not know this model. libmanette also reads
//! `~/.config/libmanette/gamecontrollerdb`, so the app adds the mapping there before the first
//! window opens. Nothing else in that file is touched.

use std::path::Path;

/// SDL ids (bus, vendor 2dc8, product 310a, version) of the 8BitDo Ultimate 2C's receiver; the
/// version is the firmware's.
const IDS: [&str; 2] = [
    "03000000c82d00000a31000014010000",
    "03000000c82d00000a31000011010000",
];
/// The layout of the Linux `xpad` driver.
const LAYOUT: &str = "8BitDo Ultimate 2C Wireless Controller,a:b0,b:b1,x:b2,y:b3,back:b6,start:b7,\
guide:b8,leftshoulder:b4,rightshoulder:b5,leftstick:b9,rightstick:b10,leftx:a0,lefty:a1,\
rightx:a3,righty:a4,lefttrigger:a2,righttrigger:a5,dpup:h0.1,dpright:h0.2,dpdown:h0.4,\
dpleft:h0.8,platform:Linux,";

/// The file with the missing mappings added, or None when it has them all (an existing line for
/// the same id wins).
fn with_mappings(old: &str) -> Option<String> {
    let mut out = old.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let before = out.len();
    for id in IDS {
        if !old.lines().any(|l| l.starts_with(id)) {
            out.push_str(&format!("{id},{LAYOUT}\n"));
        }
    }
    (out.len() > before).then_some(out)
}

/// Adds the mappings below the user's configuration directory.
pub fn install(config_dir: &Path) -> std::io::Result<()> {
    let file = config_dir.join("libmanette").join("gamecontrollerdb");
    let old = match std::fs::read_to_string(&file) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if let Some(new) = with_mappings(&old) {
        std::fs::create_dir_all(config_dir.join("libmanette"))?;
        std::fs::write(&file, new)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mappings_are_added_once_and_other_lines_stay() {
        let a = with_mappings("").unwrap();
        assert_eq!(a.lines().count(), IDS.len());
        assert!(
            a.lines()
                .all(|l| l.contains(",dpup:h0.1,") && l.contains(",a:b0,"))
        );
        assert!(with_mappings(&a).is_none(), "already there");
        let own = format!("{},Mine,a:b1,", IDS[0]);
        let b = with_mappings(&own).unwrap();
        assert!(b.starts_with(&format!("{own}\n")), "the user's line wins");
        assert_eq!(b.matches(IDS[0]).count(), 1);
        assert!(b.contains(IDS[1]));
    }
}
