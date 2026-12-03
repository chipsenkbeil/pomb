use std::process::{Command, Output};

fn run(flag: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pomb"))
        .arg(flag)
        .output()
        .expect("run pomb")
}

#[test]
fn version_flag_should_print_the_crate_version() {
    let output = run("--version");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")), "{stdout}");
}

#[test]
fn help_should_list_the_version_flag() {
    let output = run("--help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--version"), "{stdout}");
}
