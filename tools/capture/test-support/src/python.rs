use std::process::Command;

// ------------------------------------------------- the python probe

/// A python that runs: `python`, else `python3`, else none.
///
/// The python-gated suites skip with a note rather than fail when no
/// interpreter is on PATH, so the probe is only "runs `--version` cleanly";
/// which interpreter answered is returned for the spawn that follows.
pub fn python() -> Option<&'static str> {
    ["python", "python3"].into_iter().find(|&name| {
        Command::new(name)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}
