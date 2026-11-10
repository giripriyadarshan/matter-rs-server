//! Dynamic log-level reload (`LogLevelValue`, `DynamicLogController`) and 7-day rotating file logger (`RotatingFileLogger`).

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use rs_matter_ws_client::LogLevelResponse;
use serde::{Deserialize, Serialize};
use tracing::field::{Field, Visit};
use tracing::metadata::LevelFilter;
use tracing::subscriber::Interest;
use tracing::{Event, Metadata, Subscriber};
use tracing_subscriber::Registry;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
use tracing_subscriber::reload;
use tracing_subscriber::util::SubscriberInitExt as _;

/// Number of daily rotated log backup files retained on disk (`.1` through `.7`).
pub const LOG_BACKUP_COUNT: usize = 7;

/// Automatic rotation interval for [`RotatingFileLogger`] (24 hours).
pub const LOG_ROTATION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Default log level when `--log-level` / `LOG_LEVEL` is omitted.
pub const DEFAULT_LOG_LEVEL: LogLevelValue = LogLevelValue::Info;

/// Typed errors returned by [`LogLevelValue`], [`DynamicLogController`], and [`RotatingFileLogger`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoggingError {
    /// Unrecognized log level string.
    #[error(
        "Invalid log level `{0}`. Expected one of: critical, fatal, error, warn, warning, notice, info, debug, verbose."
    )]
    InvalidLogLevel(String),

    /// Log file path lacks a valid file name.
    #[error("Invalid log file path `{0}`: path must include a non-empty file name")]
    InvalidLogFilePath(String),

    /// Underlying filesystem or I/O error.
    #[error("Logging I/O error: {0}")]
    Io(String),

    /// Tracing subscriber filter reload error.
    #[error("Tracing subscriber reload error: {0}")]
    Reload(String),
}

/// Raw serde carrier for [`LogLevelValue`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RawLogLevelValue(pub String);

/// Normalized server log level (`"critical" | "error" | "warning" | "notice" | "info" | "debug"`).
///
/// Accepts `"fatal"` (normalized to `"critical"`), `"warn"` (normalized to `"warning"`),
/// and `"verbose"` (normalized to `"debug"`), case-insensitively.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawLogLevelValue", into = "String")]
pub enum LogLevelValue {
    /// Critical / fatal conditions (`"critical"`).
    Critical,
    /// Error conditions (`"error"`).
    Error,
    /// Warning conditions (`"warning"`, also parsed from `"warn"`).
    Warning,
    /// Normal but significant conditions (`"notice"`).
    Notice,
    /// Informational messages (`"info"`).
    Info,
    /// Debug / verbose messages (`"debug"`).
    Debug,
}

/// Type alias matching `ADR-0001` naming.
pub type ServerLogLevel = LogLevelValue;

/// Type alias for settable log level inputs (`ADR-0001`).
pub type SettableLogLevel = LogLevelValue;

impl LogLevelValue {
    /// Alias constant for [`LogLevelValue::Warning`].
    #[allow(non_upper_case_globals)]
    pub const Warn: Self = Self::Warning;

    /// Parse and normalize a log level string into a [`LogLevelValue`].
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self, LoggingError> {
        Self::parse(raw.as_ref())
    }

