//! Empty-CA process smoke test: the one process-level seam of
//! `.scratch/dependency-major-upgrades/spec.md` (Testing Decisions) and the only exception to
//! in-process tests in `CODING_STANDARDS.md` Section 5.
//!
//! A minimal container image has no CA bundle. Two checks prove that the Matter Server keeps
//! working there (spec user stories 11, 13, and 32):
//!
//! 1. **Server smoke:** the built `matter-server` binary starts, and `GET /health` returns `200`.
//! 2. **Factory probe:** this test binary re-executes itself to run the `#[ignore]` helper named by
//!    `HELPER_TEST_NAME`, which builds a client through the outbound HTTP client factory and probes
//!    a loopback mock Thread Border Router REST endpoint, served by the parent, over plain HTTP
//!    through the public Thread diagnostics API. The parent checks the child's libtest output (a
//!    wrong `--exact` name runs zero tests and still exits 0) and the requests its mock served.
//!
//! The empty CA environment (`SSL_CERT_FILE` naming an empty file and `SSL_CERT_DIR` an empty
//! directory) exists only on each child's `Command`, because `std::env::set_var` is `unsafe` in
//! edition 2024. Each child starts from a cleared environment that keeps only `PATH`, so no
//! inherited variable (a proxy, or a Matter Server option such as `PORT`) can change the outcome.
//! Children use ephemeral loopback ports and a scoped scratch directory under
//! `target/test-scratch/`, every wait is bounded, and a guard kills and reaps each child on every
//! exit path, including a panic. Phase 1's `reqwest` 0.12 bundles its trust anchors, so these
//! checks guard Phase 2, which must keep client construction independent of the system CA store
//! (spec Implementation Decision 5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use matter_rs_server::HealthStatusResponse;
use rs_matter_ws_controller::http_client::build_outbound_http_client;
use rs_matter_ws_controller::thread_diag::{
    OtbrDiagnosticsApi, fetch_otbr_active_dataset, probe_otbr_rest,
};

/// Bound on a child's start-up (until it announces its listen address) and on its whole run.
const CHILD_TIMEOUT: Duration = Duration::from_secs(60);
/// Bound on connecting, and on each socket read or write, in one HTTP exchange.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound on collecting the rest of an exited child's output.
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Start of the line the Matter Server logs to stderr for each TCP listener it binds.
const LISTEN_ANNOUNCEMENT: &str = "Webserver listening on http://";

/// Name of the `#[ignore]` helper test below, which the parent runs alone in a child process.
const HELPER_TEST_NAME: &str = "helper_probes_thread_border_router_rest_with_factory_built_client";
/// Test-only variable that hands the helper child the address of the parent's mock endpoint.
const OTBR_REST_ADDR_ENV: &str = "COMPAT_EMPTY_CA_SMOKE_OTBR_REST_ADDR";

const MOCK_NETWORK_NAME: &str = "OpenThread-EmptyCa";
const MOCK_EXT_PAN_ID: [u8; 8] = [0xde, 0xad, 0x00, 0xbe, 0xef, 0x00, 0xca, 0xfe];
const MOCK_OTBR_NODE_JSON: &str =
    r#"{"NetworkName":"OpenThread-EmptyCa","ExtPanId":"dead00beef00cafe"}"#;
const MOCK_ACTIVE_DATASET_HEX: &str = "0E080000000000010000000300000F35060004001FFFE0";

