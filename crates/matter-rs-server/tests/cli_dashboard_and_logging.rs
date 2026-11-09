#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use matter_rs_server::cli::{
    BLE_PROXY_ADAPTER_MUTUAL_EXCLUSION_WARNING, CliError, CliOptions,
    DCL_OFFLINE_SEED_CONFLICT_MSG, DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL, DEFAULT_FABRIC_ID,
    DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT, DEFAULT_OTA_UPLOAD_MAX_SIZE_MB, DEFAULT_PORT,
    DEFAULT_THREAD_REST_PROBE_PORT, DEFAULT_VENDOR_ID, ListenTarget,
    MAX_DEFAULT_FABRIC_LABEL_CHARS, NetworkInterfaceInfo, ResolvedBindTarget,
    merge_ifconfig_output, merge_ip_o_addr_output, merge_proc_if_inet6, parse_bool_flag,
    parse_bool_str, prepare_unix_socket_path, resolve_listen_addresses,
};
use matter_rs_server::dashboard::{
    DashboardConfig, EMBEDDED_APP_JS, EMBEDDED_FAVICON_ICO, EMBEDDED_STYLES_CSS,
    PRODUCTION_MODE_SCRIPT, StaticFileHandler, UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE,
    inject_production_mode_script,
};
use matter_rs_server::logging::{
    DynamicLogController, LOG_BACKUP_COUNT, LogLevelValue, LoggingError, RotatingFileLogger,
};
use matter_rs_server::server::{
    DEFAULT_SEAL_KEY_FILE, DEFAULT_SEAL_KEY_ID, load_or_create_default_aead_seal,
};
use rs_matter_controller::seal::{SCHEME_CHACHA20_POLY1305_V1, SCHEME_PLAINTEXT_TEST_V1};

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    fn new(prefix: &str) -> Self {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let id = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = workspace_root
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{pid}-{id}"));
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

// ============================================================================
// 1. CLI Options & Environment Variable Parsing Tests
// ============================================================================

#[test]
fn cli_options_defaults_and_all_flags_and_env_vars() {
    let empty_args: [&str; 0] = [];
    let env_home = [("HOME", "/home/testuser")];
    let defaults = CliOptions::parse_from_with_env(empty_args, env_home).expect("default options");

    assert_eq!(
        defaults.storage_path,
        PathBuf::from("/home/testuser/.matter_server")
    );
    assert_eq!(defaults.vendor_id, DEFAULT_VENDOR_ID);
    assert_eq!(defaults.fabric_id, DEFAULT_FABRIC_ID);
    assert_eq!(defaults.port, DEFAULT_PORT);
    assert!(defaults.listen_address.is_empty());
    assert_eq!(defaults.primary_interface, None);
    assert_eq!(defaults.default_fabric_label, None);
    assert_eq!(defaults.log_level, LogLevelValue::Info);
    assert_eq!(defaults.log_file, None);
    assert_eq!(defaults.bluetooth_adapter, None);
    assert!(!defaults.ble_proxy);
    assert!(!defaults.enable_test_net_dcl);
    assert!(!defaults.disable_ota);
    assert_eq!(defaults.ota_provider_dir, None);
    assert_eq!(
        defaults.ota_upload_max_in_flight,
        DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT
    );
    assert_eq!(
        defaults.ota_upload_max_size_mb,
        DEFAULT_OTA_UPLOAD_MAX_SIZE_MB
    );
    assert!(!defaults.enable_time_sync);
    assert!(!defaults.disable_dashboard);
    assert!(!defaults.production_mode);
    assert_eq!(defaults.revocation_sets_dir, None);
    assert_eq!(defaults.certificates_dir, None);
    assert_eq!(defaults.dcl_url, None);
    assert_eq!(defaults.dcl_test_url, None);
    assert!(!defaults.dcl_offline);
    assert!(!defaults.disable_dcl_seed);
    assert!(!defaults.disable_thread_diagnostics);
    assert_eq!(
        defaults.thread_rest_probe_port,
        DEFAULT_THREAD_REST_PROBE_PORT
    );
    assert_eq!(
        defaults.custom_cluster_poll_interval,
        DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL
    );
    assert!(!defaults.disable_auto_subscription);
    assert!(defaults.deprecated_warnings.is_empty());

    // Parse all flags from environment variables
    let full_env = [
        ("STORAGE_PATH", "/var/lib/matter"),
        ("VENDOR_ID", "0x1234"),
        ("FABRIC_ID", "42"),
        ("PORT", "6000"),
        ("LISTEN_ADDRESS", "127.0.0.1, ::1 , /run/matter.sock"),
        ("PRIMARY_INTERFACE", "eth0"),
        (
            "DEFAULT_FABRIC_LABEL",
            "  MyVeryLongHomeAssistantFabricLabelExceeding32Chars  ",
        ),
        ("LOG_LEVEL", "WARN"),
        ("LOG_FILE", "/var/log/matter/server.log"),
        ("BLUETOOTH_ADAPTER", "2"),
        ("BLE_PROXY", "false"),
        ("ENABLE_TEST_NET_DCL", "true"),
        ("DISABLE_OTA", "yes"),
        ("OTA_PROVIDER_DIR", "/var/lib/matter/ota"),
        ("OTA_UPLOAD_MAX_IN_FLIGHT", "8"),
        ("OTA_UPLOAD_MAX_SIZE_MB", "128"),
        ("ENABLE_TIME_SYNC", "1"),
        ("DISABLE_DASHBOARD", "on"),
        ("PRODUCTION_MODE", "TRUE"),
        ("REVOCATION_SETS_DIR", "/etc/matter/revocations"),
        ("CERTIFICATES_DIR", "/etc/matter/certs"),
        ("DCL_URL", "https://on.dcl.csa-iot.org"),
        ("DCL_TEST_URL", "https://on.test-net.dcl.csa-iot.org"),
        ("DCL_OFFLINE", "true"),
        ("DISABLE_DCL_SEED", "false"),
        ("DISABLE_THREAD_DIAGNOSTICS", "1"),
        ("THREAD_REST_PROBE_PORT", "8082"),
        ("CUSTOM_CLUSTER_POLL_INTERVAL", "120"),
        ("DISABLE_AUTO_SUBSCRIPTION", "yes"),
    ];

    let from_env = CliOptions::parse_from_with_env(empty_args, full_env).expect("env options");
    assert_eq!(from_env.storage_path, PathBuf::from("/var/lib/matter"));
    assert_eq!(from_env.vendor_id, 0x1234);
    assert_eq!(from_env.fabric_id, 42);
    assert_eq!(from_env.port, 6000);
    assert_eq!(
        from_env.listen_address,
        vec![
            "127.0.0.1".to_string(),
            "::1".to_string(),
            "/run/matter.sock".to_string()
        ]
    );
    assert_eq!(from_env.primary_interface.as_deref(), Some("eth0"));
    assert_eq!(
        from_env
            .default_fabric_label
            .as_deref()
            .map(|s| s.chars().count()),
        Some(32)
    );
    assert_eq!(from_env.log_level, LogLevelValue::Warning);
    assert_eq!(
        from_env.log_file,
        Some(PathBuf::from("/var/log/matter/server.log"))
    );
    assert_eq!(from_env.bluetooth_adapter, Some(2));
    assert!(!from_env.ble_proxy);
    assert!(from_env.enable_test_net_dcl);
    assert!(from_env.disable_ota);
    assert_eq!(
        from_env.ota_provider_dir,
        Some(PathBuf::from("/var/lib/matter/ota"))
    );
    assert_eq!(from_env.ota_upload_max_in_flight, 8);
    assert_eq!(from_env.ota_upload_max_size_mb, 128);
    assert_eq!(from_env.ota_upload_max_size_bytes(), 128 * 1024 * 1024);
    assert!(from_env.enable_time_sync);
    assert!(from_env.disable_dashboard);
    assert!(from_env.production_mode);
    assert_eq!(
        from_env.revocation_sets_dir,
        Some(PathBuf::from("/etc/matter/revocations"))
    );
    assert_eq!(
        from_env.certificates_dir,
        Some(PathBuf::from("/etc/matter/certs"))
    );
    assert_eq!(
        from_env.dcl_url.as_deref(),
        Some("https://on.dcl.csa-iot.org")
    );
    assert_eq!(
        from_env.dcl_test_url.as_deref(),
        Some("https://on.test-net.dcl.csa-iot.org")
    );
    assert!(from_env.dcl_offline);
    assert!(!from_env.disable_dcl_seed);
    assert!(from_env.disable_thread_diagnostics);
    assert_eq!(from_env.thread_rest_probe_port, 8082);
    assert_eq!(from_env.custom_cluster_poll_interval, 120);
    assert!(from_env.disable_auto_subscription);

    // Parse all flags via CLI arguments and verify CLI overrides env
    let cli_args = [
        "matter-server",
        "--storage-path",
        "/opt/matter/data",
        "--vendorid=4939",
        "--fabricid",
        "99",
        "--port",
        "5590",
        "--listen-address",
        "192.168.1.5",
        "--listen-address",
        "fe80::1%eth0,/var/run/matter.sock",
        "--primary-interface",
        "wlan0",
        "--default-fabric-label",
        "CustomFabric",
        "--log-level",
        "debug",
        "--log-file",
        "/var/log/matter.log",
        "--bluetooth-adapter",
        "1",
        "--ble-proxy",
        "false",
        "--enable-test-net-dcl",
        "--disable-ota",
        "false",
        "--ota-provider-dir",
        "/opt/matter/ota",
        "--ota-upload-max-in-flight",
        "10",
        "--ota-upload-max-size-mb",
        "32",
        "--enable-time-sync",
        "--disable-dashboard",
        "0",
        "--production-mode",
        "--revocation-sets-dir",
        "/opt/matter/rev",
        "--certificates-dir",
        "/opt/matter/certs",
        "--dcl-url",
        "https://dcl.example.com",
        "--dcl-test-url",
        "https://test-dcl.example.com",
        "--dcl-offline",
        "no",
        "--disable-dcl-seed",
        "true",
        "--disable-thread-diagnostics",
        "off",
        "--thread-rest-probe-port",
        "9090",
        "--custom-cluster-poll-interval",
        "3600",
        "--disable-auto-subscription",
    ];

    let from_cli = CliOptions::parse_from_with_env(cli_args, full_env).expect("cli overrides env");
    assert_eq!(from_cli.storage_path, PathBuf::from("/opt/matter/data"));
    assert_eq!(from_cli.vendor_id, 4939);
    assert_eq!(from_cli.fabric_id, 99);
    assert_eq!(from_cli.port, 5590);
    assert_eq!(
        from_cli.listen_address,
        vec![
            "192.168.1.5".to_string(),
            "fe80::1%eth0".to_string(),
            "/var/run/matter.sock".to_string()
        ]
    );
    assert_eq!(from_cli.primary_interface.as_deref(), Some("wlan0"));
    assert_eq!(
        from_cli.default_fabric_label.as_deref(),
        Some("CustomFabric")
    );
    assert_eq!(from_cli.log_level, LogLevelValue::Debug);
    assert_eq!(
        from_cli.log_file,
        Some(PathBuf::from("/var/log/matter.log"))
    );
    assert_eq!(from_cli.bluetooth_adapter, Some(1));
    assert!(!from_cli.ble_proxy);
    assert!(from_cli.enable_test_net_dcl);
    assert!(!from_cli.disable_ota);
    assert_eq!(
        from_cli.ota_provider_dir,
        Some(PathBuf::from("/opt/matter/ota"))
    );
    assert_eq!(from_cli.ota_upload_max_in_flight, 10);
    assert_eq!(from_cli.ota_upload_max_size_mb, 32);
    assert!(from_cli.enable_time_sync);
    assert!(!from_cli.disable_dashboard);
    assert!(from_cli.production_mode);
    assert!(!from_cli.dcl_offline);
    assert!(from_cli.disable_dcl_seed);
    assert!(!from_cli.disable_thread_diagnostics);
    assert_eq!(from_cli.thread_rest_probe_port, 9090);
    assert_eq!(from_cli.custom_cluster_poll_interval, 3600);
    assert!(from_cli.disable_auto_subscription);

    // Serde round-trip & deny_unknown_fields check
    let serialized = serde_json::to_string(&from_cli).expect("serialize CliOptions");
    let deserialized: CliOptions =
        serde_json::from_str(&serialized).expect("deserialize CliOptions");
    assert_eq!(deserialized, from_cli);

    let unknown_field_err =
        serde_json::from_str::<CliOptions>(r#"{"unknown_option": true}"#).unwrap_err();
    assert!(unknown_field_err.to_string().contains("unknown field"));

    // Multi-byte UTF-8 fabric label truncation at 32 characters (not 32 bytes)
    let utf8_label_40_chars = "äöüß🏠🌐🔒⚡".repeat(5);
    assert_eq!(utf8_label_40_chars.chars().count(), 40);
    let utf8_opts = CliOptions::parse_from(["--default-fabric-label", &utf8_label_40_chars])
        .expect("parse multi-byte UTF-8 default-fabric-label");
    let truncated_label = utf8_opts
        .default_fabric_label
        .as_deref()
        .expect("default_fabric_label present");
    assert_eq!(
        truncated_label.chars().count(),
        MAX_DEFAULT_FABRIC_LABEL_CHARS
    );
    assert!(
        truncated_label.len() > MAX_DEFAULT_FABRIC_LABEL_CHARS,
        "multi-byte UTF-8 label must truncate by character count, not byte count"
    );

    // Empty / whitespace / comma-only --listen-address rejection in parse_from and validate()
    for bad_listen in ["", "   ", ",", " , , "] {
        let err = CliOptions::parse_from(["--listen-address", bad_listen])
            .expect_err("empty or whitespace --listen-address must fail validation");
        assert!(
            matches!(err, CliError::InvalidListenAddress { .. }),
            "expected InvalidListenAddress for `{bad_listen}`, got: {err:?}"
        );

        let mut direct_opts = CliOptions {
            listen_address: vec![bad_listen.to_string()],
            ..CliOptions::default()
        };
        let val_err = direct_opts
            .validate()
            .expect_err("CliOptions::validate must reject empty listen_address entry");
        assert!(matches!(val_err, CliError::InvalidListenAddress { .. }));
    }
}

#[test]
fn cli_boolean_parsing_rules() {
    assert_eq!(parse_bool_flag(None), Ok(true));

    for truthy in [
        "true", "TRUE", "True", "1", "yes", "YES", "Yes", "on", "ON", "On", "",
    ] {
        assert_eq!(
            parse_bool_str(truthy),
            Ok(true),
            "expected `{truthy}` to parse as true"
        );
        assert_eq!(parse_bool_flag(Some(truthy)), Ok(true));
    }

    for falsy in [
        "false", "FALSE", "False", "0", "no", "NO", "No", "off", "OFF", "Off",
    ] {
        assert_eq!(
            parse_bool_str(falsy),
            Ok(false),
            "expected `{falsy}` to parse as false"
        );
        assert_eq!(parse_bool_flag(Some(falsy)), Ok(false));
    }

    for invalid in ["maybe", "2", "enabled", "disabled", "y", "n"] {
        let err = parse_bool_str(invalid).expect_err("expected InvalidBoolean");
        assert_eq!(err, CliError::InvalidBoolean(invalid.to_string()));
        assert_eq!(
            err.to_string(),
            format!(
                "Invalid boolean value: \"{invalid}\". Use true/false, 1/0, yes/no, or on/off."
            )
        );
    }

    let cli_err = CliOptions::parse_from(["--ble-proxy", "not-a-bool"])
        .expect_err("CLI should reject invalid boolean");
    assert_eq!(cli_err, CliError::InvalidBoolean("not-a-bool".to_string()));
}

#[test]
fn cli_deprecated_flags_and_conflict_validation() {
    let opts = CliOptions::parse_from([
        "--log-level-sdk",
        "detail",
        "--log-node-ids",
        "1",
        "2",
        "--paa-root-cert-dir",
        "/var/certs",
        "--disable-server-interactions",
        "--port",
        "5581",
    ])
    .expect("deprecated flags must not fail");

    assert_eq!(opts.port, 5581);
    assert_eq!(opts.deprecated_warnings.len(), 4);
    assert!(opts.deprecated_warnings[0].contains("--log-level-sdk"));
    assert!(opts.deprecated_warnings[1].contains("--log-node-ids"));
    assert!(opts.deprecated_warnings[2].contains("--paa-root-cert-dir"));
    assert!(opts.deprecated_warnings[3].contains("--disable-server-interactions"));

    // Conflict: --dcl-offline + --disable-dcl-seed
    let conflict_err = CliOptions::parse_from(["--dcl-offline", "--disable-dcl-seed"])
        .expect_err("must reject dcl-offline + disable-dcl-seed");
    assert_eq!(
        conflict_err,
        CliError::ConflictingFlags(DCL_OFFLINE_SEED_CONFLICT_MSG.to_string())
    );

    // Mutual exclusion: --ble-proxy + --bluetooth-adapter -> --ble-proxy wins and records warning
    let empty_env: [(&str, &str); 0] = [];
    let ble_opts = CliOptions::parse_from_with_env_and_platform(
        ["--bluetooth-adapter", "0", "--ble-proxy"],
        empty_env,
        false,
    )
    .expect("ble-proxy should take precedence over bluetooth-adapter");
    assert!(ble_opts.ble_proxy);
    assert_eq!(ble_opts.bluetooth_adapter, None);
    assert!(ble_opts.bluetooth_enabled());
    assert!(
        ble_opts
            .deprecated_warnings
            .contains(&BLE_PROXY_ADAPTER_MUTUAL_EXCLUSION_WARNING.to_string())
    );

    // Bare --bluetooth-adapter on Linux without --ble-proxy fails, but on macOS/Windows resolves to Some(0)
    let linux_bt_err =
        CliOptions::parse_from_with_env_and_platform(["--bluetooth-adapter"], empty_env, false)
            .expect_err("bare --bluetooth-adapter on Linux must fail");
    assert!(matches!(
        linux_bt_err,
        CliError::BluetoothAdapterIdRequired(_)
    ));

    let macos_bt_ok =
        CliOptions::parse_from_with_env_and_platform(["--bluetooth-adapter"], empty_env, true)
            .expect("bare --bluetooth-adapter on macOS/Windows must succeed");
    assert_eq!(macos_bt_ok.bluetooth_adapter, Some(0));

    // Help text omits hidden --log-level-sdk
    let help = CliOptions::help_text();
    assert!(help.contains("matter-server - Matter Controller Server using WebSockets."));
    assert!(!help.contains("--log-level-sdk"));
}

// ============================================================================
// 2. ResolvedBindTarget, Interface Expansion & Unix Socket Preparation Tests
// ============================================================================

#[test]
fn resolved_bind_target_interface_expansion_ipv6_scopes_and_deduplication() {
    let mut iface_map = BTreeMap::new();
    merge_ip_o_addr_output(
        &mut iface_map,
        "2: eth0    inet 192.168.1.10/24 brd 192.168.1.255 scope global eth0\n\
         2: eth0    inet6 2001:db8::10/64 scope global\n\
         3: empty0  link/ether 00:11:22:33:44:55\n",
    );
    merge_proc_if_inet6(
        &mut iface_map,
        "fe800000000000000000000000000001 02 40 20 80 eth0\n",
    );
    iface_map.insert(
        "empty0".to_string(),
        NetworkInterfaceInfo {
            name: "empty0".to_string(),
            scope_id: 3,
            ipv4_addrs: Vec::new(),
            ipv6_addrs: Vec::new(),
        },
    );
    let interfaces: Vec<NetworkInterfaceInfo> = iface_map.into_values().collect();

    let entries = [
        "eth0",
        "192.168.1.10",
        "/var/run/matter.sock",
        "fe80::1%eth0",
        "/var/run/matter.sock",
        "127.0.0.1",
    ];

    let targets =
        resolve_listen_addresses(&entries, 5580, &interfaces).expect("resolve listen addresses");

    let expected = vec![
        ResolvedBindTarget::Tcp(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(192, 168, 1, 10),
            5580,
        ))),
        ResolvedBindTarget::Tcp(SocketAddr::V6(SocketAddrV6::new(
            "2001:db8::10".parse::<Ipv6Addr>().unwrap(),
            5580,
            0,
            0,
        ))),
        ResolvedBindTarget::Tcp(SocketAddr::V6(SocketAddrV6::new(
            "fe80::1".parse::<Ipv6Addr>().unwrap(),
            5580,
            0,
            2,
        ))),
        ResolvedBindTarget::Unix(PathBuf::from("/var/run/matter.sock")),
        ResolvedBindTarget::Tcp(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(127, 0, 0, 1),
            5580,
        ))),
    ];
    assert_eq!(targets, expected);

    // Interface with no IP addresses fails with InterfaceHasNoAddresses
    let empty_err = resolve_listen_addresses(&["empty0"], 5580, &interfaces)
        .expect_err("interface without IPs must fail");
    assert_eq!(
        empty_err,
        CliError::InterfaceHasNoAddresses("empty0".to_string())
    );
    assert_eq!(
        empty_err.to_string(),
        "No valid IP address found for interface empty0"
    );

    // ListenTarget alias check
    let alias_target: ListenTarget = targets[0].clone();
    assert_eq!(alias_target, expected[0]);

    // Non-empty entries slice that resolves to zero targets fails with InvalidListenAddress
    let zero_targets_err = resolve_listen_addresses(&[" , "], 5580, &interfaces)
        .expect_err("whitespace/comma-only listen address slice must fail");
    assert!(matches!(
        zero_targets_err,
        CliError::InvalidListenAddress { .. }
    ));

    // Portable `ifconfig` parser fallback (macOS/BSD and Linux net-tools formats)
    let mut ifconfig_map = BTreeMap::new();
    merge_ifconfig_output(
        &mut ifconfig_map,
        "lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384\n\
         \tinet 127.0.0.1 netmask 0xff000000\n\
         \tinet6 ::1 prefixlen 128\n\
         \tinet6 fe80::1%lo0 prefixlen 64 scopeid 0x1\n\
         en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500\n\
         \tinet6 fe80::aede:48ff:fe00:1122%en0 prefixlen 64 secured scopeid 0x4\n\
         \tinet 192.168.1.50 netmask 0xffffff00 broadcast 192.168.1.255\n\
         \tinet6 2001:db8::50 prefixlen 64 autoconf secured\n\
         wlan0     Link encap:Ethernet  HWaddr 00:11:22:33:44:55\n\
         \tinet addr:10.0.0.5  Bcast:10.0.0.255  Mask:255.255.255.0\n\
         \tinet6 addr: fe80::2/64 Scope:Link\n",
    );
    let ifconfig_interfaces: Vec<NetworkInterfaceInfo> = ifconfig_map.into_values().collect();
    let en0_targets = resolve_listen_addresses(
        &["en0", "fe80::aede:48ff:fe00:1122%en0", "wlan0"],
        5580,
        &ifconfig_interfaces,
    )
    .expect("resolve macOS/BSD and net-tools ifconfig interfaces");
    assert_eq!(
        en0_targets,
        vec![
            ResolvedBindTarget::Tcp(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(192, 168, 1, 50),
                5580,
            ))),
            ResolvedBindTarget::Tcp(SocketAddr::V6(SocketAddrV6::new(
                "fe80::aede:48ff:fe00:1122".parse::<Ipv6Addr>().unwrap(),
                5580,
                0,
                4,
            ))),
            ResolvedBindTarget::Tcp(SocketAddr::V6(SocketAddrV6::new(
                "2001:db8::50".parse::<Ipv6Addr>().unwrap(),
                5580,
                0,
                0,
            ))),
            ResolvedBindTarget::Tcp(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(10, 0, 0, 5),
                5580,
            ))),
            ResolvedBindTarget::Tcp(SocketAddr::V6(SocketAddrV6::new(
                "fe80::2".parse::<Ipv6Addr>().unwrap(),
                5580,
                0,
                3,
            ))),
        ]
    );
}

