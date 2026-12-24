//! For build.rs: puts the card into the program (`RPPG_BUILD_CARD`, `RPPG_BUILD_SIG`). A build
//! never fails for lack of a card: it gets an unsigned one and a warning.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The paths each role is built from, and what builds write themselves (never counts as a
/// change); `tools/stamp.mjs` reads the same file.
const SOURCES: &str = include_str!("../sources.json");

fn list(key: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(SOURCES).expect("sources.json");
    v[key]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn watch(path: &Path) {
    if path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

/// Any uncommitted change or untracked file in what `role` is built from. None: git is missing.
fn dirty(root: &Path, role: &str) -> Option<bool> {
    let mut args = vec!["status".to_string(), "--porcelain".into(), "--".into()];
    args.extend(list(role));
    args.extend(list("generated").iter().map(|p| format!(":(exclude){p}")));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    git(root, &args).map(|s| !s.is_empty())
}

/// What cargo must watch so that an edit re-runs the check. A directory is watched through its
/// entries, so that ignored ones (`target/`, data) are left out: they change with every build.
fn watched(root: &Path, role: &str) -> Vec<PathBuf> {
    let generated = list("generated");
    let mut out = Vec::new();
    for source in list(role) {
        let Ok(entries) = std::fs::read_dir(root.join(&source)) else {
            out.push(root.join(source)); // a file
            continue;
        };
        let mut todo: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|e| format!("{source}/{}", e.file_name().to_string_lossy()))
            .collect();
        while let Some(p) = todo.pop() {
            if generated.contains(&p) || git(root, &["check-ignore", "-q", &p]).is_some() {
                continue;
            }
            // a directory with something generated inside is taken apart too
            if generated.iter().any(|g| g.starts_with(&format!("{p}/"))) {
                if let Ok(entries) = std::fs::read_dir(root.join(&p)) {
                    todo.extend(
                        entries
                            .filter_map(Result::ok)
                            .map(|e| format!("{p}/{}", e.file_name().to_string_lossy())),
                    );
                }
            } else {
                out.push(root.join(p));
            }
        }
    }
    out
}

/// The signed card of the file's text, if it can be used for a build of the tree as it is: at
/// `head`, and with changes or without (both unknown without git).
fn signed(text: &str, head: Option<&str>, dirty: Option<bool>) -> Result<(String, String), String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "the card file is not JSON")?;
    let (Some(card), Some(sig)) = (v["card"].as_str(), v["sig"].as_str()) else {
        return Err("the card file has no card and sig".into());
    };
    if card.contains(['\n', '\r']) || sig.contains(['\n', '\r']) {
        return Err("the card is not one line".into());
    }
    let parsed: Value = serde_json::from_str(card).map_err(|_| "the card is not JSON")?;
    if let Some(head) = head
        && parsed["commit"].as_str() != Some(head)
    {
        return Err("the card is for another commit than HEAD".into());
    }
    if let Some(dirty) = dirty
        && parsed["dirty"].as_bool() != Some(dirty)
    {
        let tree = if dirty { "has" } else { "has no" };
        return Err(format!(
            "the card was made for another state: the tree now {tree} uncommitted changes"
        ));
    }
    Ok((card.to_string(), sig.to_string()))
}

fn unsigned(
    root: &Path,
    role: &str,
    arch: &str,
    head: Option<&str>,
    dirty: Option<bool>,
) -> String {
    let release: Value = std::fs::read_to_string(root.join("release.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let version = release["version"]
        .as_str()
        .map(str::to_string)
        .or_else(|| std::env::var("CARGO_PKG_VERSION").ok())
        .unwrap_or_default();
    let built_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    json!({
        "v": 1, "role": role, "arch": arch, "version": version,
        "commit": head.unwrap_or("unknown"), "dirty": dirty.unwrap_or(false), "built_ms": built_ms,
        "proto": release["proto"].as_u64().unwrap_or(1),
        "release": release["release"].as_u64().unwrap_or(0),
    })
    .to_string()
}

/// Call from the build.rs of a program of `role` ("hub", "display", "management").
pub fn card(role: &str) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let dir = root.join("build-card");
    // the folder is watched, so a card made later is noticed (a missing path would rebuild always)
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("{role}-{arch}.json"));
    watch(&dir);
    watch(&file);
    watch(&root.join("release.json"));
    for p in ["HEAD", "logs/HEAD"] {
        if let Some(p) = git(&root, &["rev-parse", "--git-path", p]) {
            watch(&root.join(p));
        }
    }
    let head = git(&root, &["rev-parse", "HEAD"]);
    let dirty = head.as_ref().and_then(|_| dirty(&root, role));
    if head.is_some() {
        for p in watched(&root, role) {
            watch(&p);
        }
    }
    let (card, sig) = std::fs::read_to_string(&file)
        .map_err(|_| "no card file".to_string())
        .and_then(|text| signed(&text, head.as_deref(), dirty))
        .unwrap_or_else(|why| {
            println!(
                "cargo:warning=unsigned build card for {role}-{arch}: {why} (tools/stamp.mjs)"
            );
            let card = unsigned(&root, role, &arch, head.as_deref(), dirty);
            (card, String::new())
        });
    println!("cargo:rustc-env=RPPG_BUILD_CARD={card}");
    println!("cargo:rustc-env=RPPG_BUILD_SIG={sig}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(commit: &str, dirty: bool) -> String {
        let card = json!({"v": 1, "commit": commit, "dirty": dirty}).to_string();
        json!({"card": card, "sig": "c2ln"}).to_string()
    }

    #[test]
    fn a_card_is_only_for_the_tree_it_was_made_from() {
        let root = std::env::temp_dir().join(format!("rppg-embed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["hub/src", "hub/data", "docs"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let put = |p: &str, text: &str| std::fs::write(root.join(p), text).unwrap();
        put(".gitignore", "hub/data/\n");
        put("hub/src/main.rs", "fn main() {}\n");
        put("hub/data/x", "runtime");
        put("docs/regions.json", "{}\n");
        let run = |args: &[&str]| git(&root, args).unwrap_or_else(|| panic!("git {args:?}"));
        run(&["init", "-q"]);
        run(&["add", "."]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "t",
        ]);
        let head = run(&["rev-parse", "HEAD"]);
        let ok = |text: &str| signed(text, Some(&head), dirty(&root, "hub")).is_ok();

        assert_eq!(dirty(&root, "hub"), Some(false));
        assert!(ok(&file(&head, false)));
        assert!(!ok(&file(&head, true)));
        assert!(!ok(&file("another", false)));
        // stamped clean, then edited
        put("docs/regions.json", "[]\n");
        assert_eq!(dirty(&root, "hub"), Some(true));
        assert!(!ok(&file(&head, false)));
        assert!(ok(&file(&head, true)));
        // without git there is nothing to compare with
        assert!(signed(&file("x", false), None, None).is_ok());

        let watched = watched(&root, "hub");
        assert!(watched.contains(&root.join("hub/src")), "{watched:?}");
        assert!(watched.contains(&root.join("docs/regions.json")));
        assert!(!watched.contains(&root.join("hub/data")), "{watched:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
