//! Helpers for tests that run the real `clasp-relay` binary as a child process.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// A running relay process. Killed on drop so a failing test leaves nothing
/// behind.
pub struct RelayProcess {
    child: Child,
    pub ws_port: u16,
    log_path: PathBuf,
    // Working directory of the child, removed when the test ends.
    _dir: tempfile::TempDir,
}

/// Ask the OS for a free TCP port on localhost.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind an ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

impl RelayProcess {
    /// Start the relay on a free WebSocket port with `extra_args` appended and
    /// wait until the port accepts connections.
    pub fn start(extra_args: &[&str]) -> Self {
        let relay = Self::spawn(extra_args);
        relay.wait_until_listening(Duration::from_secs(20));
        relay
    }

    /// [`start`](Self::start), after `prepare` has filled the relay's
    /// working directory.
    pub fn start_with(extra_args: &[&str], prepare: impl FnOnce(&Path)) -> Self {
        let relay = Self::spawn_with(extra_args, prepare);
        relay.wait_until_listening(Duration::from_secs(20));
        relay
    }

    /// Start the relay without waiting for it to listen. Used for runs that
    /// are expected to fail at startup.
    pub fn spawn(extra_args: &[&str]) -> Self {
        Self::spawn_with(extra_args, |_| {})
    }

    /// [`spawn`](Self::spawn), after `prepare` has filled the relay's working
    /// directory (empty otherwise).
    pub fn spawn_with(extra_args: &[&str], prepare: impl FnOnce(&Path)) -> Self {
        let ws_port = free_port();
        // Run in a directory of the test's own, so nothing in this crate's
        // tree (such as ./config) affects the relay.
        let dir = tempfile::tempdir().expect("temp dir");
        prepare(dir.path());
        let log_path = dir.path().join("relay.log");
        let log = std::fs::File::create(&log_path).expect("create log file");

        let child = Command::new(env!("CARGO_BIN_EXE_clasp-relay"))
            .current_dir(dir.path())
            .args(["--host", "127.0.0.1"])
            .args(["--ws-port", &ws_port.to_string()])
            .args(extra_args)
            // Cluster settings come from the arguments of each test only.
            .env_remove("POD_ID")
            .env_remove("NATS_URL")
            .env_remove("NATS_USER")
            .env_remove("NATS_PASSWORD")
            .env_remove("NATS_TOKEN")
            .env_remove("NATS_CREDS")
            .env_remove("LOG_FORMAT")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(log.try_clone().expect("clone log handle"))
            .stderr(log)
            .spawn()
            .expect("spawn clasp-relay");

        Self {
            child,
            ws_port,
            log_path,
            _dir: dir,
        }
    }

    pub fn url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.ws_port)
    }

    /// The relay's working directory.
    pub fn dir(&self) -> &Path {
        self._dir.path()
    }

    /// Everything the relay has written to stdout and stderr so far.
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    /// The log once it holds `line`, or after 5 s whatever it holds. The
    /// relay writes its log from a thread of its own, so a line it logs at
    /// startup can reach the file after the port is open.
    pub fn log_with(&self, line: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let log = self.log();
            if log.contains(line) || Instant::now() >= deadline {
                return log;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_until_listening(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if std::net::TcpStream::connect(("127.0.0.1", self.ws_port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!(
            "relay did not listen on port {} within {:?}. Log:\n{}",
            self.ws_port,
            timeout,
            self.log()
        );
    }

    /// Send SIGTERM, as an orchestrator does when it stops a pod.
    #[cfg(unix)]
    pub fn sigterm(&self) {
        let status = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .expect("run kill");
        assert!(status.success(), "kill -TERM failed");
    }

    /// Wait for the process to exit. Returns its status and how long the wait
    /// took, or `None` if it is still running after `timeout`.
    pub fn wait_for_exit(&mut self, timeout: Duration) -> Option<(ExitStatus, Duration)> {
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("poll child") {
                return Some((status, started.elapsed()));
            }
            if started.elapsed() >= timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl RelayProcess {
    /// SIGKILL the process and reap it, as a crashed pod or `kill -9` does:
    /// no shutdown code runs.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for RelayProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