#[test]
fn prepare_unix_socket_path_handles_missing_stale_active_and_regular_files() {
    let scratch = ScopedScratchDir::new("unix-sock");
    let sock_path = scratch.path().join("matter.sock");

    // 1. Non-existent socket path -> Ok(())
    prepare_unix_socket_path(&sock_path).expect("missing socket path should succeed");

    // 2. Active Unix socket -> Err(CliError::UnixSocketInUse) and socket remains on disk
    let active_listener = UnixListener::bind(&sock_path).expect("bind active UnixListener");
    let active_err =
        prepare_unix_socket_path(&sock_path).expect_err("active socket must not be removed");
    assert_eq!(active_err, CliError::UnixSocketInUse(sock_path.clone()));
    assert!(sock_path.exists());

    // 3. Stale Unix socket (listener dropped -> ECONNREFUSED) -> unlinks stale file and returns Ok(())
    drop(active_listener);
    assert!(sock_path.exists());
    prepare_unix_socket_path(&sock_path).expect("stale socket must be unlinked");
    assert!(!sock_path.exists());

    // 4. Regular non-socket file -> Err(CliError::UnixSocketInUse) and file is not unlinked
    let regular_file = scratch.path().join("not-a-socket.txt");
    fs::write(&regular_file, b"important data").expect("write regular file");
    let file_err =
        prepare_unix_socket_path(&regular_file).expect_err("regular file must not be unlinked");
    assert_eq!(file_err, CliError::UnixSocketInUse(regular_file.clone()));
    assert!(regular_file.exists());
}

