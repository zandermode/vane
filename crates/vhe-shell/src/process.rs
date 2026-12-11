//! Sandboxed renderer processes and the per-site renderer pool.
//!
//! Each renderer is a separate OS process started through [`SandboxedChild`]
//! (Job object limits, mitigation policies, pipe-only stdio). The browser sends
//! a render request over its stdin pipe and receives a BGRA frame on its stdout
//! pipe. A renderer that exits or stops answering is treated as crashed, killed,
//! and restarted up to `max_restarts` times before the pool gives up.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::render_protocol::{self, Frame, Request, Response};
use crate::sandbox::{SandboxError, SandboxLimits, SandboxedChild};

#[derive(Clone, Debug)]
pub struct RendererConfig {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub limits: SandboxLimits,
    pub render_timeout: Duration,
    pub max_restarts: u32,
}

impl RendererConfig {
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            arguments: vec!["--render-child".to_owned()],
            limits: SandboxLimits::default(),
            render_timeout: Duration::from_secs(30),
            max_restarts: 2,
        }
    }
}

#[derive(Debug)]
pub enum ProcessError {
    Sandbox(SandboxError),
    Spawn(String),
    Protocol(String),
    Renderer(String),
    Crashed(u32),
    Timeout,
    RestartLimit { origin: String, crashes: u32 },
}

impl ProcessError {
    /// True when the renderer died or stopped responding, so restarting it is
    /// the appropriate recovery step.
    pub fn is_crash(&self) -> bool {
        matches!(
            self,
            ProcessError::Crashed(_) | ProcessError::Timeout | ProcessError::Protocol(_)
        )
    }
}

impl std::fmt::Display for ProcessError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProcessError::Sandbox(error) => write!(formatter, "{error}"),
            ProcessError::Spawn(message) => write!(formatter, "cannot spawn renderer: {message}"),
            ProcessError::Protocol(message) => {
                write!(formatter, "renderer protocol error: {message}")
            }
            ProcessError::Renderer(message) => write!(formatter, "renderer failed: {message}"),
            ProcessError::Crashed(code) => {
                write!(formatter, "renderer crashed with exit code {code}")
            }
            ProcessError::Timeout => write!(formatter, "renderer timed out"),
            ProcessError::RestartLimit { origin, crashes } => {
                write!(
                    formatter,
                    "renderer for {origin} crashed {crashes} times and was not restarted"
                )
            }
        }
    }
}

impl std::error::Error for ProcessError {}

impl From<SandboxError> for ProcessError {
    fn from(error: SandboxError) -> Self {
        ProcessError::Sandbox(error)
    }
}

/// One live sandboxed renderer process.
pub struct RendererProcess {
    child: SandboxedChild,
    reader: BufReader<File>,
    timeout: Duration,
}

