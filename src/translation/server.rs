//! Running the translation model with llama.cpp.
//!
//! llama.cpp runs in a process of its own, because it cannot be linked together
//! with whisper.cpp: both contain a different version of the same library.

use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use tracing::{debug, warn};
use ureq::Agent;

use super::prompt::Prompt;

/// Loading takes a few seconds from a fast disk, but possibly much longer.
const START_TIMEOUT: Duration = Duration::from_secs(180);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Tokens for the conversation, the sentence and its translation together.
const CONTEXT_TOKENS: &str = "4096";
/// Longest translation. Only reached if the model starts to repeat itself.
const MAX_ANSWER_TOKENS: u32 = 300;

/// A llama.cpp server that only this process can use. Dropping it ends it.
pub struct Server {
    process: Supervised,
    agent: Agent,
    address: String,
    key: String,
}

impl Server {
    /// Starts `program` with `model` and waits until it is loaded.
    pub fn start(program: &Path, model: &Path) -> Result<Self> {
        let port = free_port().context("could not find a free port")?;
        let key = random_key().context("could not generate a key")?;
        let process = spawn(program, model, port, &key)
            .with_context(|| format!("could not start {}", program.display()))?;
        let agent = Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            .proxy(None)
            .build()
            .into();
        let mut server = Self {
            process,
            agent,
            address: format!("http://{}:{port}", Ipv4Addr::LOCALHOST),
            key,
        };
        server.wait_until_ready()?;
        Ok(server)
    }

    /// Answers `prompt` with the most likely text.
    pub fn complete(&self, prompt: &Prompt) -> Result<String> {
        // `cache_prompt` reuses the work for the part shared with the last prompt.
        let (path, body, answer) = match prompt {
            Prompt::Message(message) => (
                "/v1/chat/completions",
                json!({
                    "messages": [{ "role": "user", "content": message }],
                    "temperature": 0,
                    "max_tokens": MAX_ANSWER_TOKENS,
                    "cache_prompt": true,
                }),
                "/choices/0/message/content",
            ),
            Prompt::Text { text, stop } => (
                "/completion",
                json!({
                    "prompt": text,
                    "stop": stop,
                    "temperature": 0,
                    "n_predict": MAX_ANSWER_TOKENS,
                    "cache_prompt": true,
                }),
                "/content",
            ),
        };
        let mut response = self
            .agent
            .post(format!("{}{path}", self.address))
            .header("Authorization", format!("Bearer {}", self.key))
            .send_json(body)
            .context("the translation model did not answer")?;
        let body: Value = response.body_mut().read_json()?;
        body.pointer(answer)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .context("the translation model gave an unexpected answer")
    }

    fn wait_until_ready(&mut self) -> Result<()> {
        let started = Instant::now();
        while started.elapsed() < START_TIMEOUT {
            if let Some(status) = self.process.child.try_wait()? {
                bail!("the translation model could not be loaded ({status})");
            }
            let health = self.agent.get(format!("{}/health", self.address)).call();
            if health.is_ok() {
                debug!("translation model loaded in {:?}", started.elapsed());
                return Ok(());
            }
            thread::sleep(POLL_INTERVAL);
        }
        bail!("the translation model took too long to load")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let result = self
            .process
            .child
            .kill()
            .and_then(|()| self.process.child.wait());
        if let Err(error) = result {
            warn!("could not stop the translation model: {error}");
        }
    }
}

fn spawn(program: &Path, model: &Path, port: u16, key: &str) -> io::Result<Supervised> {
    let start = |mut command: Command| {
        command
            .arg("--model")
            .arg(model)
            .args(["--host", &Ipv4Addr::LOCALHOST.to_string()])
            .args(["--port", &port.to_string()])
            .args(["--ctx-size", CONTEXT_TOKENS])
            .args(["--parallel", "1"])
            .args(["--log-verbosity", "1"])
            .args(["--offline", "--no-ui", "--no-slots"])
            // Unlike arguments, the environment is hidden from other users.
            .env("LLAMA_API_KEY", key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
    };
    start_supervised(program, start)
}

/// A program that ends together with this process, even if this process crashes.
/// Otherwise it would keep occupying the GPU.
struct Supervised {
    child: Child,
    /// Windows ends all processes of a job once nobody holds it any more.
    #[cfg(target_os = "windows")]
    _job: win32job::Job,
    #[cfg(target_os = "macos")]
    _watcher: Watcher,
}

#[cfg(target_os = "linux")]
fn start_supervised(
    program: &Path,
    start: impl Fn(Command) -> io::Result<Child>,
) -> io::Result<Supervised> {
    let mut supervised = Command::new("setpriv");
    supervised.args(["--pdeathsig", "KILL"]).arg(program);
    let child = match start(supervised) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => start(Command::new(program)),
        result => result,
    }?;
    Ok(Supervised { child })
}

#[cfg(target_os = "windows")]
fn start_supervised(
    program: &Path,
    start: impl Fn(Command) -> io::Result<Child>,
) -> io::Result<Supervised> {
    use std::os::windows::io::AsRawHandle as _;
    use std::os::windows::process::CommandExt as _;

    /// Keeps a console window from appearing.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut limits = win32job::ExtendedLimitInfo::new();
    limits.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&limits).map_err(io::Error::other)?;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command.env("PATH", library_path()?);
    let child = start(command)?;
    job.assign_process(child.as_raw_handle() as isize)
        .map_err(io::Error::other)?;
    Ok(Supervised { child, _job: job })
}

/// Where programs find libraries, starting with those that come with Tuuwa. llama.cpp
/// needs the C++ runtime as well, which is not part of Windows.
#[cfg(target_os = "windows")]
fn library_path() -> io::Result<std::ffi::OsString> {
    let program = std::env::current_exe()?;
    let own = program.parent().map(Path::to_owned);
    let others = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(own.into_iter().chain(std::env::split_paths(&others)))
        .map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
fn start_supervised(
    program: &Path,
    start: impl Fn(Command) -> io::Result<Child>,
) -> io::Result<Supervised> {
    let child = start(Command::new(program))?;
    // The system has nothing for this, so a shell waits for the end of its input. That
    // comes when this process is gone, however that happened.
    let watcher = Command::new("/bin/sh")
        .args(["-c", "read -r _; kill -9 \"$0\""])
        .arg(child.id().to_string())
        .stdin(Stdio::piped())
        .spawn()?;
    Ok(Supervised {
        child,
        _watcher: Watcher(watcher),
    })
}

#[cfg(target_os = "macos")]
struct Watcher(Child);

#[cfg(target_os = "macos")]
impl Drop for Watcher {
    fn drop(&mut self) {
        // Its input must not end before, or it could end an unrelated process that
        // was given the same number.
        if let Err(error) = self.0.kill().and_then(|()| self.0.wait()) {
            warn!("could not stop the watcher: {error}");
        }
    }
}

fn free_port() -> io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

fn random_key() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