// ============================================================================
// 3. StaticFileHandler & Dashboard Tests
// ============================================================================

#[test]
fn static_file_handler_serves_embedded_assets_production_mode_and_reserved_prefixes() {
    // Default dashboard (OTA enabled, BLE proxy enabled, production_mode = false)
    let handler = StaticFileHandler::new(DashboardConfig {
        disable_dashboard: false,
        production_mode: false,
        disable_ota: false,
        ble_proxy: true,
        override_dir: None,
    });

    assert_eq!(
        handler.reserved_prefixes(),
        &[
            "/ws".to_string(),
            "/health".to_string(),
            "/ota-upload".to_string(),
            "/ble".to_string()
        ]
    );

    let root_resp = handler.get("/");
    assert_eq!(root_resp.status, 200);
    assert_eq!(root_resp.content_type, "text/html; charset=utf-8");
    let root_html = root_resp.body_str().unwrap();
    assert!(root_html.contains("Matter Server Dashboard"));
    assert!(root_html.contains("<matter-dashboard-app"));
    assert!(root_html.contains("form-commission-code"));
    assert!(root_html.contains("form-commission-network"));
    assert!(root_html.contains("form-ota-upload"));
    assert!(root_html.contains("form-import-test-node"));
    assert!(!root_html.contains("__MATTERJS_PRODUCTION_MODE__"));

    let index_resp = handler.get("/index.html");
    assert_eq!(index_resp.status, 200);
    assert_eq!(index_resp.body, root_resp.body);

    let js_resp = handler.get("/app.js");
    assert_eq!(js_resp.status, 200);
    assert_eq!(
        js_resp.content_type,
        "application/javascript; charset=utf-8"
    );
    let js_body = js_resp.body_str().unwrap();
    assert_eq!(js_body, EMBEDDED_APP_JS);
    for expected_token in [
        "start_listening",
        "commission_with_code",
        "commission_on_network",
        "open_commissioning_window",
        "initiate_ota_upload",
        "/ota-upload/",
        "import_test_node",
        "ping_node",
        "remove_node",
        "__MATTERJS_PRODUCTION_MODE__",
    ] {
        assert!(
            js_body.contains(expected_token),
            "expected EMBEDDED_APP_JS to contain `{expected_token}`"
        );
    }

    let css_resp = handler.get("/styles.css");
    assert_eq!(css_resp.status, 200);
    assert_eq!(css_resp.content_type, "text/css; charset=utf-8");
    assert_eq!(css_resp.body_str().unwrap(), EMBEDDED_STYLES_CSS);

    let ico_resp = handler.get("/favicon.ico");
    assert_eq!(ico_resp.status, 200);
    assert_eq!(ico_resp.content_type, "image/x-icon");
    assert_eq!(ico_resp.body, EMBEDDED_FAVICON_ICO);

    // Reserved prefixes return 404 Not Found
    for reserved in [
        "/ws",
        "/ws?schema=14",
        "/ws/subpath",
        "/health",
        "/health/live",
        "/ota-upload",
        "/ota-upload/0123456789abcdef0123456789abcdef",
        "/ble",
        "/ble/proxy",
    ] {
        let resp = handler.get(reserved);
        assert_eq!(
            resp.status, 404,
            "expected reserved path `{reserved}` to return 404"
        );
    }

    // Disabled /ota-upload and /ble also return 404 Not Found
    let minimal_handler = StaticFileHandler::new(DashboardConfig {
        disable_dashboard: false,
        production_mode: true,
        disable_ota: true,
        ble_proxy: false,
        override_dir: None,
    });
    assert_eq!(
        minimal_handler.reserved_prefixes(),
        &["/ws".to_string(), "/health".to_string()]
    );
    assert_eq!(minimal_handler.get("/ota-upload/123").status, 404);
    assert_eq!(minimal_handler.get("/ble").status, 404);

    // Production mode injects script immediately before </head>
    let prod_index = minimal_handler.get("/");
    assert_eq!(prod_index.status, 200);
    let expected_marker = format!("{PRODUCTION_MODE_SCRIPT}</head>");
    assert!(
        prod_index.body_str().unwrap().contains(&expected_marker),
        "production mode must inject script immediately before </head>"
    );

    // Unclaimed HTTP request with Upgrade: websocket immediately receives 404 Not Found (Connection: close)
    let ws_upgrade_resp =
        minimal_handler.handle_request("GET", "/unknown-ws", &[("Upgrade", "websocket")]);
    assert_eq!(ws_upgrade_resp.status, 404);
    assert_eq!(ws_upgrade_resp.header("Connection"), Some("close"));
    assert!(ws_upgrade_resp.is_unclaimed_websocket_upgrade);
    assert_eq!(
        ws_upgrade_resp.to_http_bytes(),
        UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE
    );

    // Disabled dashboard returns 404 for all routes
    let disabled_handler = StaticFileHandler::new(DashboardConfig {
        disable_dashboard: true,
        production_mode: false,
        disable_ota: false,
        ble_proxy: false,
        override_dir: None,
    });
    assert_eq!(disabled_handler.get("/").status, 404);
    assert_eq!(disabled_handler.get("/index.html").status, 404);
    assert_eq!(disabled_handler.get("/app.js").status, 404);
}

