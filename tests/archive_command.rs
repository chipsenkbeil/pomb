use std::process::Command;

use pomb::db::{Db, SCHEMA_VERSION};
use redb::{Database, TableDefinition};

const META: TableDefinition<'_, &str, u64> = TableDefinition::new("meta");

#[test]
fn archive_command_should_print_the_board_count_bytes_and_time() {
    // Seed a database with one account, which starts with one board, then close it
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    db.create_user("chip").expect("user");
    drop(db);
    let out = dir.path().join("out");

    // Run the real binary on it
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["archive", "--database-path"])
        .arg(&path)
        .arg("--out")
        .arg(&out)
        .env_remove("DATABASE_PATH")
        .output()
        .expect("run pomb");

    // One summary line on stdout, nothing on stderr
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(stderr, "");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let line = stdout.trim_end();
    assert!(line.starts_with("Pomb wrote 1 board archive ("), "{line}");
    assert!(line.ends_with(" seconds."), "{line}");
}

#[test]
fn archive_should_read_the_database_path_from_the_environment() {
    // Seed a database with one account, then close it
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    db.create_user("chip").expect("user");
    drop(db);
    let out = dir.path().join("out");

    // Name the file only through DATABASE_PATH
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .arg("archive")
        .arg("--out")
        .arg(&out)
        .env("DATABASE_PATH", &path)
        .output()
        .expect("run pomb");

    // The archive finds the file and writes its board
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("Pomb wrote 1 board archive ("),
        "{stdout}"
    );
}

#[test]
fn archive_command_should_exit_1_with_one_sentence_when_the_output_cannot_be_written() {
    // Seed a database, then name a regular file as the output directory
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
    db.create_user("chip").expect("user");
    drop(db);
    let out = dir.path().join("out");
    std::fs::write(&out, b"not a directory").expect("write file");

    // Run the real binary on it
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["archive", "--database-path"])
        .arg(&path)
        .arg("--out")
        .arg(&out)
        .env_remove("DATABASE_PATH")
        .output()
        .expect("run pomb");

    // One sentence on stderr says the archives were not written
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(
        stderr.starts_with("Pomb could not write the board archives: "),
        "{stderr}"
    );
    assert!(stderr.trim_end().ends_with('.'), "{stderr}");
}

#[test]
fn archive_command_should_exit_1_with_one_line_naming_the_database_for_an_older_stamp() {
    // Close a file stamped with an older schema version
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    drop(Db::connect(path.to_str().expect("utf8 path")).expect("connect"));
    let raw = Database::create(&path).expect("raw open");
    let txn = raw.begin_write().expect("write txn");
    txn.open_table(META)
        .expect("meta table")
        .insert("schema_version", 8)
        .expect("stamp");
    txn.commit().expect("commit");
    drop(raw);
    let out = dir.path().join("out");

    // Run the real binary on it
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["archive", "--database-path"])
        .arg(&path)
        .arg("--out")
        .arg(&out)
        .env_remove("DATABASE_PATH")
        .output()
        .expect("run pomb");

    // One line on stderr names the database and its stamp, and nothing is on stdout
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(
        stderr.starts_with(&format!(
            "pomb: database {} has schema version 8, but this pomb binary reads schema version \
             {SCHEMA_VERSION}",
            path.display()
        )),
        "{stderr}"
    );
}
