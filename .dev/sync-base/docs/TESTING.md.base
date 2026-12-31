# Rust testing

Rule ids are permanent, and a new rule takes the next free number in its scope.
T-X rules apply in every language and T-R rules apply to Rust.

This guide states how Rust tests are written here, one rule per section with an
example. The lint set that `dev init` installs enforces the mechanical rules,
and each rule names its check on a `Lint:` line or says `Review` when a
reviewer checks it. A project adds its own rules under the `## This project`
section that `dev init` appends.

## Every language

### T-X1. Investigate every test failure to a root cause

A failure is never dismissed as flaky, intermittent or already there. A flake
is never environmental without strong evidence. Spawning a process and
connecting to loopback are cheap and reliable, so a residual failure rate is
usually a real race in connect, bind or handshake, a missing retry or an
ordering bug. A flake is fixed only after a known root cause and consecutive
green runs back to back (for example 5). One lucky pass is the bug hiding. Read
the full log of every run.

Review

```text
Good: rerun with the failing seed, find the race, fix it, then run it 5 times
Bad:  rerun until it passes
```

### T-X2. Name a test as a sentence about the behavior

Write `<subject>_should_<behavior>` in the top-level `tests` module, at whatever
length the behavior needs, and never `test_`. A bare `should_<behavior>` name is
right in a module whose name is its one subject, such as a per-function
submodule, a module named for the one function or type it tests or a
`*_tests.rs` file for one subject. A topic module that covers several
functions, even one named `mod lock`, names each test
`<function>_should_<behavior>` (`lock_taken_should_x`). The module name cannot
say which function a test covers, so each test name does. One module never
mixes the two forms. A per-function submodule is for a different struct or a
complex function.

Lint: ast-grep `test-fn-prefix` flags a `test_` prefix and a name with no
`should_` segment. Bare versus subject form per module is Review.

```rust
// Good
#[test]
fn join_checked_should_fail_if_path_escapes_root() {

mod normalize {
    #[test]
    fn should_remove_current_dir_components() {
}

// Bad
#[test]
fn test_join_checked() {
```

### T-X3. Take names another system owns from shared constants

Test code takes names another system owns, such as roles, routes or board column
names, from shared constants, never literals. This is `coding` C-X18 applied to
tests.

Review

```rust
// Good
assert_eq!(user.role, Role::ADMIN);

// Bad
assert_eq!(user.role, "admin");
```

### T-X4. Run an integration test against real infrastructure

Put integration tests per crate under `tests/` and drive real servers, files and
processes, never mocks. The rule covers integration tests only, and in-memory
fakes are fine in unit tests. Shared helpers live in `tests/**/mod.rs`.

Review

```rust
#[test]
fn copy_should_preserve_file_contents() {
    // Put a file in a temp directory
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("a.txt").write_str("hello").unwrap();

    // Copy it with the real binary
    Command::cargo_bin("copy")
        .unwrap()
        .args(["a.txt", "b.txt"])
        .current_dir(&temp)
        .assert()
        .success();

    // Check the copy holds the same text
    temp.child("b.txt").assert("hello");
}
```

### T-X5. Add a property test only for round trip, no panic or determinism

Hand-written cases come first and stay. Name the property test
`should_round_trip_...`, `should_not_panic_on_...` or
`should_be_deterministic_...`, and commit its `proptest-regressions/`
directory. Any other property test is a finding.

Review

```rust
proptest! {
    #[test]
    fn should_not_panic_on_arbitrary_bytes(bytes in any::<Vec<u8>>()) {
        let _ = parse(&bytes);
    }
}
```

### T-X6. Wait on a condition, never on a duration

A wait-until helper advances until a predicate holds, capped by a timeout.
Verify that the configured test timeout applies on CI.

Review

```rust
// Good
wait_until(|| server.is_ready(), TEST_TIMEOUT_SECS);

// Bad
std::thread::sleep(Duration::from_secs(2));
```

### T-X7. Run one project-defined check before every commit

The check holds the syntax, lint, determinism and test steps. Tiers, layout and
harness APIs are project conventions.

Review

```text
Good: dev --remote lint, then dev --remote test, then commit
Bad:  commit after running whichever step is quickest
```

### T-X8. Verify determinism with a banned-call lint and a run-twice test

The lint refuses the banned calls for the project, such as an unseeded random
source or a wall clock in simulation code. The run-twice test runs the same seed
and inputs twice and deep-compares the snapshots.

Review

```rust
let first = run_simulation(SEED, &INPUTS);
let second = run_simulation(SEED, &INPUTS);
assert_eq!(first, second);
```

### T-X9. Test and pin on the platforms ci can place, build for the rest, and never stop for a missing one

Only C dependencies and per-platform filesystem paths differ, so a Linux run
proves the rest. Record the untested platform in a card note. A feature that
needs one architecture or platform gets its own card, blocked on that hardware.

Review

```text
Good: pin on the ci targets, note "aarch64 not tested", file a blocked card
Bad:  hold the pin and ask the owner for a machine ci lacks
```

### T-X10. Run tests in Linux containers by default, and run a platform VM job only for code specific to that platform

A Linux container costs little and a VM costs a whole machine, so a job on any
operating system other than Linux that needs a VM (FreeBSD, NetBSD, Windows,
macOS or another) runs only when the change can behave differently there.

A change is platform-specific when it touches code that is conditionally
compiled for a target or calls a platform API, reads a platform path, or exists
to support that platform. A pipeline starts a VM job for any non-Linux
operating system on a change to those paths and on the nightly run, never on
every change or every landing. A suite that stays on a VM carries its reason
next to it in the pipeline file.