    /// Parse and normalize a log level string into a [`LogLevelValue`].
    pub fn parse(raw: &str) -> Result<Self, LoggingError> {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "critical" | "fatal" => Ok(Self::Critical),
            "error" => Ok(Self::Error),
            "warn" | "warning" => Ok(Self::Warning),
            "notice" => Ok(Self::Notice),
            "info" => Ok(Self::Info),
            "debug" | "verbose" => Ok(Self::Debug),
            _ => Err(LoggingError::InvalidLogLevel(raw.to_string())),
        }
    }

    /// Validate this [`LogLevelValue`].
    pub const fn validate(self) -> Result<Self, LoggingError> {
        Ok(self)
    }

    /// Canonical lowercase wire string for this log level.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Notice => "notice",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }

    /// Map this log level to a `tracing::metadata::LevelFilter`.
    #[must_use]
    pub const fn to_level_filter(self) -> LevelFilter {
        match self {
            Self::Critical | Self::Error => LevelFilter::ERROR,
            Self::Warning => LevelFilter::WARN,
            Self::Notice | Self::Info => LevelFilter::INFO,
            Self::Debug => LevelFilter::DEBUG,
        }
    }

    /// Map a `tracing::Level` to the corresponding [`LogLevelValue`].
    #[must_use]
    pub const fn from_tracing_level(level: tracing::Level) -> Self {
        match level {
            tracing::Level::ERROR => Self::Error,
            tracing::Level::WARN => Self::Warning,
            tracing::Level::INFO => Self::Info,
            tracing::Level::DEBUG | tracing::Level::TRACE => Self::Debug,
        }
    }

    /// Check whether an event at `event_level` passes this threshold.
    #[must_use]
    pub const fn allows(self, event_level: Self) -> bool {
        (event_level as u8) <= (self as u8)
    }
}

impl Default for LogLevelValue {
    /// Returns [`DEFAULT_LOG_LEVEL`], the only definition of the default log level.
    fn default() -> Self {
        DEFAULT_LOG_LEVEL
    }
}

impl From<tracing::Level> for LogLevelValue {
    fn from(level: tracing::Level) -> Self {
        Self::from_tracing_level(level)
    }
}

impl From<&tracing::Level> for LogLevelValue {
    fn from(level: &tracing::Level) -> Self {
        Self::from_tracing_level(*level)
    }
}

impl fmt::Display for LogLevelValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LogLevelValue {
    type Err = LoggingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<&str> for LogLevelValue {
    type Error = LoggingError;

    fn try_from(value: &str) -> Result<Self, LoggingError> {
        Self::parse(value)
    }
}

impl TryFrom<String> for LogLevelValue {
    type Error = LoggingError;

    fn try_from(value: String) -> Result<Self, LoggingError> {
        Self::parse(&value)
    }
}

impl TryFrom<RawLogLevelValue> for LogLevelValue {
    type Error = LoggingError;

