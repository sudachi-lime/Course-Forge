//! End-to-end tests: run the real binary against a throwaway folder.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cf-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn run(home: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_course-forge"))
        .args(args)
        .env("COURSE_FORGE_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The program may exit without reading stdin, so a write error is fine.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

fn study(context: &str) -> [&str; 7] {
    [
        "study",
        "--mode",
        "socratic_quiz",
        "--context",
        context,
        "--prompt",
        "TCP",
    ]
}

#[test]
fn rejected_attempts_save_nothing() {
    let home = home("rejected");
    let short = run(&home, &study("practice"), "no idea");
    assert!(!short.status.success());
    assert!(String::from_utf8_lossy(&short.stderr).contains("too short"));

    let live = run(&home, &study("live_assessment"), "");
    assert!(String::from_utf8_lossy(&live.stderr).contains("live assessment"));
    assert!(!home.exists());
}

#[test]
fn accepted_attempt_shows_in_history() {
    let home = home("accepted");
    let out = run(
        &home,
        &study("practice"),
        "it opens connections using three messages",
    );
    assert!(out.status.success(), "{out:?}");
    let history = run(&home, &["history"], "");
    assert!(String::from_utf8_lossy(&history.stdout).contains("socratic_quiz"));
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn card_add_list_discard() {
    let home = home("cards");
    let add = [
        "card",
        "add",
        "--course",
        "EX-NET101",
        "--front",
        "SSH port?",
        "--back",
        "22",
    ];
    assert!(run(&home, &add, "").status.success());
    assert!(!run(&home, &add, "").status.success());
    let list = run(&home, &["card", "list"], "");
    assert!(String::from_utf8_lossy(&list.stdout).contains("SSH port?"));
    assert!(run(&home, &["card", "discard", "1"], "").status.success());
    assert!(run(&home, &["card", "list"], "").stdout.is_empty());
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn bad_input_fails() {
    let home = home("bad");
    for args in [
        &["nonsense"][..],
        &["card", "add", "--course"],
        &[
            "study",
            "--mode",
            "homework_solve",
            "--context",
            "practice",
            "--prompt",
            "x",
        ],
        &["pack", "validate", "missing.json"],
    ] {
        assert!(!run(&home, args, "").status.success(), "{args:?}");
    }
}

#[test]
fn ingest_works_on_a_new_database() {
    let home = home("ingest");
    std::fs::create_dir_all(&home).unwrap();
    let note = home.join("note.md");
    std::fs::write(&note, "see [^1]").unwrap();
    let args = ["ingest", "--path", note.to_str().unwrap()];

    let first = run(&home, &args, "");
    assert!(
        String::from_utf8_lossy(&first.stdout).contains("1 citations"),
        "{first:?}"
    );
    let second = run(&home, &args, "");
    assert!(String::from_utf8_lossy(&second.stdout).contains("Already saved"));
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn config_file_is_created_and_read() {
    let home = home("config");
    assert!(run(&home, &["config"], "").status.success());

    std::fs::write(home.join("config/config.json"), r#"{"web":{"port":8123}}"#).unwrap();
    let out = run(&home, &["config"], "");
    assert!(String::from_utf8_lossy(&out.stdout).contains("web port: 8123"));
    std::fs::remove_dir_all(home).unwrap();
}
