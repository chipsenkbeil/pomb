use std::process::Command;

use pomb::db::Db;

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
    assert!(line.starts_with("pomb: wrote 1 board archive ("), "{line}");
    assert!(line.ends_with('s'), "{line}");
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
        stdout.starts_with("pomb: wrote 1 board archive ("),
        "{stdout}"
    );
}