    fn try_from(value: RawLogLevelValue) -> Result<Self, LoggingError> {
        Self::parse(&value.0)
    }
}

impl From<LogLevelValue> for String {
    fn from(value: LogLevelValue) -> Self {
        value.as_str().to_string()
    }
}

/// Trait converting caller arguments into an optional [`LogLevelValue`] update.
pub trait IntoLogLevelUpdate {
    /// Convert into `Ok(Some(level))` when an update is requested, `Ok(None)` when unchanged,
    /// or `Err(LoggingError)` when the input string is invalid.
    fn into_log_level_update(self) -> Result<Option<LogLevelValue>, LoggingError>;
}

impl IntoLogLevelUpdate for LogLevelValue {
    fn into_log_level_update(self) -> Result<Option<LogLevelValue>, LoggingError> {
        Ok(Some(self))
    }
}

impl IntoLogLevelUpdate for &str {
    fn into_log_level_update(self) -> Result<Option<LogLevelValue>, LoggingError> {
        LogLevelValue::parse(self).map(Some)
    }
}

impl IntoLogLevelUpdate for String {
    fn into_log_level_update(self) -> Result<Option<LogLevelValue>, LoggingError> {
        LogLevelValue::parse(&self).map(Some)
    }
}

impl IntoLogLevelUpdate for &String {
    fn into_log_level_update(self) -> Result<Option<LogLevelValue>, LoggingError> {
        LogLevelValue::parse(self.as_str()).map(Some)
    }
}

impl<T: IntoLogLevelUpdate> IntoLogLevelUpdate for Option<T> {
    fn into_log_level_update(self) -> Result<Option<LogLevelValue>, LoggingError> {
        match self {
            Some(inner) => inner.into_log_level_update(),
            None => Ok(None),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LogLevelState {
    console_loglevel: LogLevelValue,
    file_loglevel: Option<LogLevelValue>,
}

/// Runtime controller for console and file log levels (`get_loglevel` / `set_loglevel`).
///
/// Updates `console_loglevel` and `file_loglevel` atomically so invalid inputs leave
/// both levels unchanged, and filters console and [`RotatingFileLogger`] sinks independently.
#[derive(Clone)]
pub struct DynamicLogController {
    state: Arc<RwLock<LogLevelState>>,
    file_logger: Arc<RwLock<Option<RotatingFileLogger>>>,
    reload_handle: Option<reload::Handle<LevelFilter, Registry>>,
}

impl fmt::Debug for DynamicLogController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f.debug_struct("DynamicLogController")
            .field("console_loglevel", &state.console_loglevel)
            .field("file_loglevel", &state.file_loglevel)
            .finish()
    }
}

impl Default for DynamicLogController {
    fn default() -> Self {
        Self::new(DEFAULT_LOG_LEVEL, None)
    }
}

impl DynamicLogController {
    /// Create a new [`DynamicLogController`] with the given initial console and optional file log levels.
    #[must_use]
    pub fn new(console_loglevel: LogLevelValue, file_loglevel: Option<LogLevelValue>) -> Self {
        ensure_global_tracing_layer_installed();
        let controller = Self {
            state: Arc::new(RwLock::new(LogLevelState {
                console_loglevel,
                file_loglevel,
            })),
            file_logger: Arc::new(RwLock::new(None)),
            reload_handle: None,
        };
        controller.install_global();
        controller
    }

    /// Attach a [`RotatingFileLogger`] to this [`DynamicLogController`] and register both with
    /// the global `tracing` dispatch layer.
    #[must_use]
    pub fn with_file_logger(self, file_logger: RotatingFileLogger) -> Self {
        self.set_file_logger(Some(file_logger));
        self
    }

    /// Update the [`RotatingFileLogger`] attached to this [`DynamicLogController`].
    pub fn set_file_logger(&self, file_logger: Option<RotatingFileLogger>) {
        if file_logger.is_some() {
            let mut state_guard = self
                .state
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state_guard.file_loglevel.is_none() {
                state_guard.file_loglevel = Some(state_guard.console_loglevel);
            }
        }
        {
            let mut logger_guard = self
                .file_logger
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *logger_guard = file_logger;
        }
        self.install_global();
    }

    /// Return the currently attached [`RotatingFileLogger`], if any.
    #[must_use]
    pub fn file_logger(&self) -> Option<RotatingFileLogger> {
        self.file_logger
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Install this [`DynamicLogController`] on the process-wide `tracing` bridge.
    pub fn install_global(&self) {
        ensure_global_tracing_layer_installed();
        let self_path = self.file_logger().map(|fl| fl.path().to_path_buf());
        let mut guard = global_tracing_bridge()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.controllers.retain(|c| {
            if Arc::ptr_eq(&c.state, &self.state) {
                return false;
            }
            match c.file_logger() {
                Some(fl) => {
                    if fl.is_closed() {
                        return false;
                    }
                    if self_path.as_deref() == Some(fl.path()) {
                        return false;
                    }
                    true
                }
                None => false,
            }
        });
        guard.controllers.push(self.clone());
        drop(guard);
        tracing::callsite::rebuild_interest_cache();
    }

    /// Attach a `tracing_subscriber::reload::Handle` so runtime updates also adjust an external reload filter.
    #[must_use]
    pub fn with_reload_handle(
        mut self,
        reload_handle: reload::Handle<LevelFilter, Registry>,
    ) -> Self {
        self.reload_handle = Some(reload_handle);
        self
    }

    /// Return the current console [`LogLevelValue`].
    #[must_use]
    pub fn console_loglevel(&self) -> LogLevelValue {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .console_loglevel
    }

    /// Return the current file [`LogLevelValue`], or `None` if file logging is not active.
    #[must_use]
    pub fn file_loglevel(&self) -> Option<LogLevelValue> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .file_loglevel
    }

