use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use pomb::db::{Db, SCHEMA_VERSION};
use redb::{Database, TableDefinition};

const META: TableDefinition<'_, &str, u64> = TableDefinition::new("meta");

fn upgrade_check(database: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["upgrade-check", "--database-path"])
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
fn upgrade_check_should_exit_1_while_a_server_holds_the_file() {
    // Start a server on the file and wait until it listens
    let dir = tempfile::tempdir().expect("tempdir");
    let path = closed_file_at(dir.path(), SCHEMA_VERSION);
    let mut server = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["--port", "0", "--database-path"])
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
        .any(|line| line.starts_with("pomb listening on"));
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
fn upgrade_check_should_exit_2_without_a_database_path() {
    // Run the subcommand with no argument
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .arg("upgrade-check")
        .env_remove("DATABASE_PATH")
        .output()
        .expect("run pomb");

    // Clap refuses the missing flag
    assert_eq!(output.status.code(), Some(2));
}
