//! Downloading, and starting the new version once this one has closed.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::Duration;

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// Fetches `url` and returns the status and what came. `None` if it cannot be
/// reached.
///
/// Follows the proxy settings in the environment, and trusts whom the system
/// trusts.
pub fn get(url: &str, name: &str, limit: u64, progress: impl Fn(u64)) -> Option<(i32, Vec<u8>)> {
    const PATIENCE: Option<Duration> = Some(Duration::from_secs(30));
    let agent: Agent = Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(name)
        .timeout_resolve(PATIENCE)
        .timeout_connect(PATIENCE)
        .timeout_recv_response(PATIENCE)
        .timeout_per_read(PATIENCE)
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .build()
        .into();
    let response = agent.get(url).call().ok()?;
    let status = response.status().as_u16();
    let mut data = Vec::new();
    if status == 200 {
        let mut body = response.into_body().into_reader();
        let mut chunk = vec![0; 64 << 10];
        while data.len() as u64 <= limit {
            let length = body.read(&mut chunk).ok()?;
            if length == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..length]);
            progress(data.len() as u64);
        }
    }
    Some((status.into(), data))
}

/// Starts `command` as soon as this app has closed, or after ten seconds at the
/// latest.
pub fn start_after_closing<'a>(
    prepare: impl FnOnce(&mut Command) -> &mut Command,
    command: impl IntoIterator<Item = &'a OsStr>,
) -> io::Result<()> {
    const WAIT: &str = r#"
        left=100
        while [ "$left" -gt 0 ] && kill -0 "$0" 2>/dev/null; do
            sleep 0.1
            left=$((left - 1))
        done
        exec "$@""#;
    let mut helper = Command::new("/bin/sh");
    helper.args(["-c", WAIT, &std::process::id().to_string()]).args(command);
    // A group of its own, so that closing a terminal does not end it as well.
    super::start(prepare(&mut helper).process_group(0))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn nothing_starts_before_this_has_closed() {
        let dir = tempfile::tempdir().unwrap();
        let made = dir.path().join("made");
        let command = [OsStr::new("touch"), made.as_os_str()];
        let started = Instant::now();
        start_after_closing(|helper| helper, command).unwrap();
        // This goes on running, so it has to lose patience.
        while !made.exists() {
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(started.elapsed() > Duration::from_secs(9));
    }
}