    /// Return whether an event at `level` passes the current console log level threshold.
    #[must_use]
    pub fn should_log_console(&self, level: impl Into<LogLevelValue>) -> bool {
        let event_level = level.into();
        self.console_loglevel().allows(event_level)
    }

    /// Return whether an event at `level` passes the current file log level threshold.
    #[must_use]
    pub fn should_log_file(&self, level: impl Into<LogLevelValue>) -> bool {
        let event_level = level.into();
        self.file_loglevel()
            .is_some_and(|file_level| file_level.allows(event_level))
    }

    /// Return the wire [`LogLevelResponse`] (`{"console_loglevel": ..., "file_loglevel": ...}`).
    #[must_use]
    pub fn get_loglevel(&self) -> LogLevelResponse {
        let guard = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        LogLevelResponse {
            console_loglevel: guard.console_loglevel.as_str().to_string(),
            file_loglevel: guard.file_loglevel.map(|lvl| lvl.as_str().to_string()),
        }
    }

    /// Return the current log levels serialized as a `serde_json::Value`.
    #[must_use]
    pub fn get_loglevel_json(&self) -> serde_json::Value {
        let resp = self.get_loglevel();
        serde_json::json!({
            "console_loglevel": resp.console_loglevel,
            "file_loglevel": resp.file_loglevel,
        })
    }

    /// Atomically validate and update `console_loglevel` and/or `file_loglevel`.
    ///
    /// Both parameters are validated before acquiring the write lock so that an invalid
    /// level in either argument leaves the existing levels completely untouched.
    pub fn set_loglevel<C, F>(&self, console: C, file: F) -> Result<LogLevelResponse, LoggingError>
    where
        C: IntoLogLevelUpdate,
        F: IntoLogLevelUpdate,
    {
        let parsed_console = console.into_log_level_update()?;
        let parsed_file = file.into_log_level_update()?;

        let resp = {
            let mut guard = self
                .state
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let next_console = parsed_console.unwrap_or(guard.console_loglevel);
            let next_file = match parsed_file {
                Some(lvl) => Some(lvl),
                None => guard.file_loglevel,
            };

            if let Some(handle) = &self.reload_handle {
                let max_level = match next_file {
                    Some(file_lvl) if file_lvl > next_console => file_lvl,
                    _ => next_console,
                };
                handle
                    .modify(|filter| *filter = max_level.to_level_filter())
                    .map_err(|err| LoggingError::Reload(err.to_string()))?;
            }

            guard.console_loglevel = next_console;
            guard.file_loglevel = next_file;

            LogLevelResponse {
                console_loglevel: guard.console_loglevel.as_str().to_string(),
                file_loglevel: guard.file_loglevel.map(|lvl| lvl.as_str().to_string()),
            }
        };

        self.install_global();
        Ok(resp)
    }

    /// Handle a JSON `set_loglevel` command payload (`{"console_loglevel"?: ..., "file_loglevel"?: ...}`).
    pub fn set_loglevel_from_json(
        &self,
        args: &serde_json::Value,
    ) -> Result<LogLevelResponse, LoggingError> {
        let Some(obj) = args.as_object() else {
            return Err(LoggingError::InvalidLogLevel(
                "set_loglevel args must be a JSON object".to_string(),
            ));
        };

        let console_arg = match obj.get("console_loglevel") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(LogLevelValue::parse(s)?),
            Some(other) => {
                return Err(LoggingError::InvalidLogLevel(other.to_string()));
            }
        };

