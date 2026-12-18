//! What the tests of `quiddity-node` share.
#![allow(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;

use quiddity_node::keyring::Keyring;
use quiddity_node::store::Store;

/// Where the device that keeps `graph` keeps its key: beside it, and its own,
/// so that a test never touches the real key and each graph is a device.
pub fn keys(graph: &Path) -> PathBuf {
    let mut name = graph.file_name().unwrap().to_owned();
    name.push(".config");
    graph.with_file_name(name)
}

/// The store of the graph in `dir`, for the device that keeps it.
pub fn store(dir: &Path) -> Store {
    Store::new(dir, Keyring::new(keys(dir)))
}

/// Stops a server the way a person would, with Ctrl-C, and waits for it to
/// finish. A killed process never writes the coverage it has gathered, so a
/// test that kills the server leaves what only the server runs (`serve`)
/// looking untested. One that doesn't stop within a few seconds is killed.
#[cfg(unix)]
#[allow(dead_code, reason = "only some tests run a server themselves")]
pub fn interrupt(child: &mut std::process::Child) {
    use std::time::{Duration, Instant};
    drop(
        Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status(),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(child.kill());
    drop(child.wait());
}

/// Stops the server it holds when dropped, so that a failed assertion doesn't
/// leave it running.
#[cfg(unix)]
#[allow(dead_code, reason = "only some tests run a server themselves")]
pub struct Server(pub std::process::Child);

#[cfg(unix)]
impl Drop for Server {
    fn drop(&mut self) {
        interrupt(&mut self.0);
    }
}

/// Starts `server`, which is `serve --export`, and sends it SIGUSR1, returning what it printed
/// to stdout and to stderr once a line of either contains `wait_for`, then
/// stops it. A line that never comes fails the test after a few seconds,
/// rather than hanging it: a mutant that breaks the export would otherwise
/// cost the mutation run its whole timeout.
#[cfg(unix)]
#[allow(dead_code, reason = "not every test starts a server")]
pub fn serve_and_export(server: &mut Command, wait_for: &str) -> (String, String) {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;
    let mut child = server
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (stdout, stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let server = Server(child);
    // Each stream is read on its own thread, which ends when the server does.
    let (lines, heard) = mpsc::channel();
    for (is_stderr, stream) in [
        (false, Box::new(stdout) as Box<dyn std::io::Read + Send>),
        (true, Box::new(stderr)),
    ] {
        let lines = lines.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if lines.send((is_stderr, line)).is_err() {
                    break;
                }
            }
        });
    }
    let next = || heard.recv_timeout(Duration::from_secs(10));

    let (_, first) = next().expect("serve said nothing");
    assert!(first.starts_with("serving "), "{first:?}");
    assert!(
        Command::new("kill")
            .args(["-USR1", &server.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let (mut said, mut logged) = (String::new(), String::new());
    loop {
        let (is_stderr, line) =
            next().unwrap_or_else(|_| panic!("no {wait_for:?}: {said}{logged}"));
        let seen = if is_stderr { &mut logged } else { &mut said };
        seen.push_str(&line);
        seen.push('\n');
        if line.contains(wait_for) {
            return (said, logged);
        }
    }
}
