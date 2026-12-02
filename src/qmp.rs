use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::Path,
    time::Duration,
};

pub const SOCKET: &str = "qmp.sock";
const TIMEOUT: Duration = Duration::from_secs(5);

pub struct Qmp(BufReader<UnixStream>);

impl Qmp {
    pub fn connect(dir: &Path) -> Result<Option<Self>> {
        let dir = File::open(dir)?;
        let path = format!("/proc/self/fd/{}/{SOCKET}", dir.as_raw_fd());
        let stream = match UnixStream::connect(path) {
            Ok(stream) => stream,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err).context("Gagal membuka soket QMP"),
        };
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut qmp = Self(BufReader::new(stream));
        ensure!(qmp.read()?.get("QMP").is_some(), "Sambutan QMP tidak valid");
        qmp.execute("qmp_capabilities")?;
        Ok(Some(qmp))
    }

    fn read(&mut self) -> Result<Value> {
        let mut line = String::new();
        ensure!(
            self.0
                .read_line(&mut line)
                .context("Gagal membaca respons QMP")?
                > 0,
            "Koneksi QMP ditutup"
        );
        serde_json::from_str(&line).context("Respons QMP bukan JSON yang valid")
    }

    pub fn execute(&mut self, command: &str) -> Result<Value> {
        let stream = self.0.get_mut();
        writeln!(stream, "{}", json!({ "execute": command, "id": command }))?;
        loop {
            let response = self.read()?;
            if response.get("event").is_some() {
                continue;
            }
            ensure!(
                response["id"] == command,
                "ID respons QMP tidak cocok untuk {command}"
            );
            if let Some(value) = response.get("return") {
                return Ok(value.clone());
            }
            bail!("QMP {command}: {}", response["error"]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, thread};

    #[test]
    fn negotiates_capabilities_skips_events_and_returns_errors() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(Qmp::connect(dir.path())?.is_none());
        let listener = UnixListener::bind(dir.path().join(SOCKET))?;
        let server = thread::spawn(move || -> Result<()> {
            let (mut client, _) = listener.accept()?;
            writeln!(client, "{}", json!({"QMP": {}}))?;
            let mut requests = BufReader::new(client.try_clone()?);
            let mut line = String::new();
            for command in ["qmp_capabilities", "query-status", "system_powerdown"] {
                line.clear();
                requests.read_line(&mut line)?;
                assert_eq!(serde_json::from_str::<Value>(&line)?["execute"], command);
                let response = match command {
                    "query-status" => {
                        writeln!(client, "{}", json!({"event": "RESUME"}))?;
                        json!({"return": {"status": "running"}, "id": command})
                    }
                    "system_powerdown" => json!({"error": {"desc": "failed"}, "id": command}),
                    _ => json!({"return": {}, "id": command}),
                };
                writeln!(client, "{response}")?;
            }
            Ok(())
        });
        let mut qmp = Qmp::connect(dir.path())?.context("expected QMP server")?;
        assert_eq!(qmp.execute("query-status")?["status"], "running");
        assert!(
            qmp.execute("system_powerdown")
                .unwrap_err()
                .to_string()
                .contains("failed")
        );
        server.join().unwrap()?;
        Ok(())
    }
}