        let file_arg = match obj.get("file_loglevel") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(LogLevelValue::parse(s)?),
            Some(other) => {
                return Err(LoggingError::InvalidLogLevel(other.to_string()));
            }
        };

        self.set_loglevel(console_arg, file_arg)
    }
}

/// Validate that a `--log-file` path has a non-empty file name and does not end in a directory separator.
pub fn validate_log_file_path(path: &Path) -> Result<(), LoggingError> {
    let raw = path.to_string_lossy();
    if raw.is_empty() || raw.ends_with('/') || raw.ends_with('\\') {
        return Err(LoggingError::InvalidLogFilePath(raw.into_owned()));
    }
    match path.file_name().and_then(|name| name.to_str()) {
        Some(name) if !name.is_empty() && name != "." && name != ".." => Ok(()),
        _ => Err(LoggingError::InvalidLogFilePath(raw.into_owned())),
    }
}

#[derive(Debug)]
struct RotatingFileState {
    active_file: Option<File>,
    buffering: bool,
    pending_buffer: Vec<u8>,
    rotation_count: u64,
    closed: bool,
}

/// 7-backup daily rotating file logger (`LOG_BACKUP_COUNT = 7`).
///
/// Rotates `<log_file>` -> `.1`..`.7` at startup (when an existing log file is present)
/// and every 24 hours, buffering writes in memory during the atomic `<log_file>.new`
/// flush-and-rename window, and flushing all pending writes on shutdown.
#[derive(Clone, Debug)]
pub struct RotatingFileLogger {
    path: PathBuf,
    state: Arc<Mutex<RotatingFileState>>,
    shutdown_flag: Arc<AtomicBool>,
}

