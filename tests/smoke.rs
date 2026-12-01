use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_linakctl"))
        .args(args)
        .output()
        .expect("failed to run the linakctl binary")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

// Contract: no command given prints usage on stderr and exits 2.
#[test]
fn no_arguments_prints_usage_on_stderr() {
    let out = run(&[]);

    assert_eq!(out.status.code(), Some(2), "exit code");
    assert!(out.stdout.is_empty(), "stdout must stay empty");
    assert!(
        stderr(&out).starts_with("usage: linakctl"),
        "stderr was: {}",
        stderr(&out)
    );
}

// Contract: an unknown command names the next action and exits 2.
#[test]
fn unknown_command_names_the_next_action() {
    let out = run(&["bogus"]);

    assert_eq!(out.status.code(), Some(2), "exit code");
    assert!(out.stdout.is_empty(), "stdout must stay empty");
    assert_eq!(
        stderr(&out),
        "error: unknown command 'bogus', run 'linakctl --help'\n"
    );
}

// Contract: --help prints usage on stdout and exits 0.
#[test]
fn help_prints_usage_on_stdout() {
    let out = run(&["--help"]);

    assert_eq!(out.status.code(), Some(0), "exit code");
    assert!(out.stderr.is_empty(), "stderr must stay empty");
    assert!(
        stdout(&out).starts_with("usage: linakctl"),
        "stdout was: {}",
        stdout(&out)
    );
    assert!(
        stdout(&out).contains("pair"),
        "usage must name every command, stdout was: {}",
        stdout(&out)
    );
}

// Contract: a preset slot outside 1 to 4 names the next action and exits 2.
// The slot is parsed before the link comes up, so this needs no desk.
#[test]
fn a_bad_preset_slot_names_the_next_action() {
    for args in [
        vec!["move", "--preset"],
        vec!["move", "--preset", "0"],
        vec!["move", "--preset", "5"],
        vec!["move", "--preset", "two"],
        vec!["set-preset"],
        vec!["set-preset", "9"],
    ] {
        let out = run(&args);

        assert_eq!(out.status.code(), Some(2), "exit code for {args:?}");
        assert!(out.stdout.is_empty(), "stdout must stay empty for {args:?}");
        assert_eq!(
            stderr(&out),
            "error: a preset slot is a number from 1 to 4, run 'linakctl presets' to read them\n",
            "stderr for {args:?}"
        );
    }
}
