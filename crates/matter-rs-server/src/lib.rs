//! Matter Controller Server daemon and in-process server harness.

#![allow(clippy::result_large_err)]

pub mod cli;
pub mod dashboard;
pub mod logging;
pub mod server;

pub use crate::cli::{
    discover_host_network_interfaces, format_deprecated_warning, is_ipv6_link_local,
    merge_ifconfig_output, merge_ip_o_addr_output, merge_proc_if_inet6, parse_bool_flag,
    parse_bool_str, prepare_unix_socket_path, resolve_listen_addresses, CliError, CliOptions,
    ListenTarget, NetworkInterfaceInfo, RawCliOptions, ResolvedBindTarget, BINARY_DESCRIPTION,
    BINARY_NAME, BLE_PROXY_ADAPTER_MUTUAL_EXCLUSION_WARNING, BLUETOOTH_ADAPTER_ID_REQUIRED_MSG,
    DCL_OFFLINE_SEED_CONFLICT_MSG, DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL, DEFAULT_FABRIC_ID,
    DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT, DEFAULT_OTA_UPLOAD_MAX_SIZE_MB, DEFAULT_PORT,
    DEFAULT_THREAD_REST_PROBE_PORT, DEFAULT_VENDOR_ID, MAX_CUSTOM_CLUSTER_POLL_INTERVAL,
    MAX_DEFAULT_FABRIC_LABEL_CHARS, MIN_CUSTOM_CLUSTER_POLL_INTERVAL,
};
pub use crate::dashboard::{
    content_type_for_path, inject_production_mode_script, DashboardConfig, DashboardResponse,
    RawDashboardConfig, StaticFileHandler, EMBEDDED_APP_JS, EMBEDDED_FAVICON_ICO,
    EMBEDDED_INDEX_HTML, EMBEDDED_STYLES_CSS, PRODUCTION_MODE_SCRIPT,
    UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE,
};
pub use crate::logging::{
    validate_log_file_path, DynamicLogController, IntoLogLevelUpdate, LogLevelValue, LoggingError,
    MatterTracingLayer, RawLogLevelValue, RotatingFileLogger, RotatingFileWriter, ServerLogLevel,
    SettableLogLevel, DEFAULT_LOG_LEVEL, LOG_BACKUP_COUNT, LOG_ROTATION_INTERVAL,
};
pub use crate::server::{
    HealthHandler, HealthStatusResponse, MatterServer, MatterServerBuilder, MatterServerSnapshot,
    OtaUploadHandler, ServerError, WebServer, ALL_INTERFACES_SECURITY_WARNING,
    DEFAULT_CONTROLLER_NODE_ID, MAX_HTTP_HEADER_BYTES, SHUTDOWN_AFTER_START_FAILURE_TIMEOUT,
};

/// Parse [`CliOptions`] from process environment and arguments, start [`MatterServer`], install
/// `SIGINT` / `SIGTERM` (and Unix `SIGUSR2` diagnostic dump) handlers, and shut down cleanly on signal.
pub async fn run_cli_daemon() -> Result<(), ServerError> {
    let raw_args: Vec<String> = std::env::args().collect();
    if raw_args.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        print!("{}", CliOptions::help_text());
        return Ok(());
    }
    if raw_args
        .iter()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        println!("{} {}", BINARY_NAME, env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let options = CliOptions::parse_env()?;
    let start_fut = MatterServer::start(options);
    tokio::pin!(start_fut);

    let server = tokio::select! {
        start_res = &mut start_fut => start_res?,
        () = wait_for_shutdown_signal() => {
            tracing::info!("Shutdown signal received during startup; cleaning up");
            if let Ok(Ok(server)) =
                tokio::time::timeout(SHUTDOWN_AFTER_START_FAILURE_TIMEOUT, start_fut).await
            {
                server.initiate_shutdown();
                tokio::time::timeout(SHUTDOWN_AFTER_START_FAILURE_TIMEOUT, server.stop())
                    .await
                    .ok();
            }
            return Ok(());
        }
    };

    #[cfg(unix)]
    let sigusr2_task = server.spawn_sigusr2_handler().ok();

    wait_for_shutdown_signal().await;

    server.initiate_shutdown();

    #[cfg(unix)]
    if let Some(handle) = sigusr2_task {
        handle.abort();
    }

    tokio::time::timeout(SHUTDOWN_AFTER_START_FAILURE_TIMEOUT, server.stop())
        .await
        .ok();
    Ok(())
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigint = signal(SignalKind::interrupt()).ok();
        let mut sigterm = signal(SignalKind::terminate()).ok();

        tokio::select! {
            _ = async {
                match sigint.as_mut() {
                    Some(s) => { s.recv().await; }
                    None => { tokio::signal::ctrl_c().await.ok(); }
                }
            } => {}
            _ = async {
                match sigterm.as_mut() {
                    Some(s) => { s.recv().await; }
                    None => { std::future::pending::<()>().await; }
                }
            } => {}
        }
    }

    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.ok();
    }
}
