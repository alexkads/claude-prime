//! Where the program comes from: `scripts/prime` downloads the one published for exactly this code,
//! checks its SHA-256, and builds it with Rust when there is none.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use sha2::{Digest as _, Sha256};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/prime");
/// What the fake program answers.
const PROGRAM: &str = "#!/bin/sh\ncat >/dev/null\necho '{\"ran\": \"'\"$1\"'\"}'\n";
const NAMES: [&str; 4] = [
    "prime-macos-arm64",
    "prime-macos-x86_64",
    "prime-linux-x86_64",
    "prime-linux-arm64",
];

/// A copy of the mod with a little code, the folder of the releases and the data folder.
struct Mod {
    _folder: tempfile::TempDir,
    root: PathBuf,
    site: PathBuf,
    data: PathBuf,
    /// Where the fake `cargo` writes each folder it was asked to build into.
    built: PathBuf,
}

impl Mod {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("mod");
        fs::create_dir_all(root.join("scripts")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("crates")).unwrap();
        fs::copy(SCRIPT, root.join("scripts/prime")).unwrap();
        fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
        fs::write(root.join("Cargo.lock"), "").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        let site = folder.path().join("site");
        fs::create_dir_all(site.join("v1")).unwrap();
        let data = folder.path().join("data");
        fs::create_dir_all(data.join("program/old/bin")).unwrap();
        let built = folder.path().join("built");
        Self {
            root,
            site,
            data,
            built,
            _folder: folder,
        }
    }

    fn code(&self) -> String {
        let out = Command::new(self.root.join("scripts/prime"))
            .arg("--code")
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// Publishes `content` for every system, and writes in programs.json the sum of `expected`.
    fn publish(&self, content: &str, code: &str, expected: &str) {
        let sum = format!("{:x}", Sha256::digest(expected.as_bytes()));
        let mut lines = Vec::new();
        for (i, name) in NAMES.iter().enumerate() {
            fs::write(self.site.join("v1").join(name), content).unwrap();
            let comma = if i + 1 < NAMES.len() { "," } else { "" };
            lines.push(format!("    \"{name}\": \"{sum}\"{comma}"));
        }
        let json = format!(
            "{{\n  \"release\": \"v1\",\n  \"code\": \"{code}\",\n  \"sha256\": {{\n{}\n  }}\n}}\n",
            lines.join("\n")
        );
        fs::write(self.root.join("programs.json"), json).unwrap();
    }

    fn unpublish(&self) {
        for name in NAMES {
            let _ = fs::remove_file(self.site.join("v1").join(name));
        }
    }

    /// A `cargo` that "builds" the fake program into the folder of `--root`.
    fn fake_cargo(&self) -> PathBuf {
        let bin = self.root.parent().unwrap().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let cargo = bin.join("cargo");
        let script = format!(
            "#!/bin/sh\nwhile [ \"$1\" != --root ]; do shift; done\nmkdir -p \"$2/bin\"\nprintf '%s\\n' \"$2\" >>'{}'\nprintf '%s' '{}' >\"$2/bin/prime\"\nchmod 755 \"$2/bin/prime\"\n",
            self.built.display(),
            PROGRAM.replace('\'', "'\\''")
        );
        fs::write(&cargo, script).unwrap();
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    fn run(&self, args: &[&str], path: &str, language: &str) -> Output {
        let home = self.root.parent().unwrap().join("home");
        fs::create_dir_all(&home).unwrap();
        Command::new(self.root.join("scripts/prime"))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", home)
            .env("CLAUDE_PLUGIN_DATA", &self.data)
            .env("PRIME_RELEASES", format!("file://{}", self.site.display()))
            .env("PRIME_LANGUAGE", language)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn built(&self) -> Vec<String> {
        fs::read_to_string(&self.built)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn programs(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.data.join("program"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

const SYSTEM: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn downloads_the_published_program_once() {
    let m = Mod::new();
    m.publish(PROGRAM, &m.code(), PROGRAM);
    let r = m.run(&["gate"], SYSTEM, "en");
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert_eq!(text(&r.stdout), "{\"ran\": \"gate\"}\n");
    // Only the new program stays, and it does not need the releases again.
    assert_eq!(m.programs(), vec![m.code()]);
    m.unpublish();
    assert!(m.run(&["flow"], SYSTEM, "en").status.success());
    assert!(m.built().is_empty());
}

#[test]
fn what_an_older_version_left_does_not_hold_the_download() {
    let m = Mod::new();
    m.publish(PROGRAM, &m.code(), PROGRAM);
    // Before 0.14, the lock was a file with the name of the folder that is the lock now.
    fs::write(m.data.join("building"), "").unwrap();
    fs::create_dir_all(m.data.join("programa/abc/bin")).unwrap();
    let r = m.run(&["gate"], SYSTEM, "en");
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert!(!m.data.join("building").exists());
    assert!(!m.data.join("programa").exists());
    assert!(!m.data.join("program.lock").exists());
}

#[test]
fn a_lock_whose_process_died_is_taken() {
    let m = Mod::new();
    m.publish(PROGRAM, &m.code(), PROGRAM);
    fs::create_dir_all(m.data.join("program.lock")).unwrap();
    // A pid that cannot be alive: above the largest one the systems give.
    fs::write(m.data.join("program.lock/pid"), "99999999").unwrap();
    let r = m.run(&["gate"], SYSTEM, "en");
    assert!(r.status.success(), "{}", text(&r.stderr));
}

#[test]
fn a_program_with_another_sum_does_not_run_and_nothing_is_built() {
    let m = Mod::new();
    m.publish(PROGRAM, &m.code(), "the real one");
    let path = format!("{}:{SYSTEM}", m.fake_cargo().display());
    let r = m.run(&["gate"], &path, "pt-BR");
    assert_eq!(r.status.code(), Some(3));
    assert!(
        text(&r.stderr).contains("não é o que esta versão do mod espera"),
        "{}",
        text(&r.stderr)
    );
    assert!(r.stdout.is_empty());
    assert!(
        !m.data
            .join("program")
            .join(m.code())
            .join("bin/prime")
            .exists()
    );
    assert!(m.built().is_empty());
}

#[test]
fn builds_when_there_is_no_program_for_this_code() {
    let m = Mod::new();
    m.publish(PROGRAM, "another", PROGRAM);
    let path = format!("{}:{SYSTEM}", m.fake_cargo().display());
    let r = m.run(&["metrics"], &path, "en");
    assert!(r.status.success(), "{}", text(&r.stderr));
    assert_eq!(text(&r.stdout), "{\"ran\": \"metrics\"}\n");
    assert_eq!(
        m.built(),
        vec![m.data.join("program").join(m.code()).display().to_string()]
    );
    assert_eq!(m.programs(), vec![m.code()]);
}

#[test]
fn without_the_program_and_without_rust_it_says_what_to_do() {
    let m = Mod::new();
    let r = m.run(&["flow"], SYSTEM, "en");
    assert_eq!(r.status.code(), Some(3));
    assert!(
        text(&r.stderr).contains("install Rust"),
        "{}",
        text(&r.stderr)
    );
}

#[test]
fn if_ready_never_downloads_and_takes_the_program_of_another_version() {
    let m = Mod::new();
    m.publish(PROGRAM, &m.code(), PROGRAM);
    fs::remove_dir_all(m.data.join("program/old")).unwrap();
    let r = m.run(&["--if-ready", "flow"], SYSTEM, "en");
    assert!(r.status.success());
    assert_eq!(text(&r.stdout), "{}\n");
    assert_eq!(m.programs(), Vec::<String>::new());

    let old = m.data.join("program/old/bin/prime");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, PROGRAM).unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
    let r = m.run(&["--if-ready", "flow"], SYSTEM, "en");
    assert_eq!(text(&r.stdout), "{\"ran\": \"flow\"}\n");
    assert_eq!(m.programs(), vec!["old".to_string()]);
}

#[test]
fn the_code_changes_with_the_rust_files_only() {
    let m = Mod::new();
    let before = m.code();
    fs::write(m.root.join("README.md"), "x").unwrap();
    assert_eq!(m.code(), before);
    fs::write(m.root.join("src/main.rs"), "fn main() { }\n").unwrap();
    assert_ne!(m.code(), before);
    assert_eq!(before.len(), 16);
}
