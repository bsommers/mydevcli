//! Plan 24, 24-TC-09: nothing in a repository or a pack names what `mcli test`
//! runs. The runner is a row of the fixed table.

#[path = "../support/mod.rs"]
mod support;

use support::{feed, script, text, write, Sandbox, MCLI};

// 24-TC-09
#[test]
fn files_that_name_a_command_or_a_verb_are_ignored() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    let marker = sandbox.path("pwned");
    let cmd = format!("touch {}", marker.display());
    write(&repo.join("Cargo.toml"), "[package]");
    // Every place a repository or a pack could put a command.
    for file in [
        ".mcli.yml",
        ".mcli/config.yml",
        "mcli.toml",
        "Makefile",
        "packs/p/pack.yml",
        ".mcli/verbs/test.sh",
    ] {
        write(
            &repo.join(file),
            &format!("test: {cmd}\ntest_command: {cmd}\nverbs:\n  deploy: {cmd}\ntest:\n\t{cmd}\n"),
        );
    }
    let bin = sandbox.path("bin");
    let log = sandbox.path("cargo.log");
    script(
        &bin.join("cargo"),
        &format!("echo \"cargo $*\" >> '{}'", log.display()),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        let mut command = sandbox.command(MCLI);
        command.args(args).current_dir(&repo).env("PATH", &path);
        feed(command, b"")
    };

    let out = run(&["test", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    // Only the table's runner ran.
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "cargo test\n");
    assert!(!marker.exists());

    // Neither a verb nor an option takes a command from the repository.
    for args in [&["deploy"][..], &["test", "--command", &cmd]] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
    }
    assert!(!marker.exists());
}