#[test]
fn matter_server_binary_starts_and_serves_health_under_empty_ca_environment() {
    let scratch = ScopedScratchDir::new("empty-ca-matter-server");
    let environment = EmptyCaEnvironment::create(scratch.path());
    let mut command = environment.command(env!("CARGO_BIN_EXE_matter-server"));
    command
        .arg("--storage-path")
        .arg(scratch.path().join("storage"))
        .args(["--listen-address", "127.0.0.1", "--port", "0"])
        // Never contact the network DCL. Start-up still builds its outbound HTTP clients,
        // including the DCL client of `rs-matter-controller`.
        .args(["--dcl-offline", "--log-level", "info"]);
    let mut server = ChildProcessGuard::spawn("matter-server", command);

    let announcement = server.wait_for_stderr_line(LISTEN_ANNOUNCEMENT, CHILD_TIMEOUT);
    let addr: SocketAddr = announcement
        .split(LISTEN_ANNOUNCEMENT)
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|addr| addr.parse().ok())
        .unwrap_or_else(|| panic!("unparsable listen announcement `{announcement}`"));
    assert!(
        addr.ip().is_loopback() && addr.port() != 0,
        "the Matter Server must listen on an ephemeral loopback port, got {addr}"
    );

    let response = http_get(addr, "/health").unwrap_or_else(|err| {
        panic!(
            "GET /health on {addr} failed: {err}\n{}",
            server.transcript()
        )
    });
    assert_eq!(
        response.status_code,
        200,
        "GET /health must return 200\n{}",
        server.transcript()
    );
    let health: HealthStatusResponse = serde_json::from_slice(&response.body)
        .unwrap_or_else(|err| panic!("GET /health returned an invalid payload: {err}"));
    assert_eq!(
        health,
        HealthStatusResponse {
            version: env!("CARGO_PKG_VERSION").to_string(),
            node_count: 0,
        }
    );
    server.assert_running();
}

#[test]
fn factory_built_client_probes_thread_border_router_rest_over_plain_http_under_empty_ca_environment()
 {
    let scratch = ScopedScratchDir::new("empty-ca-factory-probe");
    let environment = EmptyCaEnvironment::create(scratch.path());
    let otbr = LoopbackOtbrRestServer::start();
    let mut command = helper_child_command(&environment, HELPER_TEST_NAME);
    command.env(OTBR_REST_ADDR_ENV, otbr.addr.to_string());
    let mut helper = ChildProcessGuard::spawn("factory probe helper", command);

    let status = helper.wait_for_exit(CHILD_TIMEOUT);
    if let Err(problem) = verify_helper_ran_and_passed(status.success(), &helper.stdout()) {
        panic!("{problem}\n{}", helper.transcript());
    }
    // libtest also reports a pass for a helper that returned before probing; only the requests
    // the mock served prove that the probe ran.
    assert_eq!(
        otbr.request_lines(),
        [
            "GET /node HTTP/1.1",
            "GET /api/diagnostics HTTP/1.1",
            "GET /node/dataset/active HTTP/1.1",
        ],
        "the helper's probes must reach the mock endpoint as plain HTTP/1.1 requests\n{}",
        helper.transcript()
    );
}

#[test]
fn bite_helper_run_verification_rejects_a_child_that_ran_zero_tests() {
    let scratch = ScopedScratchDir::new("empty-ca-bite");
    let environment = EmptyCaEnvironment::create(scratch.path());
    let renamed = format!("{HELPER_TEST_NAME}_renamed");
    let mut child = ChildProcessGuard::spawn(
        "renamed helper",
        helper_child_command(&environment, &renamed),
    );

    let status = child.wait_for_exit(CHILD_TIMEOUT);
    let stdout = child.stdout();
    assert!(
        status.success()
            && stdout
                .lines()
                .any(|line| line.trim_end() == "running 0 tests"),
        "premise: libtest runs zero tests for an unknown `--exact` name and still exits 0\n{}",
        child.transcript()
    );
    let problem = verify_helper_ran_and_passed(status.success(), &stdout)
        .expect_err("the verification must reject a child that ran zero tests");
    for part in ["running 1 test", HELPER_TEST_NAME, "1 passed; 0 failed"] {
        assert!(
            problem.contains(part),
            "the rejection must name `{part}`: {problem}"
        );
    }
}