#[test]
fn static_file_handler_override_dir_and_traversal_rejection() {
    let scratch = ScopedScratchDir::new("dashboard-override");
    fs::write(
        scratch.path().join("index.html"),
        "<html><head><title>Custom Override</title></head><body>Override</body></html>",
    )
    .expect("write custom index.html");
    fs::write(scratch.path().join("custom.js"), "console.log('override');")
        .expect("write custom.js");

    let handler = StaticFileHandler::new(DashboardConfig {
        disable_dashboard: false,
        production_mode: true,
        disable_ota: false,
        ble_proxy: false,
        override_dir: Some(scratch.path().to_path_buf()),
    });

    let index_resp = handler.get("/");
    assert_eq!(index_resp.status, 200);
    let body = index_resp.body_str().unwrap();
    assert!(body.contains("Custom Override"));
    assert!(body.contains(&format!("{PRODUCTION_MODE_SCRIPT}</head>")));

    let custom_js = handler.get("/custom.js");
    assert_eq!(custom_js.status, 200);
    assert_eq!(
        custom_js.content_type,
        "application/javascript; charset=utf-8"
    );
    assert_eq!(custom_js.body_str().unwrap(), "console.log('override');");

    // Path traversal attempts return 404 Not Found
    assert_eq!(handler.get("/../Cargo.toml").status, 404);
    assert_eq!(handler.get("/..%2fCargo.toml").status, 404);
    assert_eq!(
        inject_production_mode_script("<html><head></head></html>", false),
        "<html><head></head></html>"
    );
}

