#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("crate must live under <repo>/crates/rs-matter-ws-client")
        .to_path_buf()
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if file_name == ".git" || file_name == "target" {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

#[test]
fn zero_em_or_en_dashes_across_repository() {
    let root = repo_root();
    let mut files = Vec::new();
    collect_files(&root, &mut files);
    files.sort();

    let binary_extensions = [
        "png", "jpg", "jpeg", "gif", "ico", "webp", "woff", "woff2", "ttf", "otf", "ota", "bin",
        "der", "redb", "db", "sqlite", "gz", "tar", "zip", "wasm", "pdf",
    ];

    let mut violations = Vec::new();
    for file in files {
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if binary_extensions.contains(&ext.as_str()) {
            continue;
        }
        let rel = file.strip_prefix(&root).unwrap_or(&file);
        let content = fs::read_to_string(&file).unwrap_or_else(|err| {
            panic!(
                "non-binary repository file `{}` failed UTF-8 decoding: {err}",
                rel.display()
            )
        });
        for (line_idx, line) in content.lines().enumerate() {
            if line.contains('\u{2014}') || line.contains('\u{2013}') {
                violations.push(format!(
                    "{}:{}: found forbidden em/en dash",
                    rel.display(),
                    line_idx + 1
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Typography invariant violated (em/en dashes found):\n{}",
        violations.join("\n")
    );
}

#[test]
fn zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources() {
    let root = repo_root();

    let root_cargo_toml =
        fs::read_to_string(root.join("Cargo.toml")).expect("read root Cargo.toml");
    for required_lint in [
        "[workspace.lints.rust]",
        "unsafe_code = \"forbid\"",
        "[workspace.lints.clippy]",
        "unwrap_used = \"deny\"",
        "expect_used = \"deny\"",
        "let_underscore_must_use = \"deny\"",
        "dbg_macro = \"deny\"",
        "todo = \"deny\"",
    ] {
        assert!(
            root_cargo_toml.contains(required_lint),
            "root Cargo.toml missing required workspace lint declaration `{required_lint}`"
        );
    }

    for crate_name in [
        "rs-matter-ws-client",
        "rs-matter-ws-controller",
        "matter-rs-server",
    ] {
        let crate_cargo_toml =
            fs::read_to_string(root.join("crates").join(crate_name).join("Cargo.toml"))
                .expect("read crate Cargo.toml");
        assert!(
            crate_cargo_toml.contains("[lints]") && crate_cargo_toml.contains("workspace = true"),
            "crates/{crate_name}/Cargo.toml must declare `[lints]` with `workspace = true`"
        );
    }

    let crates_dir = root.join("crates");
    let mut files = Vec::new();
    collect_files(&crates_dir, &mut files);
    files.sort();

    let forbidden_substrings = [
        ".unwrap()",
        ".expect(",
        ".lock().unwrap()",
        ".read().unwrap()",
        ".write().unwrap()",
        "dbg!(",
        "todo!(",
        "unimplemented!(",
        "panic!(",
        "unreachable!(",
        "let _ =",
    ];
    let forbidden_allow_lints = [
        "unsafe_code",
        "unwrap_used",
        "expect_used",
        "let_underscore_must_use",
        "dbg_macro",
        "todo",
    ];

    let mut violations = Vec::new();
    for file in files {
        let rel = file.strip_prefix(&root).unwrap_or(&file);
        let rel_str = rel.to_string_lossy();
        if !rel_str.contains("/src/") || !rel_str.ends_with(".rs") {
            continue;
        }
        let content = fs::read_to_string(&file).expect("read rust source");
        for (line_idx, raw_line) in content.lines().enumerate() {
            let code_line = raw_line.split("//").next().unwrap_or("");
            if code_line.trim() == "#[cfg(test)]" {
                break;
            }
            for pat in forbidden_substrings {
                if code_line.contains(pat) {
                    violations.push(format!(
                        "{}:{}: forbidden pattern `{pat}` in `{}`",
                        rel.display(),
                        line_idx + 1,
                        code_line.trim()
                    ));
                }
            }
            if code_line.contains("allow(") {
                for lint in forbidden_allow_lints {
                    if code_line.contains(lint) {
                        violations.push(format!(
                            "{}:{}: forbidden `allow(...)` suppression for `{lint}` in `{}`",
                            rel.display(),
                            line_idx + 1,
                            code_line.trim()
                        ));
                    }
                }
            }
            for token in code_line.split(|c: char| !c.is_alphanumeric() && c != '_') {
                if token == "unsafe" {
                    violations.push(format!(
                        "{}:{}: forbidden `unsafe` keyword in `{}`",
                        rel.display(),
                        line_idx + 1,
                        code_line.trim()
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Panic-free / unsafe-free guardrail violated in production sources:\n{}",
        violations.join("\n")
    );
}

#[test]
fn zero_forbidden_glossary_synonyms_in_production_identifiers() {
    let root = repo_root();
    let crates_dir = root.join("crates");
    let mut files = Vec::new();
    collect_files(&crates_dir, &mut files);
    files.sort();

    let forbidden_compound_identifiers = [
        "commissioner_ca",
        "pki_provider",
        "root_signer",
        "device_certificate",
        "client_cert",
        "operational_credential",
        "unpaired_device",
        "candidate_node",
        "pairing_string",
        "setup_code",
        "pairing_flow",
        "onboarding_job",
        "ble_serial",
        "gatt_stream",
        "certificate_store",
        "device_database",
        "firmware_server",
        "device_tree",
        "object_model",
        "thread_gateway",
        "mesh_router",
        "sleepy_node",
        "low_power_device",
        "event_loop",
        "io_thread",
        "protocol_runner",
        "polling_job",
        "attribute_watcher",
        "state_store",
        "property_map",
        "network_map",
        "mesh_view",
        "gateway_daemon",
        "bridge_service",
        "coordinator_server",
        "socket_client",
        "peer_channel",
        "subscriber_connection",
        "handshake_banner",
        "hello_packet",
        "server_metadata",
        "rpc_call",
        "action_request",
        "push_webhook",
        "callback_message",
        "property_key",
        "attribute_uri",
        "cluster_key",
        "tlv_mapper",
        "json_converter",
        "attribute_serializer",
        "remote_hci_tunnel",
        "bluetooth_relay",
        "gatt_forwarder",
        "upload_token",
        "firmware_session",
        "staging_handle",
        "old_database",
        "v1_config",
        "python_state_file",
        "vendor_scraper",
        "attribute_timer",
        "fallback_reader",
        "mock_device",
        "dummy_node",
        "fake_accessory",
        "video_pipeline",
        "rtsp_stream",
        "media_channel",
    ];

    let mut violations = Vec::new();
    for file in files {
        let rel = file.strip_prefix(&root).unwrap_or(&file);
        let rel_str = rel.to_string_lossy();
        if !rel_str.contains("/src/") || !rel_str.ends_with(".rs") {
            continue;
        }
        let content = fs::read_to_string(&file).expect("read rust source");
        for (line_idx, raw_line) in content.lines().enumerate() {
            let code_line = raw_line.split("//").next().unwrap_or("");
            if code_line.trim() == "#[cfg(test)]" {
                break;
            }
            let lower_line = code_line.to_ascii_lowercase();
            for compound in forbidden_compound_identifiers {
                if lower_line.contains(compound) {
                    violations.push(format!(
                        "{}:{}: forbidden GLOSSARY synonym `{compound}`",
                        rel.display(),
                        line_idx + 1
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "GLOSSARY.md vocabulary guardrail violated:\n{}",
        violations.join("\n")
    );
}

#[test]
fn serde_boundary_and_layering_invariants_enforced() {
    let root = repo_root();

    let ws_client_cargo_toml = fs::read_to_string(
        root.join("crates")
            .join("rs-matter-ws-client")
            .join("Cargo.toml"),
    )
    .expect("read crates/rs-matter-ws-client/Cargo.toml");
    assert!(
        !ws_client_cargo_toml.contains("rs-matter-controller"),
        "rs-matter-ws-client must not depend on rs-matter-controller"
    );
    for line in ws_client_cargo_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("name =") {
            continue;
        }
        assert!(
            !trimmed.contains("rs-matter"),
            "rs-matter-ws-client must not depend on rs-matter (found `{trimmed}`)"
        );
    }

    let crates_dir = root.join("crates");
    let mut files = Vec::new();
    collect_files(&crates_dir, &mut files);
    files.sort();

    let mut source_contents = Vec::new();
    for file in files {
        let rel = file.strip_prefix(&root).unwrap_or(&file);
        let rel_str = rel.to_string_lossy();
        if rel_str.contains("/src/") && rel_str.ends_with(".rs") {
            let content = fs::read_to_string(&file).expect("read rust source");
            source_contents.push((rel_str.into_owned(), content));
        }
    }

    let required_boundary_structs = [
        "ServerInfoMessage",
        "CommandMessage",
        "SuccessResultMessage",
        "ErrorResultMessage",
        "MatterNodeData",
        "BleHelloMessage",
        "OtaUploadTicket",
        "ServerConfigRecord",
        "NamedCredentialEntry",
        "CliOptions",
        "WebSocketSessionSnapshot",
        "WebSocketControllerSnapshot",
        "BleProxyHubSnapshot",
        "OtaUploadRegistrySnapshot",
        "ClusterCodecRegistrySnapshot",
        "ConfigStorageSnapshot",
        "MatterServerSnapshot",
    ];
    assert_eq!(required_boundary_structs.len(), 17);

    for struct_name in required_boundary_structs {
        let pub_struct_decl = format!("pub struct {struct_name}");
        let impl_decl = format!("impl {struct_name}");
        let try_from_attr = format!("try_from = \"Raw{struct_name}\"");
        let try_from_impl = format!("impl TryFrom<Raw{struct_name}> for {struct_name}");
        let deny_unknown_pub =
            format!("#[serde(deny_unknown_fields)]\npub struct Raw{struct_name}");
        let deny_unknown_priv = format!("#[serde(deny_unknown_fields)]\nstruct Raw{struct_name}");
        let requires_try_new = !struct_name.ends_with("Snapshot");

        let matched = source_contents.iter().any(|(_, content)| {
            let normalized = content.replace("\r\n", "\n");
            normalized.contains(&pub_struct_decl)
                && normalized.contains(&impl_decl)
                && normalized.contains(&try_from_attr)
                && normalized.contains(&try_from_impl)
                && (normalized.contains(&deny_unknown_pub)
                    || normalized.contains(&deny_unknown_priv))
                && normalized.contains("pub fn validate(")
                && (!requires_try_new || normalized.contains("pub fn try_new"))
        });

        assert!(
            matched,
            "missing #[serde(try_from = \"Raw{struct_name}\")] + #[serde(deny_unknown_fields)] + try_new/validate boundary struct for `{struct_name}`"
        );
    }

    let has_attribute_path_serde = source_contents.iter().any(|(_, content)| {
        let normalized = content.replace("\r\n", "\n");
        normalized.contains(
            "#[serde(try_from = \"RawAttributePath\", into = \"String\")]\npub struct AttributePath",
        ) && normalized.contains("impl AttributePath")
            && normalized.contains("pub fn try_new")
            && normalized.contains("pub fn parse")
            && normalized.contains("pub fn validate(")
    });
    assert!(
        has_attribute_path_serde,
        "AttributePath must have #[serde(try_from = \"RawAttributePath\", into = \"String\")], `pub fn try_new`, `pub fn parse`, and `pub fn validate`"
    );

    let has_ble_btp_frame_validation = source_contents.iter().any(|(_, content)| {
        let normalized = content.replace("\r\n", "\n");
        normalized.contains("pub struct BleBtpFrame")
            && normalized.contains("impl BleBtpFrame")
            && normalized.contains("pub fn try_new")
            && normalized.contains("pub fn decode")
            && normalized.contains("pub fn validate(")
    });
    assert!(
        has_ble_btp_frame_validation,
        "BleBtpFrame must define `pub fn try_new`, `pub fn decode`, and `pub fn validate`"
    );

    let required_diagnostic_snapshots = [
        (
            "crates/matter-rs-server/src/server.rs",
            "MatterServer",
            "MatterServerSnapshot",
        ),
        (
            "crates/rs-matter-ws-controller/src/handler.rs",
            "WebSocketControllerHandler",
            "WebSocketControllerSnapshot",
        ),
        (
            "crates/rs-matter-ws-controller/src/ble_proxy.rs",
            "BleProxyHandler",
            "BleProxyHubSnapshot",
        ),
        (
            "crates/rs-matter-ws-controller/src/ota_upload.rs",
            "OtaUploadRegistry",
            "OtaUploadRegistrySnapshot",
        ),
        (
            "crates/rs-matter-ws-controller/src/codec.rs",
            "ClusterCodecRegistry",
            "ClusterCodecRegistrySnapshot",
        ),
        (
            "crates/rs-matter-ws-controller/src/config.rs",
            "ConfigStorage",
            "ConfigStorageSnapshot",
        ),
    ];
    assert_eq!(required_diagnostic_snapshots.len(), 6);

    for (expected_rel_path, owner_type, snapshot_type) in required_diagnostic_snapshots {
        let (_, file_content) = source_contents
            .iter()
            .find(|(rel_path, _)| rel_path.replace('\\', "/") == expected_rel_path)
            .unwrap_or_else(|| {
                panic!("missing canonical diagnostic snapshot module `{expected_rel_path}`")
            });
        let normalized = file_content.replace("\r\n", "\n");
        let impl_owner = format!("impl {owner_type}");
        let sync_sig = format!("pub fn diagnostic_snapshot(&self) -> {snapshot_type}");
        let async_sig = format!("pub async fn diagnostic_snapshot(&self) -> {snapshot_type}");
        let result_sig = format!("pub fn diagnostic_snapshot(&self) -> Result<{snapshot_type},");
        assert!(
            normalized.contains(&impl_owner)
                && (normalized.contains(&sync_sig)
                    || normalized.contains(&async_sig)
                    || normalized.contains(&result_sig)),
            "`{owner_type}::diagnostic_snapshot(&self) -> {snapshot_type}` missing in `{expected_rel_path}`"
        );
    }

    let issues_dir = root
        .join(".scratch")
        .join("matter-rs-server")
        .join("issues");
    let mut issue_files = Vec::new();
    for entry in fs::read_dir(&issues_dir).expect("read .scratch/matter-rs-server/issues") {
        let entry = entry.expect("issue dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("md") {
            issue_files.push(path);
        }
    }
    issue_files.sort();

    for ticket_num in 1..=15 {
        let prefix = format!("{ticket_num:02}-");
        let matching_file = issue_files
            .iter()
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&prefix))
            })
            .unwrap_or_else(|| panic!("missing issue file with prefix `{prefix}`"));
        let content = fs::read_to_string(matching_file).expect("read issue file");
        let has_closed_status = content.lines().any(|line| line.trim() == "Status: closed");
        assert!(
            has_closed_status,
            "issue file `{}` must have `Status: closed`",
            matching_file.display()
        );
    }

    let map_path = root
        .join(".scratch")
        .join("matter-rs-server")
        .join("map.md");
    let map_content = fs::read_to_string(&map_path).expect("read .scratch/matter-rs-server/map.md");
    assert!(
        !map_content.contains("Status: ready-for-agent")
            && !map_content.contains("Status: open")
            && !map_content.contains("Status: claimed"),
        "map.md must mark all implementation tickets as `Status: closed`"
    );
}

fn is_valid_iso_date(candidate: &str) -> bool {
    let bytes = candidate.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let year = u16::from(bytes[0] - b'0') * 1000
        + u16::from(bytes[1] - b'0') * 100
        + u16::from(bytes[2] - b'0') * 10
        + u16::from(bytes[3] - b'0');
    if year == 0 {
        return false;
    }
    let month = (bytes[5] - b'0') * 10 + (bytes[6] - b'0');
    let day = (bytes[8] - b'0') * 10 + (bytes[9] - b'0');
    if !(1..=12).contains(&month) {
        return false;
    }
    let is_leap_year = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_days = [
        31,
        if is_leap_year { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let max_day = max_days[usize::from(month - 1)];
    (1..=max_day).contains(&day)
}

fn has_valid_on_iso_date(line: &str) -> bool {
    let mut rest = line;
    while let Some(pos) = rest.find("On ") {
        let after = &rest[pos + "On ".len()..];
        if after.len() >= 10 && is_valid_iso_date(&after[..10]) {
            let next_is_digit = after.as_bytes().get(10).is_some_and(u8::is_ascii_digit);
            if !next_is_digit {
                return true;
            }
        }
        rest = after;
    }
    false
}

fn extract_markdown_link_targets(line: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let mut rest = line;
    while let Some(mid_pos) = rest.find("](") {
        let before = &rest[..mid_pos];
        let after = &rest[mid_pos + 2..];
        if let Some(open_pos) = before.rfind('[') {
            let label = &before[open_pos + 1..];
            if !label.contains(']') {
                if let Some(close_pos) = after.find(')') {
                    targets.push(&after[..close_pos]);
                    rest = &after[close_pos + 1..];
                    continue;
                }
            }
        }
        rest = after;
    }
    targets
}

#[test]
fn schedule_1_wiki_lint_and_link_check() {
    assert!(is_valid_iso_date("2026-11-09"));
    assert!(is_valid_iso_date("2024-02-29"));
    assert!(!is_valid_iso_date("2026-02-29"));
    assert!(!is_valid_iso_date("2026-04-31"));
    assert!(!is_valid_iso_date("2026-13-01"));

    let root = repo_root();
    let wiki_dir = root.join(".scratch").join("wiki");
    assert!(wiki_dir.is_dir(), ".scratch/wiki directory must exist");

    let index_path = wiki_dir.join("index.md");
    let index_content = fs::read_to_string(&index_path).expect("read .scratch/wiki/index.md");

    for required_section in [
        "## Architecture & Audits",
        "## Standards & Environment",
        "## Operations & Preferences",
    ] {
        assert!(
            index_content.contains(required_section),
            "index.md missing section `{required_section}`"
        );
    }

    let mut indexed_pages = BTreeSet::new();
    for line in index_content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("- [") {
            let Some((_, after_open)) = trimmed.split_once("](") else {
                panic!("malformed link in index.md: {trimmed}");
            };
            let Some((link_target, summary)) = after_open.split_once(") - ") else {
                panic!("index.md entry missing `) - ` summary separator: {trimmed}");
            };
            assert!(
                !summary.trim().is_empty(),
                "index.md entry has empty summary: {trimmed}"
            );
            assert!(
                indexed_pages.insert(link_target.to_string()),
                "duplicate wiki link in index.md: {link_target}"
            );
        }
    }

    for indexed_page in &indexed_pages {
        let path_part = indexed_page.split('#').next().unwrap_or("");
        assert!(
            wiki_dir.join(path_part).is_file(),
            "indexed wiki page `{indexed_page}` in index.md does not exist on disk in .scratch/wiki/"
        );
    }

    let mut wiki_files = Vec::new();
    for entry in fs::read_dir(&wiki_dir).expect("read wiki dir") {
        let entry = entry.expect("wiki entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("md") {
            wiki_files.push(path);
        }
    }
    wiki_files.sort();

    let mut verified_commits = BTreeSet::new();

    for wiki_file in &wiki_files {
        let file_name = wiki_file
            .file_name()
            .and_then(|n| n.to_str())
            .expect("wiki filename");
        if file_name != "index.md" {
            assert!(
                indexed_pages.contains(file_name),
                "wiki file `{file_name}` is not listed in .scratch/wiki/index.md"
            );
        }

        let content = fs::read_to_string(wiki_file).expect("read wiki file");
        let first_line = content.lines().next().unwrap_or("");
        assert!(
            first_line.starts_with("# "),
            "{file_name} must start with a top-level `# ` heading"
        );

        for (line_idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();

            for target in extract_markdown_link_targets(trimmed) {
                assert!(
                    !target.trim().is_empty(),
                    "{file_name}:{}: empty markdown link target",
                    line_idx + 1
                );
                if target.contains("://") || target.starts_with("mailto:") {
                    continue;
                }
                let path_part = target.split('#').next().unwrap_or("");
                if !path_part.is_empty() {
                    let resolved = wiki_dir.join(path_part);
                    assert!(
                        resolved.is_file() || resolved.is_dir(),
                        "{file_name}:{}: broken relative wiki link target `{target}`",
                        line_idx + 1
                    );
                }
            }

            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.ends_with("**:") {
                continue;
            }

            assert!(
                has_valid_on_iso_date(trimmed),
                "{file_name}:{}: narrative line missing valid `On YYYY-MM-DD` ISO date: {trimmed}",
                line_idx + 1
            );

            for word in trimmed.split(|c: char| !c.is_alphabetic()) {
                let lower = word.to_ascii_lowercase();
                assert!(
                    !matches!(lower.as_str(), "currently" | "now" | "today" | "presently"),
                    "{file_name}:{}: forbidden undated present-tense word `{word}`",
                    line_idx + 1
                );
            }

            let mut cited_commits_on_line = 0usize;
            let mut rest = trimmed;
            while let Some(pos) = rest.find("matter-rs-server@") {
                let after = &rest[pos + "matter-rs-server@".len()..];
                let sha: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_hexdigit())
                    .collect();
                assert!(
                    sha.len() >= 7,
                    "{file_name}:{}: invalid commit sha after matter-rs-server@",
                    line_idx + 1
                );
                cited_commits_on_line += 1;
                if !verified_commits.contains(&sha) {
                    let status = Command::new("git")
                        .arg("-C")
                        .arg(&root)
                        .arg("rev-parse")
                        .arg("--verify")
                        .arg(format!("{sha}^{{commit}}"))
                        .output()
                        .expect("run git rev-parse");
                    assert!(
                        status.status.success(),
                        "{file_name}:{}: git commit `matter-rs-server@{sha}` does not exist in repo",
                        line_idx + 1
                    );
                    verified_commits.insert(sha);
                }
                rest = after;
            }
            assert!(
                cited_commits_on_line > 0,
                "{file_name}:{}: narrative line missing `matter-rs-server@<sha>` commit citation: {trimmed}",
                line_idx + 1
            );
        }
    }

    verify_repo_markdown_relative_links(&root);
}

fn verify_markdown_file_relative_links(md_file: &Path, root: &Path) {
    let rel = md_file.strip_prefix(root).unwrap_or(md_file);
    let parent_dir = md_file.parent().expect("markdown parent directory");
    let content = fs::read_to_string(md_file).expect("read markdown file");
    for (line_idx, line) in content.lines().enumerate() {
        for target in extract_markdown_link_targets(line) {
            assert!(
                !target.trim().is_empty(),
                "{}:{}: empty markdown link target",
                rel.display(),
                line_idx + 1
            );
            if target.contains("://") || target.starts_with("mailto:") {
                continue;
            }
            let path_part = target.split('#').next().unwrap_or("");
            if !path_part.is_empty() {
                let resolved = parent_dir.join(path_part);
                assert!(
                    resolved.is_file() || resolved.is_dir(),
                    "{}:{}: broken relative markdown link target `{target}`",
                    rel.display(),
                    line_idx + 1
                );
            }
        }
    }
}

fn verify_repo_markdown_relative_links(root: &Path) {
    for top_md in ["AGENTS.md", "CODING_STANDARDS.md", "GLOSSARY.md"] {
        let md_path = root.join(top_md);
        assert!(
            md_path.is_file(),
            "required root document `{top_md}` must exist"
        );
        verify_markdown_file_relative_links(&md_path, root);
    }

    for dir in [
        root.join("docs"),
        root.join(".scratch").join("matter-rs-server"),
    ] {
        let mut files = Vec::new();
        collect_files(&dir, &mut files);
        files.sort();
        for file in files {
            if file.extension().and_then(|e| e.to_str()) == Some("md") {
                verify_markdown_file_relative_links(&file, root);
            }
        }
    }
}
