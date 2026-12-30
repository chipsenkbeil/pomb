use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use pomb::db::{Db, SCHEMA_VERSION};
use pomb::models::{AccountId, Actor};
use redb::{Database, TableDefinition};

const META: TableDefinition<'_, &str, u64> = TableDefinition::new("meta");
const TASKS: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("tasks");

fn upgrade_check(database: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["upgrade", "check", "--database-path"])
        .arg(database)
        .env_remove("DATABASE_PATH")
        .output()
        .expect("run pomb")
}

fn closed_file_at(dir: &Path, version: u64) -> PathBuf {
    let path = dir.join("pomb.redb");
    drop(Db::connect(path.to_str().expect("utf8 path")).expect("connect"));
    let raw = Database::create(&path).expect("raw open");
    let txn = raw.begin_write().expect("write txn");
    txn.open_table(META)
        .expect("meta table")
        .insert("schema_version", version)
        .expect("stamp");
    txn.commit().expect("commit");
    path
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn copy_with_task(dir: &Path) -> (PathBuf, String, PathBuf) {
    let path = dir.join("copy.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    let board = db
        .create_board(&AccountId::ownerless(), "Board")
        .expect("board");
    let column = db.create_column(&board, "Todo", None).expect("column");
    let task = db
        .create_task(&column, None, "Task", 1, None)
        .expect("task");
    (path, task, db.attachments_dir().to_path_buf())
}

fn files_in(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| {
            let entry = entry.expect("entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, std::fs::read(entry.path()).expect("read file"))
        })
        .collect()
}

#[test]
fn upgrade_check_should_print_the_from_to_line_and_exit_0_for_an_older_copy() {
    // Close a file stamped with an older version
    let dir = tempfile::tempdir().expect("tempdir");
    let path = closed_file_at(dir.path(), 8);

    // Run the subcommand on it
    let output = upgrade_check(&path);

    // One from-to line on stdout, nothing on stderr
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "pomb: {} upgrades from schema version 8 to {SCHEMA_VERSION}\n",
            path.display()
        )
    );
    assert_eq!(text(&output.stderr), "");
}

#[test]
fn upgrade_check_should_print_the_current_line_and_exit_0_for_a_current_copy() {
    // Close a file at the current version
    let dir = tempfile::tempdir().expect("tempdir");
    let path = closed_file_at(dir.path(), SCHEMA_VERSION);

    // Run the subcommand on it
    let output = upgrade_check(&path);

    // One line says nothing changed
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "pomb: {} is at schema version {SCHEMA_VERSION}\n",
            path.display()
        )
    );
}

#[test]
fn upgrade_check_should_exit_1_with_one_line_naming_both_versions_for_a_newer_stamp() {
    // Close a file stamped past this build
    let dir = tempfile::tempdir().expect("tempdir");
    let newer = SCHEMA_VERSION + 1;
    let path = closed_file_at(dir.path(), newer);

    // Run the subcommand on it
    let output = upgrade_check(&path);

    // One error line on stderr names the stamped and the supported version
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    let stderr = text(&output.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(
        stderr.starts_with(&format!(
            "pomb: database {} has schema version {newer}, but this pomb binary supports up to \
             schema version {SCHEMA_VERSION}",
            path.display()
        )),
        "{stderr}"
    );
}

#[test]
fn serve_should_refuse_a_newer_stamp_in_one_sentence_with_one_final_period() {
    // Close a file stamped past this build
    let dir = tempfile::tempdir().expect("tempdir");
    let path = closed_file_at(dir.path(), SCHEMA_VERSION + 1);

    // Start the server on it
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["serve", "--port", "0", "--database-path"])
        .arg(&path)
        .env_remove("POMB_AUTH")
        .env_remove("POMB_MODE")
        .env_remove("POMB_PUBLIC_URL")
        .env_remove("HOST")
        .output()
        .expect("run pomb");

    // The refusal wraps the database error and ends in a single period
    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(
        stderr.starts_with("Pomb could not open the database: database "),
        "{stderr}"
    );
    assert!(stderr.trim_end().ends_with("or upgrade pomb."), "{stderr}");
    assert!(!stderr.contains(".."), "{stderr}");
}