// ============================================================================
// 4. DynamicLogController & RotatingFileLogger Tests
// ============================================================================

#[test]
fn log_level_value_normalization_and_dynamic_log_controller_atomic_updates() {
    assert_eq!(
        LogLevelValue::parse("CRITICAL").unwrap().as_str(),
        "critical"
    );
    assert_eq!(LogLevelValue::parse("Fatal").unwrap().as_str(), "critical");
    assert_eq!(LogLevelValue::parse("ERROR").unwrap().as_str(), "error");
    assert_eq!(LogLevelValue::parse("WARN").unwrap().as_str(), "warning");
    assert_eq!(LogLevelValue::parse("warning").unwrap().as_str(), "warning");
    assert_eq!(LogLevelValue::parse("Notice").unwrap().as_str(), "notice");
    assert_eq!(LogLevelValue::parse("INFO").unwrap().as_str(), "info");
    assert_eq!(LogLevelValue::parse("DEBUG").unwrap().as_str(), "debug");
    assert_eq!(LogLevelValue::parse("verbose").unwrap().as_str(), "debug");
    assert!(matches!(
        LogLevelValue::parse("invalid-level"),
        Err(LoggingError::InvalidLogLevel(_))
    ));

    let controller = DynamicLogController::new(LogLevelValue::Info, Some(LogLevelValue::Warning));
    let initial = controller.get_loglevel();
    assert_eq!(initial.console_loglevel, "info");
    assert_eq!(initial.file_loglevel.as_deref(), Some("warning"));

    // Update both console and file levels atomically (normalizing "warn" -> "warning" and "fatal" -> "critical")
    let updated = controller
        .set_loglevel(Some("debug"), Some("fatal"))
        .expect("set_loglevel");
    assert_eq!(updated.console_loglevel, "debug");
    assert_eq!(updated.file_loglevel.as_deref(), Some("critical"));
    assert_eq!(controller.console_loglevel(), LogLevelValue::Debug);
    assert_eq!(controller.file_loglevel(), Some(LogLevelValue::Critical));

    // Invalid file loglevel must not mutate console_loglevel (atomicity check)
    let err = controller
        .set_loglevel(Some("error"), Some("not-a-valid-level"))
        .expect_err("invalid file level must fail");
    assert!(matches!(err, LoggingError::InvalidLogLevel(_)));
    assert_eq!(controller.console_loglevel(), LogLevelValue::Debug);
    assert_eq!(controller.file_loglevel(), Some(LogLevelValue::Critical));

    // JSON command payload test
    let via_json = controller
        .set_loglevel_from_json(&serde_json::json!({
            "console_loglevel": "warn"
        }))
        .expect("set_loglevel_from_json");
    assert_eq!(via_json.console_loglevel, "warning");
    assert_eq!(via_json.file_loglevel.as_deref(), Some("critical"));
    assert!(controller.should_log_console(LogLevelValue::Warning));
    assert!(!controller.should_log_console(LogLevelValue::Info));
    assert!(controller.should_log_file(LogLevelValue::Critical));
    assert!(!controller.should_log_file(LogLevelValue::Error));

    // Verify real `tracing::info!` / `tracing::debug!` / `tracing::warn!` events written to
    // `RotatingFileLogger` respect independent `console_loglevel` and `file_loglevel` changes
    let scratch = ScopedScratchDir::new("tracing-file-logger");
    let trace_log_path = scratch.path().join("tracing-events.log");
    let file_logger = RotatingFileLogger::open(&trace_log_path).expect("open tracing log file");
    let trace_ctrl = DynamicLogController::new(LogLevelValue::Info, Some(LogLevelValue::Info))
        .with_file_logger(file_logger.clone());

    tracing::info!("unit-trace-info-initial");
    tracing::debug!("unit-trace-debug-suppressed-initially");

    // Set console=debug, file=warning -> debug & info must NOT be written to file, warn MUST be written
    trace_ctrl
        .set_loglevel(Some("debug"), Some("warn"))
        .expect("set console=debug, file=warn");
    assert!(trace_ctrl.should_log_console(tracing::Level::DEBUG));
    assert!(!trace_ctrl.should_log_file(tracing::Level::DEBUG));
    assert!(!trace_ctrl.should_log_file(tracing::Level::INFO));
    assert!(trace_ctrl.should_log_file(tracing::Level::WARN));

    tracing::debug!("unit-trace-debug-console-only");
    tracing::info!("unit-trace-info-console-only");
    tracing::warn!("unit-trace-warn-written-to-file");

    // Set console=error, file=debug -> debug & info MUST be written to file even though console is error
    trace_ctrl
        .set_loglevel(Some("error"), Some("debug"))
        .expect("set console=error, file=debug");
    assert!(!trace_ctrl.should_log_console(tracing::Level::INFO));
    assert!(trace_ctrl.should_log_file(tracing::Level::DEBUG));

    tracing::debug!("unit-trace-debug-file-only");
    tracing::info!("unit-trace-info-file-only");
    file_logger.flush().expect("flush file logger");

    let file_contents = fs::read_to_string(&trace_log_path).expect("read tracing log file");
    assert!(file_contents.contains("unit-trace-info-initial"));
    assert!(!file_contents.contains("unit-trace-debug-suppressed-initially"));
    assert!(!file_contents.contains("unit-trace-debug-console-only"));
    assert!(!file_contents.contains("unit-trace-info-console-only"));
    assert!(file_contents.contains("unit-trace-warn-written-to-file"));
    assert!(file_contents.contains("unit-trace-debug-file-only"));
    assert!(file_contents.contains("unit-trace-info-file-only"));
    file_logger.shutdown().expect("shutdown file logger");
}

