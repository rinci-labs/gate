//! Runs a VPN client's command line: absolute path, no shell, no console window, bounded time
//! and output.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::Res;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// More than any status report; a client that prints more is misbehaving.
const MAX_OUTPUT: u64 = 1 << 20;

pub struct Output {
    pub ok: bool,
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// Standard output, or the client's own error message.
    pub fn into_result(self) -> Res<String> {
        if self.ok {
            return Ok(self.stdout);
        }
        let said = [&self.stderr, &self.stdout].into_iter().map(|s| s.trim()).find(|s| !s.is_empty());
        Err(match said {
            Some(message) => message.trim_start_matches("Error: ").to_owned(),
            None => format!("Stopped with code {}", self.code),
        })
    }
}

fn collect(pipe: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.take(MAX_OUTPUT).read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

pub fn run(exe: &Path, args: &[&str], timeout: Duration) -> Res<Output> {
    debug_assert!(exe.is_absolute());
    let name = exe.file_stem().unwrap_or_default().to_string_lossy();
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not start {name}: {e}"))?;
    let stdout = collect(child.stdout.take().expect("stdout is piped"));
    let stderr = collect(child.stderr.take().expect("stderr is piped"));

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{name} did not answer"));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // A browser the client started can hold the pipe open after the client exits, so this does
    // not wait for the end of the stream forever.
    let grace = Duration::from_millis(500);
    Ok(Output {
        ok: status.success(),
        code: status.code().unwrap_or(-1),
        stdout: stdout.recv_timeout(grace).unwrap_or_default(),
        stderr: stderr.recv_timeout(grace).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::system32;

    #[test]
    fn slow_process_is_killed_at_the_deadline() {
        let start = Instant::now();
        let out = run(&system32().join("ping.exe"), &["-n", "30", "127.0.0.1"], Duration::from_millis(300));
        assert!(out.is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn failure_carries_the_client_message() {
        let out = Output { ok: false, code: 1, stdout: String::new(), stderr: "Error: Not found.\n".into() };
        assert_eq!(out.into_result().unwrap_err(), "Not found.");
    }
}
