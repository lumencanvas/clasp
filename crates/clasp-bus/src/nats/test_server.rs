//! A nats-server a test starts, stops and restarts, from `NATS_SERVER_BIN`.

/// A nats-server a test starts and stops.
pub(super) struct Server {
    bin: String,
    port: u16,
    child: std::process::Child,
}

impl Server {
    pub(super) fn start(bin: &str, port: u16) -> Self {
        let child = std::process::Command::new(bin)
            .args(["-a", "127.0.0.1", "-p", &port.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start nats-server");
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Self {
            bin: bin.to_string(),
            port,
            child,
        }
    }

    pub(super) fn restart(&mut self) {
        self.stop();
        *self = Self::start(&self.bin.clone(), self.port);
    }

    pub(super) fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}