#[test]
fn rotating_file_logger_startup_rotation_7_backups_and_in_memory_buffering() {
    let scratch = ScopedScratchDir::new("rotating-logger");
    let log_path = scratch.path().join("logs").join("matter-server.log");

    // Pre-create parent dir, existing log file, and a stale .new file to verify startup rotation & cleanup
    fs::create_dir_all(log_path.parent().unwrap()).expect("create log dir");
    fs::write(&log_path, "boot-0\n").expect("seed boot-0");
    let stale_new = RotatingFileLogger::staging_new_path(&log_path);
    fs::write(&stale_new, "stale-staging\n").expect("seed stale .new");

    let logger = RotatingFileLogger::open(&log_path).expect("open RotatingFileLogger");
    assert!(!stale_new.exists(), "stale .new file must be removed");
    assert_eq!(
        fs::read_to_string(RotatingFileLogger::backup_path(&log_path, 1)).expect("read .1"),
        "boot-0\n"
    );

    logger.write_line("gen-1").expect("write gen-1");
    logger.flush().expect("flush gen-1");

    // Test in-memory buffering during the atomic .new flush-and-rename window
    logger
        .rotate_with_hook(|| {
            assert!(logger.is_buffering());
            logger
                .write_line("buffered-during-rotation-A")
                .expect("buffer write A");
            logger
                .write_line("buffered-during-rotation-B")
                .expect("buffer write B");
            assert!(logger.buffered_bytes_len() > 0);
        })
        .expect("rotate_with_hook");

    assert!(!logger.is_buffering());
    assert_eq!(logger.buffered_bytes_len(), 0);
    assert!(!stale_new.exists());

    // After rotation, .1 has "gen-1\n", .2 has "boot-0\n", and active file has the buffered lines
    assert_eq!(
        fs::read_to_string(RotatingFileLogger::backup_path(&log_path, 1)).expect("read .1"),
        "gen-1\n"
    );
    assert_eq!(
        fs::read_to_string(RotatingFileLogger::backup_path(&log_path, 2)).expect("read .2"),
        "boot-0\n"
    );
    assert_eq!(
        fs::read_to_string(&log_path).expect("read active log"),
        "buffered-during-rotation-A\nbuffered-during-rotation-B\n"
    );

    // Perform 7 more rotations to verify LOG_BACKUP_COUNT = 7 cap (.1..=.7 exist, .8 never exists)
    for round in 2..=8 {
        logger
            .write_line(&format!("round-{round}"))
            .expect("write round");
        logger.rotate().expect("rotate round");
    }

    for idx in 1..=LOG_BACKUP_COUNT {
        let backup = RotatingFileLogger::backup_path(&log_path, idx);
        assert!(backup.exists(), "expected backup .{idx} to exist");
    }
    assert!(
        !RotatingFileLogger::backup_path(&log_path, LOG_BACKUP_COUNT + 1).exists(),
        "backup .8 must not exist"
    );

    // Write final line before shutdown and verify shutdown flushes it
    logger
        .write_line("final-before-shutdown")
        .expect("write final line");
    logger.shutdown().expect("shutdown logger");
    assert_eq!(
        fs::read_to_string(&log_path).expect("read final active log"),
        "final-before-shutdown\n"
    );
}