impl RotatingFileLogger {
    /// Open and initialize a [`RotatingFileLogger`] at `path`.
    ///
    /// Validates that `path` has a filename, creates parent directories, removes any stale
    /// `<path>.new` staging file, rotates existing `<path>` -> `.1`..`.7` backups if `<path>`
    /// already exists on disk, and opens a fresh `<path>`.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, LoggingError> {
        let path = path.into();
        validate_log_file_path(&path)?;

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| LoggingError::Io(err.to_string()))?;
        }

        let new_path = Self::staging_new_path(&path);
        if new_path.exists() {
            fs::remove_file(&new_path).map_err(|err| LoggingError::Io(err.to_string()))?;
        }

        let mut initial_rotations = 0;
        if path.exists() {
            Self::shift_backup_files(&path)?;
            initial_rotations = 1;
        }

        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .map_err(|err| LoggingError::Io(err.to_string()))?;

        let logger = Self {
            path,
            state: Arc::new(Mutex::new(RotatingFileState {
                active_file: Some(file),
                buffering: false,
                pending_buffer: Vec::new(),
                rotation_count: initial_rotations,
                closed: false,
            })),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
        };

        ensure_global_tracing_layer_installed();
        Ok(logger)
    }

    /// Return whether this logger has been shut down.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed
    }

    /// Return the configured base log file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Return the path for backup index `index` (`1..=LOG_BACKUP_COUNT`, e.g. `<log_file>.1`).
    #[must_use]
    pub fn backup_path(base_path: &Path, index: usize) -> PathBuf {
        let mut os = base_path.as_os_str().to_os_string();
        os.push(format!(".{index}"));
        PathBuf::from(os)
    }

    /// Return the path for the atomic staging file (`<log_file>.new`).
    #[must_use]
    pub fn staging_new_path(base_path: &Path) -> PathBuf {
        let mut os = base_path.as_os_str().to_os_string();
        os.push(".new");
        PathBuf::from(os)
    }

    /// Return how many rotations have been performed by this logger instance (including startup rotation).
    #[must_use]
    pub fn rotation_count(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .rotation_count
    }

    /// Return whether the logger is currently in the in-memory rotation buffering window.
    #[must_use]
    pub fn is_buffering(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .buffering
    }

    /// Return the number of bytes currently buffered in memory during a rotation window.
    #[must_use]
    pub fn buffered_bytes_len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending_buffer
            .len()
    }

    /// Write a log line (appending `'\n'` if not already newline-terminated).
    pub fn write_line(&self, line: &str) -> Result<(), LoggingError> {
        if line.ends_with('\n') {
            self.write_bytes(line.as_bytes())
        } else {
            let mut buf = Vec::with_capacity(line.len() + 1);
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
            self.write_bytes(&buf)
        }
    }

    /// Write raw log bytes, either directly to the active file or into the in-memory buffer
    /// if a rotation is currently in progress.
    pub fn write_bytes(&self, bytes: &[u8]) -> Result<(), LoggingError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.closed {
            return Err(LoggingError::Io(
                "RotatingFileLogger is already shut down".to_string(),
            ));
        }
        if guard.buffering || guard.active_file.is_none() {
            guard.pending_buffer.extend_from_slice(bytes);
            return Ok(());
        }
        if let Some(file) = guard.active_file.as_mut() {
            file.write_all(bytes)
                .map_err(|err| LoggingError::Io(err.to_string()))?;
        }
        Ok(())
    }

    /// Enter the in-memory buffering window before rotating files on disk.
    ///
    /// Flushes and closes the active file descriptor so all subsequent writes accumulate
    /// in `pending_buffer` until [`Self::finish_rotation_window`] completes.
    pub fn begin_rotation_window(&self) -> Result<(), LoggingError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.closed {
            return Err(LoggingError::Io(
                "RotatingFileLogger is already shut down".to_string(),
            ));
        }
        if let Some(mut file) = guard.active_file.take() {
            file.flush()
                .map_err(|err| LoggingError::Io(err.to_string()))?;
            file.sync_all()
                .map_err(|err| LoggingError::Io(err.to_string()))?;
        }
        guard.buffering = true;
        Ok(())
    }

    /// Complete the rotation window by shifting `.1`..`.7` backups, flushing buffered writes
    /// to `<log_file>.new`, atomically renaming `<log_file>.new` -> `<log_file>`, and reopening
    /// `<log_file>` for subsequent writes.
    pub fn finish_rotation_window(&self) -> Result<(), LoggingError> {
        let new_path = Self::staging_new_path(&self.path);
        if new_path.exists() {
            fs::remove_file(&new_path).map_err(|err| LoggingError::Io(err.to_string()))?;
        }

        Self::shift_backup_files(&self.path)?;

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let mut staging_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&new_path)
            .map_err(|err| LoggingError::Io(err.to_string()))?;

        if !guard.pending_buffer.is_empty() {
            staging_file
                .write_all(&guard.pending_buffer)
                .map_err(|err| LoggingError::Io(err.to_string()))?;
            guard.pending_buffer.clear();
        }
        staging_file
            .flush()
            .map_err(|err| LoggingError::Io(err.to_string()))?;
        staging_file
            .sync_all()
            .map_err(|err| LoggingError::Io(err.to_string()))?;
        drop(staging_file);

        fs::rename(&new_path, &self.path).map_err(|err| LoggingError::Io(err.to_string()))?;

        let reopened = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|err| LoggingError::Io(err.to_string()))?;

        guard.active_file = Some(reopened);
        guard.buffering = false;
        guard.rotation_count = guard.rotation_count.saturating_add(1);
        Ok(())
    }

    /// Rotate `<log_file>` -> `.1`..`.7` atomically via `<log_file>.new`.
    pub fn rotate(&self) -> Result<(), LoggingError> {
        self.rotate_with_hook(|| {})
    }

    /// Rotate `<log_file>` -> `.1`..`.7` while invoking `during_window` inside the
    /// in-memory buffering window before `<log_file>.new` is flushed and renamed.
    pub fn rotate_with_hook<F>(&self, during_window: F) -> Result<(), LoggingError>
    where
        F: FnOnce(),
    {
        self.begin_rotation_window()?;
        during_window();
        self.finish_rotation_window()
    }

    /// Spawn a background Tokio task that rotates the log file at `interval` (typically [`LOG_ROTATION_INTERVAL`]).
    #[must_use]
    pub fn spawn_rotation_task(&self, interval: Duration) -> tokio::task::JoinHandle<()> {
        let logger = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                if logger.shutdown_flag.load(Ordering::Acquire) {
                    break;
                }
                if let Err(err) = logger.rotate() {
                    tracing::warn!("RotatingFileLogger periodic rotation failed: {err}");
                }
            }
        })
    }

    /// Flush all buffered and OS-cached log bytes to disk.
    pub fn flush(&self) -> Result<(), LoggingError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.pending_buffer.is_empty() {
            let buffered = std::mem::take(&mut guard.pending_buffer);
            if let Some(file) = guard.active_file.as_mut() {
                file.write_all(&buffered)
                    .map_err(|err| LoggingError::Io(err.to_string()))?;
            } else {
                guard.pending_buffer = buffered;
            }
        }
        if let Some(file) = guard.active_file.as_mut() {
            file.flush()
                .map_err(|err| LoggingError::Io(err.to_string()))?;
            file.sync_all()
                .map_err(|err| LoggingError::Io(err.to_string()))?;
        }
        Ok(())
    }

    /// Flush all pending writes, close the underlying file handle, and stop background rotation.
    pub fn shutdown(&self) -> Result<(), LoggingError> {
        self.shutdown_flag.store(true, Ordering::Release);
        let needs_finish = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.buffering
        };
        if needs_finish {
            self.finish_rotation_window()?;
        }
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.pending_buffer.is_empty() {
            let buffered = std::mem::take(&mut guard.pending_buffer);
            if let Some(file) = guard.active_file.as_mut() {
                file.write_all(&buffered)
                    .map_err(|err| LoggingError::Io(err.to_string()))?;
            }
        }
        if let Some(mut file) = guard.active_file.take() {
            file.flush()
                .map_err(|err| LoggingError::Io(err.to_string()))?;
            file.sync_all()
                .map_err(|err| LoggingError::Io(err.to_string()))?;
        }
        guard.closed = true;
        drop(guard);
        prune_closed_controllers();
        Ok(())
    }

    /// Alias for [`Self::shutdown`].
    pub fn close(&self) -> Result<(), LoggingError> {
        self.shutdown()
    }

    fn shift_backup_files(base_path: &Path) -> Result<(), LoggingError> {
        let oldest = Self::backup_path(base_path, LOG_BACKUP_COUNT);
        if oldest.exists() {
            fs::remove_file(&oldest).map_err(|err| LoggingError::Io(err.to_string()))?;
        }

        for idx in (1..LOG_BACKUP_COUNT).rev() {
            let src = Self::backup_path(base_path, idx);
            if src.exists() {
                let dst = Self::backup_path(base_path, idx + 1);
                fs::rename(&src, &dst).map_err(|err| LoggingError::Io(err.to_string()))?;
            }
        }

        if base_path.exists() {
            let first_backup = Self::backup_path(base_path, 1);
            fs::rename(base_path, &first_backup)
                .map_err(|err| LoggingError::Io(err.to_string()))?;
        }

        Ok(())
    }
}