#[test]
fn upgrade_check_should_exit_1_while_a_server_holds_the_file() {
    // Start a server on the file and wait until it listens
    let dir = tempfile::tempdir().expect("tempdir");
    let path = closed_file_at(dir.path(), SCHEMA_VERSION);
    let mut server = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["serve", "--port", "0", "--database-path"])
        .arg(&path)
        .env_remove("POMB_AUTH")
        .env_remove("POMB_MODE")
        .env_remove("POMB_PUBLIC_URL")
        .env_remove("HOST")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("run pomb");
    let stdout = server.stdout.take().expect("stdout");
    let listening = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .any(|line| line.starts_with("Pomb is listening on"));
    assert!(listening, "the server never started");

    // Run the subcommand on the held file, then stop the server
    let output = upgrade_check(&path);
    let _ = server.kill();
    let _ = server.wait();

    // The refusal names the holder and prints nothing on stdout
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert!(
        text(&output.stderr).contains("is held open by a running pomb"),
        "{}",
        text(&output.stderr)
    );
}

#[test]
fn upgrade_check_should_exit_1_when_a_later_start_up_step_fails() {
    // Leave a current-stamped copy holding a task row that no build decodes
    let dir = tempfile::tempdir().expect("tempdir");
    let (path, _, _) = copy_with_task(dir.path());
    let raw = Database::create(&path).expect("raw open");
    let txn = raw.begin_write().expect("write txn");
    txn.open_table(TASKS)
        .expect("tasks table")
        .insert("broken", b"not json".as_slice())
        .expect("insert");
    txn.commit().expect("commit");
    drop(raw);

    // Run the subcommand on it
    let output = upgrade_check(&path);

    // One error line names the copy and the pass that failed
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    let stderr = text(&output.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.contains(&path.display().to_string()), "{stderr}");
    assert!(
        stderr.contains("Failed to normalize the grouping dates"),
        "{stderr}"
    );
}

#[test]
fn upgrade_check_should_sweep_only_the_copy_attachments_and_print_one_line() {
    // Leave a copy with an unfinished upload, beside another database's attachments directory
    let dir = tempfile::tempdir().expect("tempdir");
    let (path, _, own) = copy_with_task(dir.path());
    std::fs::write(own.join("upload.part"), b"half").expect("own part");
    let other = dir.path().join("pomb.redb.attachments");
    std::fs::create_dir(&other).expect("other dir");
    std::fs::write(other.join("upload.part"), b"half").expect("other part");
    std::fs::write(other.join("whole"), b"whole").expect("other file");
    let before = files_in(&other);

    // Run the subcommand on the copy
    let output = upgrade_check(&path);

    // Its own unfinished upload is gone and the other directory is untouched
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "pomb: {} is at schema version {SCHEMA_VERSION}\n",
            path.display()
        )
    );
    assert_eq!(text(&output.stderr), "");
    assert!(!own.join("upload.part").exists());
    assert_eq!(files_in(&other), before);
}

#[test]
fn upgrade_check_should_pass_a_copy_without_its_attachments_directory() {
    // Leave a copy whose task names an attachment, with no attachments directory
    let dir = tempfile::tempdir().expect("tempdir");
    let (path, task, attachments) = copy_with_task(dir.path());
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("reconnect");
    db.add_attachment(&task, "note.txt", "text/plain", b"note", Actor::SYSTEM)
        .expect("attach")
        .expect("task exists");
    drop(db);
    std::fs::remove_dir_all(&attachments).expect("remove directory");

    // Run the subcommand on the copy
    let output = upgrade_check(&path);

    // The missing file only warns, so the check passes with its one line
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "pomb: {} is at schema version {SCHEMA_VERSION}\n",
            path.display()
        )
    );
    assert_eq!(text(&output.stderr), "");
}

#[test]
fn upgrade_check_should_exit_2_without_a_database_path() {
    // Run the subcommand with no argument
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["upgrade", "check"])
        .env_remove("DATABASE_PATH")
        .output()
        .expect("run pomb");

    // Clap refuses the missing flag
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn upgrade_check_should_refuse_the_hyphenated_verb() {
    // Build the old verb from its two words, so no caller names it
    let dir = tempfile::tempdir().expect("tempdir");
    let path = closed_file_at(dir.path(), SCHEMA_VERSION);
    let old_verb = ["upgrade", "check"].join("-");
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .arg(old_verb)
        .arg("--database-path")
        .arg(&path)
        .env_remove("DATABASE_PATH")
        .output()
        .expect("run pomb");

    // Clap refuses the verb and prints nothing on stdout
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(text(&output.stdout), "");
}
