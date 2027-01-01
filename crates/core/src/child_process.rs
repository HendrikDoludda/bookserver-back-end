//! Programs the server starts to read files anyone may have made: started without the server's
//! settings, and stopped once nobody needs them.

use std::{
    env,
    ffi::{OsStr, OsString},
    process::{Child, Command},
    thread,
};

/// The variables such a program is started with, if set: what a system needs to load a library and
/// find its fonts. Never the server's own, as `SMTP_PASSWORD`.
const KEPT_VARIABLES: [&str; 8] = [
    "PATH",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "SystemRoot",
    "windir",
    "TMPDIR",
    "TEMP",
];

/// The command that starts `program` with none of the server's environment but [`KEPT_VARIABLES`].
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env_clear().envs(kept(env::vars_os()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a server without a console would open one for each program.
        command.creation_flags(0x0800_0000);
    }
    command
}

/// Of the server's `variables`, those a program gets.
fn kept(
    variables: impl Iterator<Item = (OsString, OsString)>,
) -> impl Iterator<Item = (OsString, OsString)> {
    variables.filter(|(name, _)| {
        KEPT_VARIABLES
            .iter()
            // Windows' names are the same in any case.
            .any(|kept| name.eq_ignore_ascii_case(kept))
    })
}

/// A started program, stopped once this is dropped; `None` stands for no program at all, as in a
/// test that talks to a thread instead.
pub struct Process(Option<Child>);

impl Process {
    pub fn new(child: Option<Child>) -> Self {
        Process(child)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        let _ = child.kill();
        // On a thread of its own: one stuck on a dead share can't even be killed, and would hold up
        // the scan. Unwaited for, an ended process stays in the system's list.
        let _ = thread::Builder::new()
            .name("child-process-end".to_string())
            .spawn(move || child.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gets_none_of_the_servers_settings() {
        let variables = ["SMTP_PASSWORD", "DATA_DIR", "PATH", "SYSTEMROOT", "HOME"]
            .map(|name| (OsString::from(name), OsString::from("value")));

        let names: Vec<OsString> = kept(variables.into_iter()).map(|(name, _)| name).collect();

        assert_eq!(names, ["PATH", "SYSTEMROOT"]);
    }

    #[test]
    fn a_command_carries_only_kept_variables() {
        let command = command("anything");

        // `env_clear` itself can't be asked for; what is set again can.
        let set: Vec<&OsStr> = command.get_envs().map(|(name, _)| name).collect();
        assert!(set.iter().any(|name| name.eq_ignore_ascii_case("PATH")));
        assert!(set.iter().all(|name| KEPT_VARIABLES
            .iter()
            .any(|kept| name.eq_ignore_ascii_case(kept))));
    }

    #[cfg(unix)]
    #[test]
    fn a_process_no_longer_held_is_stopped() {
        use std::{
            io::Read,
            process::Stdio,
            time::{Duration, Instant},
        };
        let mut child = command("/bin/sleep")
            .arg("30")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let started = Instant::now();

        drop(Process::new(Some(child)));

        // Its end of the pipe closes only as it ends.
        stdout.read_to_end(&mut Vec::new()).unwrap();
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}