/// Child-process helper of the factory probe test; see the module docs. Run without the mock
/// address (for example under `--include-ignored`), it returns without probing.
#[tokio::test]
#[ignore = "child-process helper: the empty-CA factory probe test runs it through std::env::current_exe()"]
async fn helper_probes_thread_border_router_rest_with_factory_built_client() {
    let Some(otbr_addr) = std::env::var_os(OTBR_REST_ADDR_ENV) else {
        eprintln!("{OTBR_REST_ADDR_ENV} is unset: this helper only runs as a child of its parent");
        return;
    };
    let otbr_addr: SocketAddr = otbr_addr
        .to_str()
        .and_then(|addr| addr.parse().ok())
        .unwrap_or_else(|| panic!("{OTBR_REST_ADDR_ENV} must hold a socket address"));
    assert_empty_ca_environment();

    let http = build_outbound_http_client()
        .expect("the outbound HTTP client factory must build a client without any CA bundle");
    let capability = probe_otbr_rest(
        &http,
        &otbr_addr.ip().to_string(),
        otbr_addr.port(),
        HTTP_TIMEOUT,
    )
    .await
    .expect("probe_otbr_rest must detect the mock Thread Border Router REST endpoint");
    assert_eq!(capability.base_url, format!("http://{otbr_addr}"));
    assert_eq!(capability.network_name, MOCK_NETWORK_NAME);
    assert_eq!(capability.ext_pan_id, MOCK_EXT_PAN_ID);
    assert_eq!(capability.diagnostics_api, OtbrDiagnosticsApi::Collection);

    let active_dataset = fetch_otbr_active_dataset(&http, &capability.base_url, HTTP_TIMEOUT)
        .await
        .expect("fetch_otbr_active_dataset must succeed over plain HTTP");
    assert_eq!(active_dataset.as_deref(), Some(MOCK_ACTIVE_DATASET_HEX));
}

/// Assert that this process sees an empty CA environment.
fn assert_empty_ca_environment() {
    let cert_file = PathBuf::from(std::env::var_os("SSL_CERT_FILE").expect("SSL_CERT_FILE set"));
    let cert_dir = PathBuf::from(std::env::var_os("SSL_CERT_DIR").expect("SSL_CERT_DIR set"));
    let metadata = fs::metadata(&cert_file).expect("SSL_CERT_FILE must exist");
    assert!(
        metadata.is_file() && metadata.len() == 0,
        "SSL_CERT_FILE must name an empty file: {}",
        cert_file.display()
    );
    let mut entries = fs::read_dir(&cert_dir).expect("SSL_CERT_DIR must be a directory");
    assert!(
        entries.next().is_none(),
        "SSL_CERT_DIR must name an empty directory: {}",
        cert_dir.display()
    );
}