/// `std::io::Write` adapter for [`RotatingFileLogger`].
pub struct RotatingFileWriter {
    logger: RotatingFileLogger,
}

impl Write for RotatingFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.logger
            .write_bytes(buf)
            .map(|()| buf.len())
            .map_err(io::Error::other)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.logger.flush().map_err(io::Error::other)
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for RotatingFileLogger {
    type Writer = RotatingFileWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingFileWriter {
            logger: self.clone(),
        }
    }
}

#[derive(Default)]
struct GlobalTracingBridge {
    controllers: Vec<DynamicLogController>,
}

fn global_tracing_bridge() -> &'static RwLock<GlobalTracingBridge> {
    static BRIDGE: OnceLock<RwLock<GlobalTracingBridge>> = OnceLock::new();
    BRIDGE.get_or_init(|| RwLock::new(GlobalTracingBridge::default()))
}

fn prune_closed_controllers() {
    let mut guard = global_tracing_bridge()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .controllers
        .retain(|c| !c.file_logger().is_some_and(|fl| fl.is_closed()));
}

fn ensure_global_tracing_layer_installed() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        tracing_subscriber::registry()
            .with(MatterTracingLayer)
            .try_init()
            .ok();
    });
}

/// Custom [`tracing_subscriber::Layer`] that independently filters console and [`RotatingFileLogger`]
/// output according to the active [`DynamicLogController`].
#[derive(Debug, Default, Clone, Copy)]
pub struct MatterTracingLayer;