#[test]
fn default_aead_secret_seal_master_key_creation_reload_and_hex_support() {
    let scratch = ScopedScratchDir::new("default-aead-seal");
    let storage_dir = scratch.path().join("raw-key-storage");

    let seal1 = load_or_create_default_aead_seal(&storage_dir).expect("create default AEAD seal");
    let key_path = storage_dir.join(DEFAULT_SEAL_KEY_FILE);
    assert!(key_path.is_file());
    let key_bytes = fs::read(&key_path).expect("read seal-master.key");
    assert_eq!(key_bytes.len(), 32);
    assert_ne!(key_bytes.as_slice(), &[0u8; 32]);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "seal-master.key must have 0o600 permissions");
    }

    let aad = "matter-rs:config:wifi-credentials:v1";
    let sealed = seal1.seal(aad, b"top-secret-wifi-pass").expect("seal");
    assert_eq!(sealed.scheme(), SCHEME_CHACHA20_POLY1305_V1);
    assert_ne!(sealed.scheme(), SCHEME_PLAINTEXT_TEST_V1);
    assert_eq!(sealed.key_id(), DEFAULT_SEAL_KEY_ID);

    // Reloading from the same storage_dir reuses the persisted 32-byte key
    let seal2 =
        load_or_create_default_aead_seal(&storage_dir).expect("reload existing default AEAD seal");
    let opened = seal2
        .open(aad, &sealed)
        .expect("unseal with reloaded master key");
    assert_eq!(opened, b"top-secret-wifi-pass");

    // Also support 64-character hex-encoded seal-master.key files
    let hex_dir = scratch.path().join("hex-key-storage");
    fs::create_dir_all(&hex_dir).unwrap();
    let hex_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n";
    fs::write(hex_dir.join(DEFAULT_SEAL_KEY_FILE), hex_key).unwrap();

    let hex_seal = load_or_create_default_aead_seal(&hex_dir).expect("load hex seal-master.key");
    let hex_sealed = hex_seal.seal(aad, b"hex-secret").expect("seal with hex");
    assert_eq!(hex_sealed.scheme(), SCHEME_CHACHA20_POLY1305_V1);
    assert_eq!(hex_seal.open(aad, &hex_sealed).unwrap(), b"hex-secret");
}