/// Check from a helper child's exit status and libtest stdout that it ran exactly the test named
/// by `HELPER_TEST_NAME` and that the test passed. The exit status alone proves nothing: a wrong
/// `--exact` name runs zero tests and still exits 0.
fn verify_helper_ran_and_passed(
    exited_successfully: bool,
    libtest_stdout: &str,
) -> Result<(), String> {
    let passed_line = format!("test {HELPER_TEST_NAME} ... ok");
    let lines: Vec<&str> = libtest_stdout.lines().map(str::trim_end).collect();
    let mut problems = Vec::new();
    if !exited_successfully {
        problems.push("the helper child exited unsuccessfully".to_string());
    }
    if !lines.contains(&"running 1 test") {
        problems.push("libtest did not report `running 1 test`".to_string());
    }
    if !lines.contains(&passed_line.as_str()) {
        problems.push(format!("libtest did not report `{passed_line}`"));
    }
    if !lines
        .iter()
        .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed;"))
    {
        problems.push("libtest did not report `test result: ok. 1 passed; 0 failed;`".to_string());
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// A `Command` that re-executes this test binary to run exactly the ignored test `test_name`.
fn helper_child_command(environment: &EmptyCaEnvironment, test_name: &str) -> Command {
    let test_binary = std::env::current_exe().expect("path of the running test binary");
    let mut command = environment.command(test_binary);
    command.args([
        "--ignored",
        "--exact",
        test_name,
        "--nocapture",
        "--test-threads=1",
    ]);
    command
}

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Scoped scratch directory under the git-ignored workspace `target/test-scratch/`, removed on drop.
struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    fn new(prefix: &str) -> Self {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let id = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = workspace_root
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{}-{id}", std::process::id()));
        if path.exists() {
            drop(fs::remove_dir_all(&path));
        }
        fs::create_dir_all(&path).expect("create scratch dir under target/");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedScratchDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

/// Empty CA environment in a scratch directory, as in a minimal container image without a CA
/// bundle, plus a scratch home and temporary directory for the children.
struct EmptyCaEnvironment {
    work_dir: PathBuf,
    cert_file: PathBuf,
    cert_dir: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
}

impl EmptyCaEnvironment {
    fn create(scratch: &Path) -> Self {
        let environment = Self {
            work_dir: scratch.to_path_buf(),
            cert_file: scratch.join("empty-ca-bundle.pem"),
            cert_dir: scratch.join("empty-ca-certs"),
            home: scratch.join("home"),
            tmp: scratch.join("tmp"),
        };
        for dir in [&environment.cert_dir, &environment.home, &environment.tmp] {
            fs::create_dir_all(dir).expect("create scratch subdirectory");
        }
        fs::write(&environment.cert_file, b"").expect("create the empty CA bundle file");
        environment
    }

    /// A `Command` for `program` that starts from a cleared environment and gets only `PATH`, the
    /// empty CA environment, and a scratch `HOME`, `TMPDIR`, and working directory.
    fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        command
            .env("HOME", &self.home)
            .env("TMPDIR", &self.tmp)
            .env("SSL_CERT_FILE", &self.cert_file)
            .env("SSL_CERT_DIR", &self.cert_dir)
            .current_dir(&self.work_dir);
        command
    }
}

/// Child process that is killed and reaped when the guard drops, on every exit path including a
/// panic. Background threads drain its stdout and stderr, so a full pipe can never stall it.
struct ChildProcessGuard {
    name: &'static str,
    child: Child,
    stdout: CapturedOutput,
    stderr: CapturedOutput,
}

impl ChildProcessGuard {
    fn spawn(name: &'static str, mut command: Command) -> Self {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = command
            .spawn()
            .unwrap_or_else(|err| panic!("failed to spawn the {name}: {err}"));
        // The guard owns the child before anything else can panic.
        let mut guard = Self {
            name,
            child,
            stdout: CapturedOutput::default(),
            stderr: CapturedOutput::default(),
        };
        guard.stdout.drain_from(guard.child.stdout.take());
        guard.stderr.drain_from(guard.child.stderr.take());
        guard
    }

    /// Wait until the child writes a complete stderr line containing `needle`, and return it.
    fn wait_for_stderr_line(&mut self, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let stderr = self.stderr.text();
            if let Some(line) = stderr
                .split_inclusive('\n')
                .find(|line| line.ends_with('\n') && line.contains(needle))
            {
                return line.trim_end().to_string();
            }
            if let Some(status) = self.try_status() {
                panic!(
                    "the {} exited with {status} before logging `{needle}`\n{}",
                    self.name,
                    self.transcript()
                );
            }
            assert!(
                Instant::now() < deadline,
                "the {} did not log `{needle}` within {timeout:?}\n{}",
                self.name,
                self.transcript()
            );
            thread::sleep(POLL_INTERVAL);
        }
    }

    /// Wait until the child exits, then until its remaining output is captured.
    fn wait_for_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.try_status() {
                self.stdout.wait_drained(OUTPUT_DRAIN_TIMEOUT);
                self.stderr.wait_drained(OUTPUT_DRAIN_TIMEOUT);
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "the {} did not exit within {timeout:?}\n{}",
                self.name,
                self.transcript()
            );
            thread::sleep(POLL_INTERVAL);
        }
    }

    fn assert_running(&mut self) {
        if let Some(status) = self.try_status() {
            panic!(
                "the {} exited unexpectedly with {status}\n{}",
                self.name,
                self.transcript()
            );
        }
    }

    fn try_status(&mut self) -> Option<ExitStatus> {
        self.child
            .try_wait()
            .unwrap_or_else(|err| panic!("failed to poll the {}: {err}", self.name))
    }

    fn stdout(&self) -> String {
        self.stdout.text()
    }

    fn transcript(&self) -> String {
        format!(
            "--- {name} stdout ---\n{}\n--- {name} stderr ---\n{}",
            self.stdout.text(),
            self.stderr.text(),
            name = self.name
        )
    }
}