#[derive(Default)]
struct EventFieldVisitor {
    message: String,
    fields: Vec<String>,
}

impl Visit for EventFieldVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.fields.push(format!("{}={value}", field.name()));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.fields.push(format!("{}={value:?}", field.name()));
        }
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields.push(format!("{}={value}", field.name()));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields.push(format!("{}={value}", field.name()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields.push(format!("{}={value}", field.name()));
    }
}

impl<S: Subscriber> Layer<S> for MatterTracingLayer {
    fn register_callsite(&self, _metadata: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn enabled(&self, metadata: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        if metadata.is_span() {
            return true;
        }
        let event_level = LogLevelValue::from_tracing_level(*metadata.level());
        let controllers = global_tracing_bridge()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .controllers
            .clone();
        if controllers.is_empty() {
            return true;
        }
        let console_enabled = controllers
            .last()
            .is_some_and(|ctrl| ctrl.should_log_console(event_level));
        let file_enabled = controllers.iter().any(|ctrl| {
            ctrl.file_logger().is_some_and(|fl| !fl.is_closed())
                && ctrl.should_log_file(event_level)
        });
        console_enabled || file_enabled
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let event_level = LogLevelValue::from_tracing_level(*event.metadata().level());
        let controllers = global_tracing_bridge()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .controllers
            .clone();

        let log_console = controllers
            .last()
            .is_none_or(|ctrl| ctrl.should_log_console(event_level));

        let mut seen_paths: Vec<PathBuf> = Vec::new();
        let mut matching_file_loggers: Vec<RotatingFileLogger> = Vec::new();
        for ctrl in controllers.iter().rev() {
            if let Some(fl) = ctrl.file_logger()
                && !fl.is_closed()
            {
                let path = fl.path().to_path_buf();
                if !seen_paths.contains(&path) {
                    seen_paths.push(path);
                    if ctrl.should_log_file(event_level) {
                        matching_file_loggers.push(fl);
                    }
                }
            }
        }

        if !log_console && matching_file_loggers.is_empty() {
            return;
        }

        let mut visitor = EventFieldVisitor::default();
        event.record(&mut visitor);

        let level_str = event_level.as_str().to_ascii_uppercase();
        let target = event.metadata().target();
        let mut line = if visitor.message.is_empty() {
            format!("{level_str} {target}")
        } else {
            format!("{level_str} {target}: {}", visitor.message)
        };
        for field_kv in &visitor.fields {
            line.push(' ');
            line.push_str(field_kv);
        }

        if log_console {
            eprintln!("{line}");
        }

        for logger in matching_file_loggers {
            logger.write_line(&line).ok();
            logger.flush().ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_log_controller_without_attached_file_logger_never_inherits_fallback() {
        let ctrl = DynamicLogController::new(LogLevelValue::Info, Some(LogLevelValue::Debug));
        assert!(ctrl.file_logger().is_none());
    }
}