In Rust, these count as platform-specific:

- `cfg` and `cfg_attr` on items, fields, variants and modules, over
  `target_os`, `target_family`, `target_arch`, `target_env`, `target_vendor`,
  `target_abi`, `target_endian`, `target_pointer_width`, `target_feature`,
  `unix` and `windows`, alone or in `all` and `any`.
- The `cfg!` macro in an expression.
- A `#[path]` module that a `cfg` selects.
- A target-specific dependency in `Cargo.toml`, such as
  `[target.'cfg(windows)'.dependencies]`.
- A custom cfg that `build.rs` sets.
- A runtime check of `std::env::consts::OS`.
- Runtime CPU feature detection such as `is_x86_feature_detected!`.

Review

```text
Good: test on a Linux container, start the macOS job when a macOS path changed
Bad:  start the macOS job after every landing
```

## Rust

### T-R1. Put unit tests at the bottom of the file

Use `#[cfg(test)] mod tests` as the file's last item.

Lint: `clippy::items_after_test_module`

```rust
#[cfg(test)]
mod tests {
    use super::*;
}
```

### T-R2. Compile a test everywhere unless the code is platform-specific

Branch inside a test of cross-platform code on `cfg!(windows)`, and keep
`#[cfg(windows)]` for code that compiles only there.

Review

```rust
// Good
#[test]
fn display_should_use_platform_separator() {
    let expected = if cfg!(windows) { r"a\b" } else { "a/b" };
    assert_eq!(join("a", "b").to_string(), expected);
}

// Bad
#[cfg(unix)]
#[test]
fn display_should_use_platform_separator() {
```

### T-R3. Treat a checked-in `#[ignore]` as a code smell

Zero is the goal, platform ignores included. One that must stay carries a
comment explaining it.

Lint: ast-grep `test-ignore`, which warns on every site

```rust
// Bad
#[cfg_attr(windows, ignore)]
#[test]
fn rename_should_replace_existing_file() {
```

### T-R4. Test with rstest, assert_fs and assert_cmd under nextest

Run `cargo nextest run` and then `cargo test --doc`. Nextest skips doctests, so
the second step is the only one that runs them.

Lint: `test.luau`

```rust
#[rstest]
#[case("a/./b", "a/b")]
#[case("a/../b", "b")]
fn normalize_should_resolve_dot_components(#[case] input: &str, #[case] expected: &str) {
    assert_eq!(UnixPath::new(input).normalize(), UnixPathBuf::from(expected));
}
```

### T-R5. Test boundary code in the guest language

Drive real Lua from Rust unit tests and assert on the Lua side.

Review

```rust
#[test]
fn circle_should_round_trip_through_lua() {
    let lua = test_runtime();
    lua.load(chunk! {
        local circle = pdf.object.circle({ radius = 4 })
        pdf.utils.assert_deep_equal(circle.radius, 4)
    })
    .exec()
    .unwrap();
}
```

### T-R6. Declare a test crate root's `mod common` before its use groups

A test crate root declares `mod common` first, then its `use` groups.

Review

```rust
mod common;

use common::Fixture;
```

## This project

Rules that apply only to this project go here. Number them P1, P2, and so on, in one sequence across docs/STYLE.md, docs/CODING.md and docs/TESTING.md. The numbers above only grow, so a project rule never shares a number with a guide rule.

### P6. Apply S-R13 in test code too

A test module imports a type with `use` at the top like any other code. A
`#[cfg(test)]` module has no exemption from the ban on inline `super::` and
`crate::` paths.

Review

```rust
// Good
#[cfg(test)]
mod tests {
    use crate::models::Quotas;

    #[test]
    fn default_should_pin_the_limit() {
        assert_eq!(Quotas::default().stored_mib_per_board, 65_536);
    }
}

// Bad
assert_eq!(crate::models::Quotas::default().stored_mib_per_board, 65_536);
```

### P15. Let a test check static asset text or Rust source read with `include_str!`

A test may assert on the text of a static file read with `include_str!`, for a
presence or absence check such as a required class or a banned glyph. Behavior
stays in the JS tests, and the rest of the test logic stays in Rust.

A test may also read a Rust source file with `include_str!` for a source guard,
a check over the code text that neither the compiler nor an ast-grep rule can
express, such as a test body that names no role by hand. A source guard
asserts presence or absence only, and behavior stays in ordinary tests. Prefer
an ast-grep rule whenever one can say the same thing.

Review

```rust
#[test]
fn style_css_should_keep_the_stripe_inset() {
    assert!(include_str!("../../static/style.css").contains("inset 4px 0 0 var(--hl-stripe)"));
}

#[test]
fn lead_token_test_should_not_list_role_names_by_hand() {
    let source = include_str!("agent_roles_tests.rs");
    let start = source
        .find("async fn lead_role_token_should_mint_each_standard_role_with_its_full_set")
        .expect("lead test");
    let rest = &source[start..];
    let body = &rest[..rest.find("\n}\n").expect("end of lead test")];
    for standard in STANDARD_ROLES {
        let quoted = format!("\"{}\"", standard.name);
        assert!(!body.contains(&quoted), "{quoted} is listed by hand");
    }
}
```

### P20. Keep helpers shared by route test files in `test_support.rs`

A helper that two or more route test files use lives in
`src/routes/test_support.rs`, and no test file imports from another test file.

Review

```rust
// Good
use super::test_support::{Reply, call};

// Bad
use super::passkey_tests::{Reply, call};
```
