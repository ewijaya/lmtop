//! Bounded, non-interactive agy invocations. The application never handles
//! the CLI's credentials or retains its diagnostic stream.

use super::{expand, home};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) fn binary(configured: Option<&Path>) -> Option<PathBuf> {
    let program = if cfg!(windows) { "agy.exe" } else { "agy" };
    if let Some(path) = configured {
        return std::path::absolute(expand(path)).ok();
    }
    let paths = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&paths)
        .map(|p| p.join(program))
        .chain(home().map(|p| p.join(".local/bin").join(program)))
        .find(|p| p.is_file())
        .and_then(|p| std::path::absolute(p).ok())
}

pub(super) struct Output {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub completed_at: chrono::DateTime<chrono::Utc>,
}

pub(super) trait Spawner: Send {
    fn run(&self, path: &Path, args: &[&str], timeout: Duration) -> Result<Output, &'static str>;
}

pub(super) struct Agy;

impl Spawner for Agy {
    fn run(&self, path: &Path, args: &[&str], timeout: Duration) -> Result<Output, &'static str> {
        let deadline = Instant::now() + timeout;
        let mut child = Command::new(path)
            .args(args)
            .current_dir(home().ok_or("home directory unavailable")?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "could not start agy")?;
        let result = collect(&mut child, deadline);
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

fn collect(child: &mut Child, deadline: Instant) -> Result<Output, &'static str> {
    // Drain while the process runs, including outputs larger than a pipe.
    // Bound both the allocation and the wait for EOF.
    const LIMIT: u64 = 1024 * 1024;
    let mut pipe = child
        .stdout
        .take()
        .ok_or("agy stdout unavailable")?
        .take(LIMIT + 1);
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let mut data = Vec::new();
            let result = pipe.read_to_end(&mut data).map(|_| data);
            let _ = tx.send(result);
        })
        .map_err(|_| "could not read agy stdout")?;
    let stdout = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| "agy timed out")?
        .map_err(|_| "could not read agy stdout")?;
    if stdout.len() as u64 > LIMIT {
        return Err("agy output exceeded limit");
    }
    loop {
        if let Some(status) = child.try_wait().map_err(|_| "could not wait for agy")? {
            return Ok(Output {
                code: status.code(),
                completed_at: chrono::Utc::now(),
                stdout,
            });
        }
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or("agy timed out")?;
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
}