impl Drop for ChildProcessGuard {
    fn drop(&mut self) {
        // `kill` is a no-op for a child that was already reaped, and `wait` reaps a killed one.
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

/// Output of one child pipe, copied by a background thread until the child closes the pipe.
#[derive(Default)]
struct CapturedOutput {
    bytes: Arc<Mutex<Vec<u8>>>,
    drained: Option<mpsc::Receiver<()>>,
}

impl CapturedOutput {
    fn drain_from(&mut self, pipe: Option<impl Read + Send + 'static>) {
        let Some(mut pipe) = pipe else {
            return;
        };
        let bytes = Arc::clone(&self.bytes);
        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        self.drained = Some(drained_rx);
        thread::spawn(move || {
            // Dropping the sender at end of input wakes `wait_drained`.
            let _drained_tx = drained_tx;
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => lock(&bytes).extend_from_slice(&chunk[..n]),
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
    }

    fn wait_drained(&self, timeout: Duration) {
        if let Some(drained) = &self.drained {
            drained.recv_timeout(timeout).ok();
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&lock(&self.bytes)).into_owned()
    }
}

/// Loopback mock Thread Border Router REST endpoint (plain HTTP/1.1) on an ephemeral port. It
/// answers one request per connection with `Connection: close` and records each request line.
struct LoopbackOtbrRestServer {
    addr: SocketAddr,
    request_lines: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl LoopbackOtbrRestServer {
    fn start() -> Self {
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind an ephemeral loopback port");
        // Polling a non-blocking listener lets `drop` stop the accept loop without a wake-up call.
        listener
            .set_nonblocking(true)
            .expect("non-blocking listener");
        let addr = listener.local_addr().expect("mock endpoint address");
        let request_lines = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let accept_thread = thread::spawn({
            let request_lines = Arc::clone(&request_lines);
            let stop = Arc::clone(&stop);
            move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            serve_otbr_rest_request(stream, &request_lines).ok();
                        }
                        Err(_) => thread::sleep(POLL_INTERVAL),
                    }
                }
            }
        });
        Self {
            addr,
            request_lines,
            stop,
            accept_thread: Some(accept_thread),
        }
    }

    fn request_lines(&self) -> Vec<String> {
        lock(&self.request_lines).clone()
    }
}

impl Drop for LoopbackOtbrRestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(accept_thread) = self.accept_thread.take() {
            accept_thread.join().ok();
        }
    }
}

fn serve_otbr_rest_request(
    mut stream: TcpStream,
    request_lines: &Mutex<Vec<String>>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT))?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT))?;
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        head.extend_from_slice(&chunk[..n]);
    }
    let request_line = String::from_utf8_lossy(&head)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    let (status, content_type, body) = match request_line.split_whitespace().nth(1) {
        Some("/node") => ("200 OK", "application/json", MOCK_OTBR_NODE_JSON),
        Some("/api/diagnostics") => ("200 OK", "application/json", "[]"),
        Some("/node/dataset/active") => ("200 OK", "text/plain", MOCK_ACTIVE_DATASET_HEX),
        _ => ("404 Not Found", "application/json", "{}"),
    };
    lock(request_lines).push(request_line);
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

struct HttpResponse {
    status_code: u16,
    body: Vec<u8>,
}

/// Minimal blocking HTTP/1.1 `GET` with bounded connect, read, and write timeouts.
fn http_get(addr: SocketAddr, path: &str) -> io::Result<HttpResponse> {
    let mut stream = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT)?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT))?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT))?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    let head_end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| io::Error::other("HTTP response without a header terminator"))?;
    let status_code = String::from_utf8_lossy(&response[..head_end])
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| io::Error::other("HTTP response without a status code"))?;
    Ok(HttpResponse {
        status_code,
        body: response[head_end + 4..].to_vec(),
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