impl RendererProcess {
    pub fn spawn(config: &RendererConfig) -> Result<Self, ProcessError> {
        let child = SandboxedChild::spawn(&config.executable, &config.arguments, config.limits)
            .map_err(ProcessError::Sandbox)?;
        let stdout = child.stdout.try_clone().map_err(|error| {
            ProcessError::Spawn(format!("cannot clone renderer stdout: {error}"))
        })?;
        Ok(Self {
            child,
            reader: BufReader::new(stdout),
            timeout: config.render_timeout,
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.pid
    }

    /// Sends a render request and waits for the frame or an error response.
    pub fn render(
        &mut self,
        html: &str,
        css: &str,
        width: u32,
        height: u32,
    ) -> Result<Frame, ProcessError> {
        let request = Request::Render {
            width,
            height,
            html: html.to_owned(),
            css: css.to_owned(),
        };
        render_protocol::write_request(&mut self.child.stdin, &request)
            .map_err(|error| ProcessError::Protocol(error.to_string()))?;
        let response = self.read_response()?;
        match response {
            Response::Frame(frame) => Ok(frame),
            Response::Error(message) => Err(ProcessError::Renderer(message)),
        }
    }

    fn read_response(&mut self) -> Result<Response, ProcessError> {
        let deadline = Instant::now() + self.timeout;
        loop {
            if self.child.stdout_available() > 0 {
                match render_protocol::read_response(&mut self.reader) {
                    Ok(Some(response)) => return Ok(response),
                    Ok(None) => {
                        let code = self.child.try_wait().unwrap_or(1);
                        return Err(ProcessError::Crashed(code));
                    }
                    Err(error) => return Err(ProcessError::Protocol(error.to_string())),
                }
            }
            if let Some(code) = self.child.try_wait() {
                return Err(ProcessError::Crashed(code));
            }
            if Instant::now() >= deadline {
                self.child.kill();
                return Err(ProcessError::Timeout);
            }
            crate::sandbox::poll_pause();
        }
    }

    /// Asks the renderer to exit, then kills it if it does not.
    pub fn shutdown(&mut self) {
        let _ = render_protocol::write_request(&mut self.child.stdin, &Request::Shutdown);
        if self.child.wait(Duration::from_secs(1)).is_none() {
            self.child.kill();
        }
    }

    pub fn kill(&mut self) {
        self.child.kill();
    }
}

struct Slot {
    process: RendererProcess,
    restarts: u32,
}

/// Keeps one renderer per site (origin) and restarts crashed renderers.
pub struct RendererPool {
    config: RendererConfig,
    slots: HashMap<String, Slot>,
    crashes: u32,
}

impl RendererPool {
    pub fn new(config: RendererConfig) -> Self {
        Self {
            config,
            slots: HashMap::new(),
            crashes: 0,
        }
    }

    /// Total number of renderer crashes observed.
    pub fn crashes(&self) -> u32 {
        self.crashes
    }

    /// Number of live renderer processes.
    pub fn live_renderers(&self) -> usize {
        self.slots.len()
    }

    /// Renders `html`/`css` for `origin`, restarting a crashed renderer once.
    pub fn render(
        &mut self,
        origin: &str,
        html: &str,
        css: &str,
        width: u32,
        height: u32,
    ) -> Result<Frame, ProcessError> {
        if !self.slots.contains_key(origin) {
            let process = RendererProcess::spawn(&self.config)?;
            self.slots.insert(
                origin.to_owned(),
                Slot {
                    process,
                    restarts: 0,
                },
            );
        }

        let first = {
            let slot = self
                .slots
                .get_mut(origin)
                .expect("renderer slot was just inserted");
            slot.process.render(html, css, width, height)
        };
        match first {
            Ok(frame) => Ok(frame),
            Err(error) if error.is_crash() => {
                self.crashes += 1;
                let restarts = self.slots.remove(origin).map(|slot| {
                    let restarts = slot.restarts;
                    drop(slot);
                    restarts
                });
                let restarts = restarts.unwrap_or(0);
                if restarts >= self.config.max_restarts {
                    return Err(ProcessError::RestartLimit {
                        origin: origin.to_owned(),
                        crashes: self.crashes,
                    });
                }
                let process = RendererProcess::spawn(&self.config)?;
                self.slots.insert(
                    origin.to_owned(),
                    Slot {
                        process,
                        restarts: restarts + 1,
                    },
                );
                let slot = self
                    .slots
                    .get_mut(origin)
                    .expect("renderer slot was just inserted");
                slot.process.render(html, css, width, height)
            }
            Err(error) => Err(error),
        }
    }

    /// Shuts down every renderer.
    pub fn shutdown(&mut self) {
        for (_, mut slot) in self.slots.drain() {
            slot.process.shutdown();
        }
    }
}

impl Drop for RendererPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::{SandboxLimits, SandboxedChild};

    #[test]
    fn sandboxed_child_runs_and_reports_exit_code() {
        let child = SandboxedChild::spawn(
            std::path::Path::new("cmd.exe"),
            &["/c".to_owned(), "exit".to_owned(), "7".to_owned()],
            SandboxLimits::default(),
        )
        .expect("cmd.exe should spawn under the sandbox");
        assert!(child.pid > 0);
        assert_eq!(child.wait(Duration::from_secs(10)), Some(7));
    }

    #[test]
    fn sandbox_terminates_children_on_drop() {
        // `set /p` blocks reading the inherited stdin pipe until it is closed,
        // which keeps the child alive long enough to observe job termination.
        let child = SandboxedChild::spawn(
            std::path::Path::new("cmd.exe"),
            &[
                "/c".to_owned(),
                "set".to_owned(),
                "/p".to_owned(),
                "value=".to_owned(),
            ],
            SandboxLimits::default(),
        )
        .expect("cmd.exe should spawn under the sandbox");
        let pid = child.pid;
        assert!(pid > 0);
        assert_eq!(child.wait(Duration::from_millis(50)), None);
        drop(child);
        let mut exited = false;
        for _ in 0..200 {
            if !crate::sandbox::process_is_running(pid) {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(exited, "the job must kill the child when it is dropped");
    }
}
