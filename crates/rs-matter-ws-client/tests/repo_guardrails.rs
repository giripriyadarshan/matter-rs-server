#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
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

/// Scans `key = value` lines of a flat TOML file into `(table, key, value)` triples, where
/// `table` is the enclosing `[table]` header (empty for the root table) and string quotes are
/// stripped. Sufficient for this repository's manifests; not a general TOML parser.
fn toml_entries(document: &str) -> Vec<(String, String, String)> {
    let mut entries = Vec::new();
    let mut table = String::new();
    for raw_line in document.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            table = line.trim_matches(['[', ']']).trim().to_string();
        } else if let Some((key, value)) = line.split_once('=') {
            entries.push((
                table.clone(),
                key.trim().to_string(),
                value.trim().trim_matches('"').to_string(),
            ));
        }
    }
    entries
}

fn toml_value<'a>(
    entries: &'a [(String, String, String)],
    table: &str,
    key: &str,
) -> Option<&'a str> {
    entries
        .iter()
        .find(|(t, k, _)| t == table && k == key)
        .map(|(_, _, v)| v.as_str())
}

/// The host target triple from `rustc -vV` (the `RUSTC` override first, as Cargo does), for
/// `cargo metadata --filter-platform`.
fn host_target_triple() -> String {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(&rustc)
        .arg("-vV")
        .output()
        .unwrap_or_else(|err| panic!("run `{} -vV`: {err}", rustc.to_string_lossy()));
    assert!(
        output.status.success(),
        "`{} -vV` failed:\n{}",
        rustc.to_string_lossy(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("host:"))
        .map(|host| host.trim().to_string())
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| panic!("`{} -vV` reports no `host:` line", rustc.to_string_lossy()))
}

const UPSTREAM_CONTROLLER_PACKAGE: &str = "rs-matter-controller";

/// Maps the `manifest_path` of every `rs-matter-controller` package that a workspace member
/// depends on directly, according to the `resolve` graph of `cargo metadata --format-version 1`
/// JSON, to the names of those members. Wherever the dependency is declared (once in the root
/// `[workspace.dependencies]` or in a member manifest), Cargo has already resolved it, so this never
/// parses `path` entries. Returns an error naming what is missing instead of an empty map, so the
/// upstream lockstep check cannot pass vacuously.
fn upstream_controller_manifests(
    metadata: &serde_json::Value,
) -> Result<BTreeMap<PathBuf, BTreeSet<String>>, String> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata JSON has no `packages` array")?;
    let package = |id: &serde_json::Value| packages.iter().find(|package| package["id"] == *id);
    let members = metadata["workspace_members"]
        .as_array()
        .ok_or("cargo metadata JSON has no `workspace_members` array")?;
    let nodes = metadata["resolve"]["nodes"].as_array().ok_or(
        "cargo metadata JSON has no `resolve.nodes` dependency graph (it must not run with \
         `--no-deps`), so the upstream `rs-matter-controller` manifest cannot be resolved",
    )?;
    let mut manifests: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    for member_id in members {
        let member = package(member_id)
            .and_then(|member| member["name"].as_str())
            .ok_or_else(|| {
                format!("workspace member {member_id} is not in cargo metadata `packages`")
            })?;
        let node = nodes
            .iter()
            .find(|node| node["id"] == *member_id)
            .ok_or_else(|| {
                format!("workspace member `{member}` is not in cargo metadata `resolve.nodes`")
            })?;
        for dependency in node["deps"].as_array().into_iter().flatten() {
            let dependency_package = package(&dependency["pkg"]).ok_or_else(|| {
                format!(
                    "dependency {} of `{member}` is not in cargo metadata `packages`",
                    dependency["pkg"]
                )
            })?;
            if dependency_package["name"] != UPSTREAM_CONTROLLER_PACKAGE {
                continue;
            }
            let manifest_path = dependency_package["manifest_path"].as_str().ok_or_else(|| {
                format!(
                    "cargo metadata reports no `manifest_path` for `{UPSTREAM_CONTROLLER_PACKAGE}` \
                     ({}), the dependency of `{member}`",
                    dependency["pkg"]
                )
            })?;
            manifests
                .entry(PathBuf::from(manifest_path))
                .or_default()
                .insert(member.to_string());
        }
    }
    if manifests.is_empty() {
        return Err(format!(
            "no workspace member depends on `{UPSTREAM_CONTROLLER_PACKAGE}` according to cargo \
             metadata, so the upstream edition and rust-version lockstep cannot be verified; \
             declare the upstream path dependency once in the root `[workspace.dependencies]` and \
             inherit it with `{UPSTREAM_CONTROLLER_PACKAGE} = {{ workspace = true }}`"
        ));
    }
    Ok(manifests)
}

/// Resolves a package's effective `[package]` `key` the way Cargo does: the package's own value,
/// or for `key.workspace = true` the `[workspace.package]` value of the nearest `Cargo.toml` (the
/// package's own, then its ancestors') that declares a `[workspace]` table.
fn resolve_package_field(package_dir: &Path, key: &str) -> String {
    let manifest = package_dir.join("Cargo.toml");
    let entries = toml_entries(
        &fs::read_to_string(&manifest)
            .unwrap_or_else(|err| panic!("read `{}`: {err}", manifest.display())),
    );
    if let Some(value) = toml_value(&entries, "package", key).filter(|v| !v.is_empty()) {
        return value.to_string();
    }
    let inherit_key = format!("{key}.workspace");
    assert_eq!(
        toml_value(&entries, "package", &inherit_key),
        Some("true"),
        "`{}` `[package]` declares neither `{key}` nor `{inherit_key} = true`",
        manifest.display()
    );
    let (workspace_manifest, workspace_document) = package_dir
        .ancestors()
        .map(|dir| dir.join("Cargo.toml"))
        .find_map(|candidate| {
            let document = fs::read_to_string(&candidate).ok()?;
            let declares_workspace = document.lines().any(|line| {
                let line = line.split('#').next().unwrap_or("").trim();
                line == "[workspace]" || line.starts_with("[workspace.")
            });
            declares_workspace.then_some((candidate, document))
        })
        .unwrap_or_else(|| {
            panic!(
                "`{}` inherits `{key}`, but no `Cargo.toml` at or above it declares `[workspace]`",
                manifest.display()
            )
        });
    toml_value(&toml_entries(&workspace_document), "workspace.package", key)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!(
                "`{}` `[workspace.package]` does not declare `{key}`",
                workspace_manifest.display()
            )
        })
}

fn is_identifier_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte offsets of `token` in `code`, skipping matches inside longer identifiers.
fn token_offsets(code: &str, token: &str) -> Vec<usize> {
    code.match_indices(token)
        .map(|(pos, _)| pos)
        .filter(|&pos| {
            !code[..pos].ends_with(is_identifier_char)
                && !code[pos + token.len()..].starts_with(is_identifier_char)
        })
        .collect()
}

/// Whether the raw `gen` identifier at byte `pos` of `code` names upstream's `cert` submodule,
/// either as a direct `cert::` path segment or as a direct item of a `cert::{..}` use group.
fn names_upstream_cert_gen_module(code: &str, pos: usize) -> bool {
    let mut prefix = code[..pos].trim_end();
    if prefix.ends_with(['{', ',']) {
        let mut depth = 0usize;
        let mut group_open = None;
        for (idx, ch) in prefix.char_indices().rev() {
            match ch {
                '}' => depth += 1,
                '{' if depth == 0 => {
                    group_open = Some(idx);
                    break;
                }
                '{' => depth -= 1,
                ';' if depth == 0 => break,
                _ => {}
            }
        }
        let Some(group_open) = group_open else {
            return false;
        };
        prefix = prefix[..group_open].trim_end();
    }
    prefix
        .strip_suffix("::")
        .and_then(|parent| parent.trim_end().strip_suffix("cert"))
        .is_some_and(|before| !before.ends_with(is_identifier_char))
}

#[test]
fn workspace_toolchain_edition_and_msrv_invariants() {
    let root = repo_root();

    let root_manifest =
        toml_entries(&fs::read_to_string(root.join("Cargo.toml")).expect("read root Cargo.toml"));
    assert_eq!(
        toml_value(&root_manifest, "workspace", "resolver"),
        Some("3"),
        "root Cargo.toml `[workspace]` must declare `resolver = \"3\"`"
    );
    let workspace_edition = toml_value(&root_manifest, "workspace.package", "edition")
        .filter(|v| !v.is_empty())
        .expect("root Cargo.toml `[workspace.package]` must declare `edition`");
    let workspace_rust_version = toml_value(&root_manifest, "workspace.package", "rust-version")
        .filter(|v| !v.is_empty())
        .expect("root Cargo.toml `[workspace.package]` must declare `rust-version`");
    for (table, key, value) in &root_manifest {
        let leaf_key = key.rsplit('.').next().unwrap_or(key);
        assert!(
            !matches!(leaf_key, "edition" | "rust-version")
                || (table == "workspace.package" && key == leaf_key),
            "root Cargo.toml `[{table}]` declares `{key} = {value}`; declare `edition` and \
             `rust-version` only in `[workspace.package]`"
        );
    }

    // Full metadata (not `--no-deps`): its resolve graph locates upstream wherever the dependency is
    // declared. `--filter-platform` spares an `--offline` run the packages of other targets (such as
    // the wasm-only `js-sys`), and `--locked` keeps this test from ever rewriting `Cargo.lock`.
    let host_triple = host_target_triple();
    let metadata_output = Command::new(env!("CARGO"))
        .current_dir(&root)
        .args([
            "metadata",
            "--offline",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            &host_triple,
        ])
        .output()
        .expect("run cargo metadata");
    assert!(
        metadata_output.status.success(),
        "cargo metadata failed, so neither the workspace members nor the upstream \
         `{UPSTREAM_CONTROLLER_PACKAGE}` manifest can be resolved:\n{}",
        String::from_utf8_lossy(&metadata_output.stderr)
    );
    let metadata: serde_json::Value =
        serde_json::from_slice(&metadata_output.stdout).expect("parse cargo metadata JSON");
    let packages = metadata["packages"]
        .as_array()
        .expect("cargo metadata `packages` array");
    let mut member_manifests: Vec<PathBuf> = metadata["workspace_members"]
        .as_array()
        .expect("cargo metadata `workspace_members` array")
        .iter()
        .map(|member_id| {
            let package = packages
                .iter()
                .find(|package| package["id"] == *member_id)
                .expect("workspace member id listed in cargo metadata `packages`");
            PathBuf::from(
                package["manifest_path"]
                    .as_str()
                    .expect("cargo metadata package `manifest_path` string"),
            )
        })
        .collect();
    member_manifests.sort();
    assert!(
        !member_manifests.is_empty(),
        "cargo metadata reported no workspace member manifests"
    );

    for manifest in &member_manifests {
        let rel = manifest.strip_prefix(&root).unwrap_or(manifest).display();
        let entries = toml_entries(&fs::read_to_string(manifest).expect("read member Cargo.toml"));
        for key in ["edition.workspace", "rust-version.workspace"] {
            assert_eq!(
                toml_value(&entries, "package", key),
                Some("true"),
                "{rel} `[package]` must declare `{key} = true`"
            );
        }
        assert_eq!(
            toml_value(&entries, "lints", "workspace"),
            Some("true"),
            "{rel} must declare `[lints]` with `workspace = true`"
        );
        for (table, key, value) in &entries {
            let leaf_key = key.rsplit('.').next().unwrap_or(key);
            assert!(
                leaf_key != "edition" && leaf_key != "rust-version",
                "{rel} `[{table}]` declares its own `{key} = {value}`; inherit it from \
                 `[workspace.package]` instead"
            );
        }
    }

    let rustfmt_toml =
        toml_entries(&fs::read_to_string(root.join("rustfmt.toml")).expect("read rustfmt.toml"));
    for key in ["edition", "style_edition"] {
        assert_eq!(
            toml_value(&rustfmt_toml, "", key),
            Some(workspace_edition),
            "rustfmt.toml `{key}` must equal the workspace edition `{workspace_edition}`"
        );
    }

    let upstream_manifests = upstream_controller_manifests(&metadata).unwrap_or_else(|err| {
        panic!("cannot resolve the upstream `{UPSTREAM_CONTROLLER_PACKAGE}` manifest: {err}")
    });
    for (upstream_manifest, dependents) in &upstream_manifests {
        let package_dir = upstream_manifest
            .parent()
            .expect("upstream manifest directory");
        let dependents = dependents
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        for (key, ours) in [
            ("edition", workspace_edition),
            ("rust-version", workspace_rust_version),
        ] {
            let upstream = resolve_package_field(package_dir, key);
            assert!(
                upstream == ours,
                "workspace `{key}` is `{ours}` but upstream `{UPSTREAM_CONTROLLER_PACKAGE}` ({}, a \
                 dependency of {dependents}) resolves `{key}` to `{upstream}`; ADR-0001's \
                 2026-11-09 amendment requires changing `edition` and `rust-version` in lockstep \
                 with upstream",
                upstream_manifest.display()
            );
        }
    }

    let blame_ignore_revs = fs::read_to_string(root.join(".git-blame-ignore-revs"))
        .expect("read .git-blame-ignore-revs");
    let blame_lines: Vec<&str> = blame_ignore_revs.lines().collect();
    let mut ignored_rev_count = 0usize;
    for (line_idx, &line) in blame_lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        ignored_rev_count += 1;
        let line_no = line_idx + 1;
        assert!(
            line.len() == 40
                && line
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            ".git-blame-ignore-revs:{line_no}: `{line}` must be a full 40-character lowercase hex \
             commit SHA"
        );
        let verify = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{line}^{{commit}}"))
            .output()
            .expect("run git rev-parse");
        assert!(
            verify.status.success(),
            ".git-blame-ignore-revs:{line_no}: `{line}` does not resolve to a commit with \
             `git rev-parse --verify`"
        );
        let subject = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["log", "-1", "--format=%s", line, "--"])
            .output()
            .expect("run git log");
        assert!(
            subject.status.success(),
            ".git-blame-ignore-revs:{line_no}: `git log -1 --format=%s {line}` failed"
        );
        let expected_comment = format!("# {}", String::from_utf8_lossy(&subject.stdout).trim_end());
        let comment_above = line_idx.checked_sub(1).map(|idx| blame_lines[idx]);
        assert!(
            comment_above == Some(expected_comment.as_str()),
            ".git-blame-ignore-revs:{line_no}: the line above `{line}` must be its commit subject \
             comment `{expected_comment}`, found {comment_above:?}"
        );
    }
    assert!(
        ignored_rev_count > 0,
        ".git-blame-ignore-revs must list at least one format-only commit SHA"
    );

    // Assembled with `concat!` so this file does not match its own needles.
    let legacy_expr_fragment = concat!("expr", "_2021");
    let raw_gen_identifier = concat!("r#", "gen");
    let member_dirs: BTreeSet<&Path> = member_manifests
        .iter()
        .map(|manifest| manifest.parent().expect("member manifest directory"))
        .collect();
    let mut member_files = Vec::new();
    for member_dir in member_dirs {
        collect_files(member_dir, &mut member_files);
    }
    // A member nested inside another member's directory would otherwise be scanned twice.
    member_files.sort();
    member_files.dedup();
    let mut violations = Vec::new();
    for file in member_files {
        if file.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let rel = file.strip_prefix(&root).unwrap_or(&file).display();
        let code = fs::read_to_string(&file)
            .expect("read rust source")
            .lines()
            .map(|line| line.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        let line_no = |pos: usize| code[..pos].matches('\n').count() + 1;
        for pos in token_offsets(&code, legacy_expr_fragment) {
            violations.push(format!(
                "{rel}:{}: `{legacy_expr_fragment}` fragment specifier; use plain `expr`",
                line_no(pos)
            ));
        }
        for pos in token_offsets(&code, raw_gen_identifier) {
            if !names_upstream_cert_gen_module(&code, pos) {
                violations.push(format!(
                    "{rel}:{}: `{raw_gen_identifier}` outside upstream's \
                     `cert::{raw_gen_identifier}` import path",
                    line_no(pos)
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Edition 2024 hygiene violated (CODING_STANDARDS.md Section 6):\n{}",
        violations.join("\n")
    );
}

/// Synthetic `cargo metadata --format-version 1` JSON with a `resolve` graph: every name in
/// `members` or `edges` is a package at `/synthetic/<name>/Cargo.toml`, and each `(from, to)` edge
/// is a direct dependency.
fn synthetic_cargo_metadata(members: &[&str], edges: &[(&str, &str)]) -> serde_json::Value {
    let id = |name: &str| format!("path+file:///synthetic/{name}#0.1.0");
    let names: BTreeSet<&str> = members
        .iter()
        .copied()
        .chain(edges.iter().flat_map(|&(from, to)| [from, to]))
        .collect();
    let packages: Vec<serde_json::Value> = names
        .iter()
        .map(|name| {
            serde_json::json!({
                "id": id(name),
                "name": name,
                "manifest_path": format!("/synthetic/{name}/Cargo.toml"),
            })
        })
        .collect();
    let nodes: Vec<serde_json::Value> = names
        .iter()
        .map(|name| {
            let deps: Vec<serde_json::Value> = edges
                .iter()
                .filter(|(from, _)| from == name)
                .map(|(_, to)| serde_json::json!({ "name": to.replace('-', "_"), "pkg": id(to) }))
                .collect();
            serde_json::json!({ "id": id(name), "deps": deps })
        })
        .collect();
    serde_json::json!({
        "packages": packages,
        "workspace_members": members.iter().map(|member| id(member)).collect::<Vec<_>>(),
        "resolve": { "nodes": nodes },
    })
}

#[test]
fn toolchain_guardrail_resolves_upstream_manifest_from_cargo_metadata_resolve_graph() {
    // Two members inheriting the single `[workspace.dependencies]` entry share one upstream package.
    let metadata = synthetic_cargo_metadata(
        &[
            "rs-matter-ws-client",
            "rs-matter-ws-controller",
            "matter-rs-server",
        ],
        &[
            ("rs-matter-ws-client", "serde_json"),
            ("rs-matter-ws-controller", "rs-matter-ws-client"),
            ("rs-matter-ws-controller", "rs-matter-controller"),
            ("matter-rs-server", "rs-matter-controller"),
            ("matter-rs-server", "rs-matter-ws-controller"),
        ],
    );
    assert_eq!(
        upstream_controller_manifests(&metadata),
        Ok(BTreeMap::from([(
            PathBuf::from("/synthetic/rs-matter-controller/Cargo.toml"),
            BTreeSet::from([
                "matter-rs-server".to_string(),
                "rs-matter-ws-controller".to_string(),
            ]),
        )]))
    );
}

#[test]
fn bite_toolchain_guardrail_fails_loudly_when_no_member_depends_on_upstream() {
    // Upstream reached only transitively is not the path dependency the lockstep pins.
    let metadata = synthetic_cargo_metadata(
        &["rs-matter-ws-client", "matter-rs-server"],
        &[
            ("matter-rs-server", "rs-matter-ws-client"),
            ("matter-rs-server", "other-crate"),
            ("other-crate", "rs-matter-controller"),
        ],
    );
    let err = upstream_controller_manifests(&metadata)
        .expect_err("a workspace without a direct upstream dependency must not pass");
    for part in [
        "no workspace member depends on `rs-matter-controller`",
        "lockstep cannot be verified",
        "`[workspace.dependencies]`",
    ] {
        assert!(err.contains(part), "missing `{part}` in: {err}");
    }
}

#[test]
fn bite_toolchain_guardrail_fails_loudly_without_resolve_graph() {
    let mut metadata = synthetic_cargo_metadata(
        &["matter-rs-server"],
        &[("matter-rs-server", "rs-matter-controller")],
    );
    // `cargo metadata --no-deps` reports `"resolve": null`.
    metadata["resolve"] = serde_json::Value::Null;
    let err = upstream_controller_manifests(&metadata)
        .expect_err("metadata without a resolve graph must not pass");
    for part in [
        "`resolve.nodes`",
        "`--no-deps`",
        "`rs-matter-controller` manifest",
    ] {
        assert!(err.contains(part), "missing `{part}` in: {err}");
    }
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
            if !label.contains(']')
                && let Some(close_pos) = after.find(')')
            {
                targets.push(&after[..close_pos]);
                rest = &after[close_pos + 1..];
                continue;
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

    // Keep index.md compact: one-line page summaries, with dated history in ingest-log.md
    for (line_idx, line) in index_content.lines().enumerate() {
        let line_chars = line.chars().count();
        assert!(
            line_chars <= 300,
            "index.md:{}: line is {line_chars} characters long (max 300); keep each page entry a \
             one-line summary and append dated history to ingest-log.md instead",
            line_idx + 1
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
}

/// The Markdown files that the repository-wide link check reads, picked from `relative_files`
/// (repository-relative paths): every `.md` file at any depth except those under a `target/` or
/// `.git/` directory, the directories `collect_files` skips. Sorted, so reports are stable.
fn markdown_files_to_link_check(relative_files: &[PathBuf]) -> Vec<PathBuf> {
    use std::path::Component;

    let mut markdown_files: Vec<PathBuf> = relative_files
        .iter()
        .filter(|file| file.extension().is_some_and(|extension| extension == "md"))
        .filter(|file| {
            !file.components().any(|component| {
                matches!(component, Component::Normal(name) if name == "target" || name == ".git")
            })
        })
        .cloned()
        .collect();
    markdown_files.sort();
    markdown_files
}

/// `path` with `.` segments dropped and each `..` segment cancelling the segment before it,
/// resolved without the file system, the way a Markdown renderer resolves a relative link. A `..`
/// that climbs above the start of `path` is kept.
fn normalize_lexically(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) =>
            {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
}

/// Checks every Markdown link target in `content`, the text of the repository-relative Markdown
/// file `md_file`, and returns one violation naming the file and line for each empty target and
/// each relative target whose path part `target_exists` rejects. A relative target resolves
/// against the directory of `md_file`, and `target_exists` receives it lexically normalized and
/// repository-relative. Targets containing `://`, `mailto:` targets, and `#anchor`-only targets
/// are not checked.
fn markdown_link_violations(
    md_file: &Path,
    content: &str,
    target_exists: impl Fn(&Path) -> bool,
) -> Vec<String> {
    let md_dir = md_file.parent().unwrap_or(Path::new(""));
    let mut violations = Vec::new();
    for (line_idx, line) in content.lines().enumerate() {
        let location = format!("{}:{}", md_file.display(), line_idx + 1);
        for target in extract_markdown_link_targets(line) {
            if target.trim().is_empty() {
                violations.push(format!("{location}: empty markdown link target"));
                continue;
            }
            if target.contains("://") || target.starts_with("mailto:") {
                continue;
            }
            let path_part = target.split('#').next().unwrap_or("");
            if path_part.is_empty() {
                continue;
            }
            let resolved = normalize_lexically(&md_dir.join(path_part));
            if !target_exists(&resolved) {
                violations.push(format!(
                    "{location}: broken relative markdown link target `{target}`: no file or \
                     directory at `{}`",
                    resolved.display()
                ));
            }
        }
    }
    violations
}

#[test]
fn schedule_1_markdown_relative_links_resolve_across_repository() {
    let root = repo_root();
    let mut files = Vec::new();
    collect_files(&root, &mut files);
    let relative_files: Vec<PathBuf> = files
        .iter()
        .map(|file| {
            file.strip_prefix(&root)
                .expect("collect_files returns paths under the repository root")
                .to_path_buf()
        })
        .collect();
    let markdown_files = markdown_files_to_link_check(&relative_files);

    // Not a scan list: the discovered files must include these, so a broken walk cannot pass.
    for required_document in ["AGENTS.md", "CODING_STANDARDS.md", "GLOSSARY.md"] {
        assert!(
            markdown_files.contains(&PathBuf::from(required_document)),
            "required root document `{required_document}` must exist"
        );
    }

    let mut violations = Vec::new();
    for md_file in &markdown_files {
        let content = fs::read_to_string(root.join(md_file))
            .unwrap_or_else(|err| panic!("read `{}`: {err}", md_file.display()));
        violations.extend(markdown_link_violations(md_file, &content, |target| {
            let resolved = root.join(target);
            resolved.is_file() || resolved.is_dir()
        }));
    }
    assert!(
        violations.is_empty(),
        "Schedule 1 link check failed: every relative Markdown link in the {} `*.md` files \
         outside `target/` and `.git/` must resolve, against its file's directory, to an existing \
         file or directory. Fix or remove each target:\n{}",
        markdown_files.len(),
        violations.join("\n")
    );
}

#[test]
fn bite_markdown_link_check_rejects_empty_and_broken_relative_targets() {
    let md_file = Path::new(".scratch/demo/issues/01-demo.md");
    let content = [
        "# Demo",
        "",
        "Read [the spec](../spec.md), then [nothing]().",
        "A [blank]( ) target.",
        "See [a page](missing.md#usage) and [a directory](../../absent/).",
    ]
    .join("\n");
    let existing = BTreeSet::from([PathBuf::from(".scratch/demo/spec.md")]);

    let violations =
        markdown_link_violations(md_file, &content, |target| existing.contains(target));

    assert_eq!(
        violations,
        [
            ".scratch/demo/issues/01-demo.md:3: empty markdown link target",
            ".scratch/demo/issues/01-demo.md:4: empty markdown link target",
            ".scratch/demo/issues/01-demo.md:5: broken relative markdown link target \
             `missing.md#usage`: no file or directory at `.scratch/demo/issues/missing.md`",
            ".scratch/demo/issues/01-demo.md:5: broken relative markdown link target \
             `../../absent/`: no file or directory at `.scratch/absent`",
        ]
    );
}

#[test]
fn bite_markdown_link_check_accepts_existing_targets_urls_mailto_and_anchor_only_links() {
    let md_file = Path::new(".scratch/demo/issues/02-demo.md");
    let content = [
        "Follow [Parallel Work](../../../docs/agents/parallel-work.md#rules) and [the spec](../spec.md).",
        "Notes sit in [research](../research/) beside [CLAUDE.md](./../../../CLAUDE.md).",
        "See [rs-matter](https://github.com/project-chip/rs-matter) or [mail](mailto:dev@example.com),",
        "then jump to [Comments](#comments).",
    ]
    .join("\n");
    let existing = BTreeSet::from([
        PathBuf::from("docs/agents/parallel-work.md"),
        PathBuf::from(".scratch/demo/spec.md"),
        PathBuf::from(".scratch/demo/research"),
        PathBuf::from("CLAUDE.md"),
    ]);
    let checked = std::cell::RefCell::new(BTreeSet::new());

    let violations = markdown_link_violations(md_file, &content, |target| {
        checked.borrow_mut().insert(target.to_path_buf());
        existing.contains(target)
    });

    assert!(violations.is_empty(), "{violations:#?}");
    // Only the relative targets reach the existence check, each normalized repository-relative.
    assert_eq!(checked.into_inner(), existing);
}

#[test]
fn bite_markdown_discovery_keeps_markdown_at_any_depth_and_drops_target_and_git() {
    let files = [
        "CLAUDE.md",
        "Cargo.toml",
        "docs/targets.md",
        "docs/adr/0001-demo.md",
        ".scratch/demo/research/deep/notes.md",
        "fixtures/compat/ota/README.md",
        "fixtures/compat/ota/SHA256SUMS",
        "crates/demo/src/lib.rs",
        "crates/demo/README.md.orig",
        "target/doc/README.md",
        "target/agent-17/debug/build/demo/out/notes.md",
        "crates/demo/target/notes.md",
        ".git/description.md",
        ".git/modules/upstream/README.md",
    ]
    .map(PathBuf::from);

    assert_eq!(
        markdown_files_to_link_check(&files),
        [
            ".scratch/demo/research/deep/notes.md",
            "CLAUDE.md",
            "docs/adr/0001-demo.md",
            "docs/targets.md",
            "fixtures/compat/ota/README.md",
        ]
        .map(PathBuf::from)
    );
}

const AGENTS_MD_PATH: &str = "AGENTS.md";
const SCHEDULES_MD_PATH: &str = ".scratch/wiki/schedules.md";

/// A schedule as `AGENTS.md` or `.scratch/wiki/schedules.md` names it: the 1-based line, the
/// number after `Schedule`, and the name.
struct ScheduleEntry<'a> {
    line: usize,
    number: usize,
    name: &'a str,
}

/// `text` as a number if it is one or more ASCII digits, without a sign or spaces.
fn parse_decimal(text: &str) -> Option<usize> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

/// Splits the Chief-of-Staff Schedules item `<ordinal>. **Schedule <number> (<name>)**: ...` into
/// its ordinal, schedule number, and non-empty name.
fn parse_schedule_list_item(item: &str) -> Option<(usize, usize, &str)> {
    let (ordinal, rest) = item.split_once(". **Schedule ")?;
    let (number, rest) = rest.split_once(" (")?;
    let (name, _) = rest.split_once(")**")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some((parse_decimal(ordinal)?, parse_decimal(number)?, name))
}

/// Splits the schedule heading `<section>. Schedule <number>: <name>` (the text after `## `) into
/// its section number, schedule number, and non-empty name.
fn parse_schedule_heading(heading: &str) -> Option<(usize, usize, &str)> {
    let (section, rest) = heading.split_once(". Schedule ")?;
    let (number, name) = rest.split_once(": ")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some((parse_decimal(section)?, parse_decimal(number)?, name))
}

/// The schedules that the `- **Chief-of-Staff Schedules` bullet of `agents_md` (the text of
/// `AGENTS.md`) lists: every line indented deeper than the bullet, up to the next non-blank line
/// that is not, whose text starts with a list ordinal `<k>. `. Pushes a violation for a missing or
/// empty list and for each item `<k>` that does not read `<k>. **Schedule <k> (<name>)**`, and
/// leaves malformed items out of the result.
fn schedule_list_items<'a>(
    agents_md: &'a str,
    violations: &mut Vec<String>,
) -> Vec<ScheduleEntry<'a>> {
    let indentation = |line: &str| line.len() - line.trim_start().len();
    let mut lines = agents_md.lines().enumerate();
    let Some((bullet_index, bullet)) = lines.by_ref().find(|(_, line)| {
        line.trim_start()
            .starts_with("- **Chief-of-Staff Schedules")
    }) else {
        violations.push(format!(
            "{AGENTS_MD_PATH}: no `- **Chief-of-Staff Schedules` list to compare with the \
             schedule headings of {SCHEDULES_MD_PATH}"
        ));
        return Vec::new();
    };

    let mut items = Vec::new();
    let mut position = 0;
    for (index, line) in lines {
        if line.trim().is_empty() {
            continue;
        }
        if indentation(line) <= indentation(bullet) {
            break;
        }
        let item = line.trim();
        if !item
            .split_once(". ")
            .is_some_and(|(ordinal, _)| parse_decimal(ordinal).is_some())
        {
            continue;
        }
        position += 1;
        let location = format!("{AGENTS_MD_PATH}:{}", index + 1);
        match parse_schedule_list_item(item) {
            Some((ordinal, number, name)) => {
                if ordinal != position || number != position {
                    violations.push(format!(
                        "{location}: item {position} of the Chief-of-Staff Schedules list reads \
                         `{ordinal}. **Schedule {number} ({name})**`, not \
                         `{position}. **Schedule {position} ({name})**`"
                    ));
                }
                items.push(ScheduleEntry {
                    line: index + 1,
                    number,
                    name,
                });
            }
            None => violations.push(format!(
                "{location}: item {position} of the Chief-of-Staff Schedules list does not read \
                 `{position}. **Schedule {position} (<name>)**`"
            )),
        }
    }
    if position == 0 {
        violations.push(format!(
            "{AGENTS_MD_PATH}:{}: the Chief-of-Staff Schedules list has no \
             `<k>. **Schedule <k> (<name>)**` items",
            bullet_index + 1
        ));
    }
    items
}

/// The schedules that the `## ` headings of `schedules_md` (the text of
/// `.scratch/wiki/schedules.md`) define: every `## ` heading that starts with a number, or with
/// `Schedule ` and a number; other sections are not schedules. Pushes a violation when there is
/// none and for each heading `<k>` that does not read `## <k>. Schedule <k>: <name>`, and leaves
/// malformed headings out of the result.
fn schedule_headings<'a>(
    schedules_md: &'a str,
    violations: &mut Vec<String>,
) -> Vec<ScheduleEntry<'a>> {
    let mut headings = Vec::new();
    let mut position = 0;
    for (index, line) in schedules_md.lines().enumerate() {
        let Some(heading) = line.strip_prefix("## ") else {
            continue;
        };
        if !starts_with_digit(heading)
            && !heading
                .strip_prefix("Schedule ")
                .is_some_and(starts_with_digit)
        {
            continue;
        }
        position += 1;
        let location = format!("{SCHEDULES_MD_PATH}:{}", index + 1);
        match parse_schedule_heading(heading) {
            Some((section, number, name)) => {
                if section != position || number != position {
                    violations.push(format!(
                        "{location}: schedule heading {position} reads \
                         `## {section}. Schedule {number}: {name}`, not \
                         `## {position}. Schedule {position}: {name}`"
                    ));
                }
                headings.push(ScheduleEntry {
                    line: index + 1,
                    number,
                    name,
                });
            }
            None => violations.push(format!(
                "{location}: schedule heading {position} does not read \
                 `## {position}. Schedule {position}: <name>`"
            )),
        }
    }
    if position == 0 {
        violations.push(format!(
            "{SCHEDULES_MD_PATH}: no `## <k>. Schedule <k>: <name>` headings to compare with the \
             Chief-of-Staff Schedules list of {AGENTS_MD_PATH}"
        ));
    }
    headings
}

/// Checks that the Chief-of-Staff Schedules list in `agents_md` (the text of `AGENTS.md`) and the
/// schedule headings in `schedules_md` (the text of `.scratch/wiki/schedules.md`) name the same
/// schedules, by number and exact name. Item `<k>` must read `<k>. **Schedule <k> (<name>)**` and
/// heading `<k>` must read `## <k>. Schedule <k>: <name>`. Returns one violation, naming the file
/// and line, the schedule number, and the names, for each malformed or misnumbered item or
/// heading, each schedule that only one file names, and each schedule that the files name
/// differently. A missing or empty list and a page without schedule headings are violations too,
/// so the check cannot pass vacuously.
fn schedule_list_violations(agents_md: &str, schedules_md: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let items = schedule_list_items(agents_md, &mut violations);
    let headings = schedule_headings(schedules_md, &mut violations);
    if items.is_empty() || headings.is_empty() {
        // Nothing to compare: the side without schedules is already reported.
        return violations;
    }

    // A repeated number is already reported as misnumbered, so it keeps its first entry here.
    let mut items_by_number = BTreeMap::new();
    for item in &items {
        items_by_number.entry(item.number).or_insert(item);
    }
    let mut headings_by_number = BTreeMap::new();
    for heading in &headings {
        headings_by_number.entry(heading.number).or_insert(heading);
    }
    let numbers: BTreeSet<usize> = items_by_number
        .keys()
        .chain(headings_by_number.keys())
        .copied()
        .collect();
    for number in numbers {
        match (
            items_by_number.get(&number),
            headings_by_number.get(&number),
        ) {
            (Some(item), None) => violations.push(format!(
                "{AGENTS_MD_PATH}:{}: Schedule {number} ({}) has no heading \
                 `## {number}. Schedule {number}: {}` in {SCHEDULES_MD_PATH}",
                item.line, item.name, item.name
            )),
            (None, Some(heading)) => violations.push(format!(
                "{SCHEDULES_MD_PATH}:{}: Schedule {number} ({}) has no item \
                 `{number}. **Schedule {number} ({})**` in the Chief-of-Staff Schedules list of \
                 {AGENTS_MD_PATH}",
                heading.line, heading.name, heading.name
            )),
            (Some(item), Some(heading)) if item.name != heading.name => {
                violations.push(format!(
                    "{AGENTS_MD_PATH}:{}: Schedule {number} is named `{}`, but \
                     {SCHEDULES_MD_PATH}:{} names it `{}`",
                    item.line, item.name, heading.line, heading.name
                ));
            }
            _ => {}
        }
    }
    violations
}

#[test]
fn schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings() {
    let root = repo_root();
    let read = |relative_path: &str| {
        fs::read_to_string(root.join(relative_path))
            .unwrap_or_else(|err| panic!("read `{relative_path}`: {err}"))
    };
    let violations = schedule_list_violations(&read(AGENTS_MD_PATH), &read(SCHEDULES_MD_PATH));
    assert!(
        violations.is_empty(),
        "Schedule 1 schedules list check failed: item <k> of the Chief-of-Staff Schedules list in \
         {AGENTS_MD_PATH} must read `<k>. **Schedule <k> (<name>)**` and name the same schedule as \
         the heading `## <k>. Schedule <k>: <name>` of {SCHEDULES_MD_PATH}. Fix each:\n{}",
        violations.join("\n")
    );
}

#[test]
fn bite_schedule_list_check_rejects_renamed_and_one_sided_schedules() {
    let agents_md = [
        "# Agent Guide",
        "",
        "- **Chief-of-Staff Schedules (`.scratch/wiki/schedules.md`)**:",
        "  1. **Schedule 1 (Wiki Lint & Link Check)**: Verify links.",
        "  2. **Schedule 2 (Wire Contract Audit)**: Verify the wire.",
        "  3. **Schedule 3 (Upstream Drift Watch)**: Record upstream commits.",
    ];
    let schedules_md = [
        "# Chief-of-Staff Schedules",
        "",
        "## 1. Schedule 1: Wiki Lint & Link Check",
        "",
        "## 2. Schedule 2: WebSocket Wire Contract Audit",
        "",
        "## 3. Schedule 3: Upstream Drift Watch",
    ];
    // Names compare exactly: a name that is part of the other is still a rename.
    let renamed = "AGENTS.md:5: Schedule 2 is named `Wire Contract Audit`, but \
                   .scratch/wiki/schedules.md:5 names it `WebSocket Wire Contract Audit`";

    // The list names Schedule 3, which the page does not define.
    assert_eq!(
        schedule_list_violations(&agents_md.join("\n"), &schedules_md[..5].join("\n")),
        [
            renamed,
            "AGENTS.md:6: Schedule 3 (Upstream Drift Watch) has no heading \
             `## 3. Schedule 3: Upstream Drift Watch` in .scratch/wiki/schedules.md",
        ]
    );
    // The page defines Schedule 3, which the list leaves out.
    assert_eq!(
        schedule_list_violations(&agents_md[..5].join("\n"), &schedules_md.join("\n")),
        [
            renamed,
            ".scratch/wiki/schedules.md:7: Schedule 3 (Upstream Drift Watch) has no item \
             `3. **Schedule 3 (Upstream Drift Watch)**` in the Chief-of-Staff Schedules list of \
             AGENTS.md",
        ]
    );
}

#[test]
fn bite_schedule_list_check_rejects_misnumbered_and_malformed_items_and_headings() {
    let agents_md = [
        "- **Chief-of-Staff Schedules (`.scratch/wiki/schedules.md`)**:",
        "  1. **Schedule 1 (Wiki Lint & Link Check)**: Verify links.",
        "  3. **Schedule 2 (Wire Contract Audit)**: A wrong ordinal.",
        "  3. **Schedule 4 (Migration Audit)**: A wrong schedule number.",
        "  4. Schedule 4 (Boundary Verification): Not bold.",
        "  5. **Schedule 5 ( )**: No name.",
        "  6. **Schedule +6 (Signed Number)**: A signed number.",
    ]
    .join("\n");
    let schedules_md = [
        "# Chief-of-Staff Schedules",
        "## 1. Schedule 1: Wiki Lint & Link Check",
        "## 3. Schedule 2: Wire Contract Audit", // a wrong section number
        "## 3. Schedule 4: Migration Audit",     // a wrong schedule number
        "## 4 Schedule 4: Boundary Verification", // no `. ` after the section number
        "## 5. Schedule 5: ",                    // no name
        "## 6. Schedule +6: Signed Number",      // a signed number
        "## Schedule 7: Toolchain Drift Audit",  // no section number
    ]
    .join("\n");

    // Schedules 1, 2, and 4 match by number and name, so only numbering and shape are reported.
    assert_eq!(
        schedule_list_violations(&agents_md, &schedules_md),
        [
            "AGENTS.md:3: item 2 of the Chief-of-Staff Schedules list reads \
             `3. **Schedule 2 (Wire Contract Audit)**`, not \
             `2. **Schedule 2 (Wire Contract Audit)**`",
            "AGENTS.md:4: item 3 of the Chief-of-Staff Schedules list reads \
             `3. **Schedule 4 (Migration Audit)**`, not `3. **Schedule 3 (Migration Audit)**`",
            "AGENTS.md:5: item 4 of the Chief-of-Staff Schedules list does not read \
             `4. **Schedule 4 (<name>)**`",
            "AGENTS.md:6: item 5 of the Chief-of-Staff Schedules list does not read \
             `5. **Schedule 5 (<name>)**`",
            "AGENTS.md:7: item 6 of the Chief-of-Staff Schedules list does not read \
             `6. **Schedule 6 (<name>)**`",
            ".scratch/wiki/schedules.md:3: schedule heading 2 reads \
             `## 3. Schedule 2: Wire Contract Audit`, not `## 2. Schedule 2: Wire Contract Audit`",
            ".scratch/wiki/schedules.md:4: schedule heading 3 reads \
             `## 3. Schedule 4: Migration Audit`, not `## 3. Schedule 3: Migration Audit`",
            ".scratch/wiki/schedules.md:5: schedule heading 4 does not read \
             `## 4. Schedule 4: <name>`",
            ".scratch/wiki/schedules.md:6: schedule heading 5 does not read \
             `## 5. Schedule 5: <name>`",
            ".scratch/wiki/schedules.md:7: schedule heading 6 does not read \
             `## 6. Schedule 6: <name>`",
            ".scratch/wiki/schedules.md:8: schedule heading 7 does not read \
             `## 7. Schedule 7: <name>`",
        ]
    );
}

#[test]
fn bite_schedule_list_check_fails_loudly_without_list_or_headings() {
    let agents_md = [
        "- **Chief-of-Staff Schedules (`.scratch/wiki/schedules.md`)**:",
        "  1. **Schedule 1 (Wiki Lint & Link Check)**: Verify links.",
    ]
    .join("\n");
    let schedules_md = [
        "# Chief-of-Staff Schedules",
        "",
        "## 1. Schedule 1: Wiki Lint & Link Check",
    ]
    .join("\n");
    let violations = schedule_list_violations(&agents_md, &schedules_md);
    assert!(violations.is_empty(), "{violations:#?}");

    let no_list = "AGENTS.md: no `- **Chief-of-Staff Schedules` list to compare with the schedule \
                   headings of .scratch/wiki/schedules.md";
    let no_headings = ".scratch/wiki/schedules.md: no `## <k>. Schedule <k>: <name>` headings to \
                       compare with the Chief-of-Staff Schedules list of AGENTS.md";

    // Without the bullet, an ordered list elsewhere in the guide is not the schedules list.
    let without_list = [
        "# Agent Guide",
        "",
        "## Workflow",
        "",
        "1. **Schedule 1 (Wiki Lint & Link Check)**: Read the map.",
    ]
    .join("\n");
    assert_eq!(
        schedule_list_violations(&without_list, &schedules_md),
        [no_list]
    );

    // The bullet holds no ordered item, and its list ends at the next top-level bullet.
    let empty_list = [
        "- **Chief-of-Staff Schedules (`.scratch/wiki/schedules.md`)**:",
        "  - **Schedule 1 (Wiki Lint & Link Check)**: a nested bullet, not an item.",
        "- **Workflow**:",
        "  1. **Schedule 1 (Wiki Lint & Link Check)**: Read the map.",
    ]
    .join("\n");
    let no_items = "AGENTS.md:1: the Chief-of-Staff Schedules list has no \
                    `<k>. **Schedule <k> (<name>)**` items";
    assert_eq!(
        schedule_list_violations(&empty_list, &schedules_md),
        [no_items]
    );

    // Neither a section without a number nor a deeper heading is a schedule heading.
    let without_headings = [
        "# Chief-of-Staff Schedules",
        "",
        "## Run Log",
        "",
        "### 1. Schedule 1: Wiki Lint & Link Check",
    ]
    .join("\n");
    assert_eq!(
        schedule_list_violations(&agents_md, &without_headings),
        [no_headings]
    );

    assert_eq!(schedule_list_violations("", ""), [no_list, no_headings]);
}

#[test]
fn bite_schedule_list_check_accepts_matching_list_and_headings() {
    let agents_md = [
        "# Agent Guide",
        "",
        "- **Vocabulary (`GLOSSARY.md`)**: Read before naming anything.",
        "- **Chief-of-Staff Schedules (`.scratch/wiki/schedules.md`)**:",
        "  1. **Schedule 1 (Wiki Lint & Link Check)**: Verify relative links,",
        "     dates, and commit citations.",
        "",
        "  2. **Schedule 2 (Wire Contract, Codec (TLV) & Backpressure Audit)**: Verify the wire.",
        "     - Check every `APICommands` entry. Report each gap.",
        "  3. **Schedule 3 (Upstream Drift and Coordination Watch)**: Record upstream commits.",
        "- **Parallel Work (`docs/agents/parallel-work.md`)**: Read before a wave.",
        "  1. **Schedule 9 (Not a Schedule)**: an item of the next bullet.",
        "",
        "## Workflow",
        "",
        "1. Read `.scratch/wiki/schedules.md` (Schedules 1-3).",
    ]
    .join("\n");
    let schedules_md = [
        "# Chief-of-Staff Schedules",
        "",
        "On 2026-11-10, three schedules were established.",
        "",
        "## 1. Schedule 1: Wiki Lint & Link Check",
        "",
        "- **Cadence**: weekly.",
        "",
        "### 1.1 Scope",
        "",
        "## 2. Schedule 2: Wire Contract, Codec (TLV) & Backpressure Audit",
        "",
        "## 3. Schedule 3: Upstream Drift and Coordination Watch",
        "",
        "## Run Log",
    ]
    .join("\n");

    let violations = schedule_list_violations(&agents_md, &schedules_md);
    assert!(violations.is_empty(), "{violations:#?}");

    // Each file yields exactly its three schedules, with full names; nothing else is read.
    let mut parse_violations = Vec::new();
    let items: Vec<(usize, usize, &str)> = schedule_list_items(&agents_md, &mut parse_violations)
        .iter()
        .map(|item| (item.line, item.number, item.name))
        .collect();
    let headings: Vec<(usize, usize, &str)> =
        schedule_headings(&schedules_md, &mut parse_violations)
            .iter()
            .map(|heading| (heading.line, heading.number, heading.name))
            .collect();
    assert!(parse_violations.is_empty(), "{parse_violations:#?}");
    assert_eq!(
        items,
        [
            (5, 1, "Wiki Lint & Link Check"),
            (8, 2, "Wire Contract, Codec (TLV) & Backpressure Audit"),
            (10, 3, "Upstream Drift and Coordination Watch"),
        ]
    );
    assert_eq!(
        headings,
        [
            (5, 1, "Wiki Lint & Link Check"),
            (11, 2, "Wire Contract, Codec (TLV) & Backpressure Audit"),
            (13, 3, "Upstream Drift and Coordination Watch"),
        ]
    );
}

// ============================================================================
// Floats in upstream `TlvValue` (ADR-0002 float amendment of 2026-11-10, ticket 29)
// ============================================================================

/// The one production source that may turn a float into its IEEE 754 bits or bits into a float.
/// Upstream `TlvValue` has no float variant, so this module alone decides how a float travels in
/// it: as the registry's typed bit pattern, or as the schema-less float marker.
const CODEC_FLOAT_MODULE: &str = "crates/rs-matter-ws-controller/src/codec/float.rs";

/// Tokens that convert a float to or from its bits.
const FLOAT_BIT_CONVERSIONS: [&str; 3] = [".to_bits()", "f32::from_bits", "f64::from_bits"];

/// Checks `sources`, each the repository-relative path of a production `.rs` file and its text,
/// and returns one violation naming the file, the line, the token, and [`CODEC_FLOAT_MODULE`] for
/// each float bit conversion outside that module. Lines that start with `//` are comments and are
/// skipped.
fn float_bit_pattern_violations(sources: &[(PathBuf, String)]) -> Vec<String> {
    let mut violations = Vec::new();
    for (path, text) in sources {
        if path == Path::new(CODEC_FLOAT_MODULE) {
            continue;
        }
        for (line_idx, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for token in FLOAT_BIT_CONVERSIONS {
                if line.contains(token) {
                    violations.push(format!(
                        "{}:{}: `{token}` converts a float to or from its bits outside \
                         `{CODEC_FLOAT_MODULE}`; carry floats in `TlvValue` only through \
                         `codec::float` (ADR-0002, 2026-11-10 float amendment)",
                        path.display(),
                        line_idx + 1
                    ));
                }
            }
        }
    }
    violations
}

#[test]
fn float_bit_patterns_only_in_codec_float_module() {
    use std::path::Component;

    let root = repo_root();
    let mut files = Vec::new();
    collect_files(&root.join("crates"), &mut files);
    files.sort();
    let mut sources = Vec::new();
    for file in files {
        let relative = file
            .strip_prefix(&root)
            .expect("file under the repository root")
            .to_path_buf();
        let in_src = relative
            .components()
            .any(|component| matches!(component, Component::Normal(name) if name == "src"));
        if in_src
            && relative
                .extension()
                .is_some_and(|extension| extension == "rs")
        {
            let text = fs::read_to_string(&file).expect("read production source");
            sources.push((relative, text));
        }
    }

    let violations = float_bit_pattern_violations(&sources);
    assert!(
        violations.is_empty(),
        "float bit conversions outside `{CODEC_FLOAT_MODULE}`:\n{}",
        violations.join("\n")
    );
    assert!(
        sources
            .iter()
            .any(|(path, _)| path == Path::new(CODEC_FLOAT_MODULE)),
        "`{CODEC_FLOAT_MODULE}` must exist: it is the only home of float bit conversions"
    );
}

#[test]
fn bite_float_bit_pattern_guardrail_names_file_line_token_and_codec_float_module() {
    let sources = vec![
        (
            PathBuf::from("crates/rs-matter-ws-controller/src/legacy.rs"),
            "fn bits(f: f64) -> u64 {\n    u64::from((f as f32).to_bits())\n}\n".to_string(),
        ),
        (
            PathBuf::from("crates/rs-matter-ws-controller/src/codec.rs"),
            "let single = f32::from_bits(bits);\nlet double = f64::from_bits(bits);\n".to_string(),
        ),
    ];
    let violations = float_bit_pattern_violations(&sources);
    assert_eq!(violations.len(), 3, "{violations:#?}");
    for (violation, location, token) in [
        (
            &violations[0],
            "crates/rs-matter-ws-controller/src/legacy.rs:2:",
            ".to_bits()",
        ),
        (
            &violations[1],
            "crates/rs-matter-ws-controller/src/codec.rs:1:",
            "f32::from_bits",
        ),
        (
            &violations[2],
            "crates/rs-matter-ws-controller/src/codec.rs:2:",
            "f64::from_bits",
        ),
    ] {
        assert!(violation.starts_with(location), "{violation}");
        assert!(violation.contains(&format!("`{token}`")), "{violation}");
        assert!(violation.contains(CODEC_FLOAT_MODULE), "{violation}");
    }
}

#[test]
fn bite_float_bit_pattern_guardrail_accepts_codec_float_module_and_comment_lines() {
    let sources = vec![
        (
            PathBuf::from(CODEC_FLOAT_MODULE),
            "fn bits(f: f64) -> u64 {\n    f.to_bits()\n}\nfn float(b: u64) -> f64 {\n    \
             f64::from_bits(b)\n}\n"
                .to_string(),
        ),
        (
            PathBuf::from("crates/rs-matter-ws-controller/src/legacy.rs"),
            "/// Never call `.to_bits()` here.\n    // f32::from_bits belongs to codec::float\n\
             fn unrelated() {}\n"
                .to_string(),
        ),
    ];
    assert_eq!(float_bit_pattern_violations(&sources), Vec::<String>::new());
}

// ============================================================================
// Shared test harnesses of the `matter-rs-server` and `rs-matter-ws-controller` suites
// (tickets 36 and 44)
// ============================================================================

/// The shared harness that the suites in `crates/matter-rs-server/tests/` include with
/// `mod support;` instead of re-implementing its helpers.
const MATTER_SERVER_TEST_SUPPORT: &str = "crates/matter-rs-server/tests/support/mod.rs";

/// The server-free harness that the suites in `crates/rs-matter-ws-controller/tests/` include with
/// `mod support;`. They cannot include [`MATTER_SERVER_TEST_SUPPORT`]: its crate depends on theirs.
const WS_CONTROLLER_TEST_SUPPORT: &str = "crates/rs-matter-ws-controller/tests/support/mod.rs";

/// A helper of a shared test harness that a suite must not re-implement, recognized by what an
/// item's code does, not by its name ([`reimplements`]). Each variant documents its rule. Test
/// functions are checked only for the socket file names of [`SupportHelper::UnixSocketDirectory`],
/// since a test may build inline what it tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SupportHelper {
    /// A `Drop` impl that removes a directory, the `test-scratch` directory, or a workspace root
    /// derived from `CARGO_MANIFEST_DIR`.
    ScratchDirLifecycle,
    /// A `read_dir` call and a `copy` call in one item.
    RecursiveCopy,
    /// The path of the golden set or the name of its seal key files or node file.
    GoldenStoragePreparation,
    /// `CliOptions` with the `--listen-address` `127.0.0.1` arguments.
    LocalOptions,
    /// A `new_with_valid_attestation` call, since `support::CommissionableDeviceBuilder` takes any
    /// change to the device or its Onboarding Payload.
    CommissionableDeviceSetup,
    /// An `impl` of `tracing`'s `Visit`, or of a `Layer` with an `on_event` method.
    LogCapture,
    /// An `ApiCommand::ReadAttribute` command.
    AttributeRead,
    /// Outside test functions, an `env::temp_dir(` call (as in `std::env::temp_dir()`) or a string
    /// literal that starts with `/tmp`; in any item, test functions included, a string literal
    /// ending in `.sock` passed to `.join(` (`.join("<name>.sock")`), a socket path whose length
    /// grows with the path it is joined onto and can exceed `SUN_LEN` (ticket 39).
    UnixSocketDirectory,
}

impl std::fmt::Display for SupportHelper {
    /// The helper's name in violation messages.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ScratchDirLifecycle => "scratch-dir lifecycle",
            Self::RecursiveCopy => "recursive copy",
            Self::GoldenStoragePreparation => "golden storage preparation",
            Self::LocalOptions => "local options",
            Self::CommissionableDeviceSetup => "commissionable-device setup",
            Self::LogCapture => "log capture",
            Self::AttributeRead => "attribute read",
            Self::UnixSocketDirectory => "Unix socket directory",
        })
    }
}

/// Each helper of [`MATTER_SERVER_TEST_SUPPORT`] that a suite must not re-implement, with the
/// `support` items that provide it.
const MATTER_SERVER_SUPPORT_HELPERS: [(SupportHelper, &str); 8] = [
    (
        SupportHelper::ScratchDirLifecycle,
        "`support::ScopedScratchDir` (`new` or `new_in`) and `support::workspace_root`, or \
         `support::ShortSocketDir` for Unix domain sockets",
    ),
    (
        SupportHelper::RecursiveCopy,
        "`support::copy_dir_recursive`",
    ),
    (
        SupportHelper::GoldenStoragePreparation,
        "`support::prepare_scratch_storage`, `support::edit_node_file`, and the `support` \
         constants",
    ),
    (
        SupportHelper::LocalOptions,
        "`support::local_options` or `support::local_options_with`",
    ),
    (
        SupportHelper::CommissionableDeviceSetup,
        "`support::add_commissionable_device` or `support::CommissionableDeviceBuilder`",
    ),
    (
        SupportHelper::LogCapture,
        "`support::EventCapture` and `support::CapturedEvent`",
    ),
    (
        SupportHelper::AttributeRead,
        "`support::read_attribute_value` or `support::served_value_mismatches`",
    ),
    (
        SupportHelper::UnixSocketDirectory,
        "`support::ShortSocketDir` (`new` and `socket_path`)",
    ),
];

/// Each helper of [`WS_CONTROLLER_TEST_SUPPORT`] that a suite must not re-implement, with the
/// `support` items that provide it. No suite of the crate binds a Unix domain socket, and its only
/// log capture (`ErrorEventRecorder` in `services_thread_testnodes_and_camera.rs`) stays in its
/// suite until a second suite needs one.
const WS_CONTROLLER_SUPPORT_HELPERS: [(SupportHelper, &str); 1] = [(
    SupportHelper::ScratchDirLifecycle,
    "`support::ScopedScratchDir` (`new` or `new_in`) and `support::workspace_root`",
)];

/// A crate whose suites share one harness: the repository-relative directory whose `.rs` files are
/// the suites, the harness that they include with `mod support;`, and the helpers of that harness
/// that a suite must not re-implement, each with the `support` items that provide it.
struct TestHarness {
    suites_dir: &'static str,
    support: &'static str,
    helpers: &'static [(SupportHelper, &'static str)],
}

impl TestHarness {
    /// The `support` items that this harness gives for `helper`. Panics when it provides no such
    /// helper.
    fn use_instead(&self, helper: SupportHelper) -> &'static str {
        self.helpers
            .iter()
            .find(|&&(provided, _)| provided == helper)
            .map(|&(_, use_instead)| use_instead)
            .unwrap_or_else(|| panic!("`{}` provides no {helper} helper", self.support))
    }
}

/// One entry per harness. [`support_helper_reimplementations`] checks a suite only for the helpers
/// of the entry whose `suites_dir` holds it.
const TEST_HARNESSES: [TestHarness; 2] = [
    TestHarness {
        suites_dir: "crates/matter-rs-server/tests",
        support: MATTER_SERVER_TEST_SUPPORT,
        helpers: &MATTER_SERVER_SUPPORT_HELPERS,
    },
    TestHarness {
        suites_dir: "crates/rs-matter-ws-controller/tests",
        support: WS_CONTROLLER_TEST_SUPPORT,
        helpers: &WS_CONTROLLER_SUPPORT_HELPERS,
    },
];

const MATTER_SERVER_HARNESS: &TestHarness = &TEST_HARNESSES[0];
const WS_CONTROLLER_HARNESS: &TestHarness = &TEST_HARNESSES[1];

/// Whether `file`, a repository-relative path, is a suite of `harness`: a `.rs` file directly in
/// its `suites_dir`, so neither the harness under `tests/support/` nor a file in any other
/// directory.
fn is_harness_suite(harness: &TestHarness, file: &Path) -> bool {
    file.parent() == Some(Path::new(harness.suites_dir))
        && file.extension().is_some_and(|extension| extension == "rs")
}

/// The suites of `harness` among `relative_files`, sorted.
fn harness_suites(harness: &TestHarness, relative_files: &[PathBuf]) -> Vec<PathBuf> {
    let mut suites: Vec<PathBuf> = relative_files
        .iter()
        .filter(|file| is_harness_suite(harness, file))
        .cloned()
        .collect();
    suites.sort();
    suites
}

/// A top-level item of a suite: its first line (1-based), its label (keyword and name), its code
/// with every `//` comment cut off, and whether it is a `#[test]` or `#[tokio::test]` function.
struct SuiteItem {
    line: usize,
    label: String,
    code: String,
    is_test: bool,
}

/// Splits rustfmt-formatted `text` into its top-level items. An item starts at a column-0 line
/// that declares a `fn`, `impl`, `struct`, `enum`, `trait`, `type`, `static`, `const`, or `mod`,
/// and ends on that line when it ends with `;`, at the next line ending with `;` when the
/// declaration ends with `=`, and otherwise at the next column-0 line that closes it (`}`, `};`,
/// `);`, `});`, or `];`). The attributes directly above an item decide whether it is a test.
fn suite_items(text: &str) -> Vec<SuiteItem> {
    const ITEM_KEYWORDS: [&str; 11] = [
        "fn ",
        "async fn ",
        "impl ",
        "impl<",
        "struct ",
        "enum ",
        "trait ",
        "type ",
        "static ",
        "const ",
        "mod ",
    ];
    let lines: Vec<&str> = text.lines().collect();
    let mut items = Vec::new();
    let mut is_test = false;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if line.starts_with("#[") || line.starts_with("#![") {
            is_test |= line.starts_with("#[test]") || line.starts_with("#[tokio::test");
            while !lines[index].trim_end().ends_with(']') && index + 1 < lines.len() {
                index += 1;
            }
            index += 1;
            continue;
        }
        if line.trim().is_empty() || line.starts_with("//") {
            index += 1;
            continue;
        }
        let declaration = line
            .strip_prefix("pub(crate) ")
            .or_else(|| line.strip_prefix("pub "))
            .unwrap_or(line);
        if !ITEM_KEYWORDS
            .iter()
            .any(|keyword| declaration.starts_with(keyword))
        {
            is_test = false;
            index += 1;
            continue;
        }
        let start = index;
        let first = line.trim_end();
        let end = if first.ends_with(';') {
            start
        } else if first.ends_with('=') {
            (start + 1..lines.len())
                .find(|&next| lines[next].trim_end().ends_with(';'))
                .unwrap_or(lines.len() - 1)
        } else {
            (start + 1..lines.len())
                .find(|&next| {
                    let closing = lines[next].trim_end();
                    closing.starts_with(['}', ')', ']'])
                        && (closing.ends_with('}') || closing.ends_with(';'))
                })
                .unwrap_or(lines.len() - 1)
        };
        let label_end = if declaration.starts_with("impl") {
            first.find('{')
        } else {
            first.find(['(', '{', ':', '=', '<', ';'])
        };
        let code: Vec<&str> = lines[start..=end]
            .iter()
            .map(|code_line| code_line.split("//").next().unwrap_or_default())
            .collect();
        items.push(SuiteItem {
            line: start + 1,
            label: first[..label_end.unwrap_or(first.len())].trim().to_string(),
            code: code.join("\n"),
            is_test,
        });
        is_test = false;
        index = end + 1;
    }
    items
}

/// Whether `code` calls `name`: `name(` not preceded by an identifier character.
fn calls(code: &str, name: &str) -> bool {
    code.match_indices(&format!("{name}("))
        .any(|(position, _)| {
            !code[..position]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
}

/// Whether `item`, a top-level item of a suite, re-implements `helper` by the rule that the variant
/// documents. The match has no catch-all arm, so a new helper does not compile without its rule.
fn reimplements(helper: SupportHelper, item: &SuiteItem) -> bool {
    let code = item.code.as_str();
    let outside_tests = !item.is_test;
    match helper {
        SupportHelper::ScratchDirLifecycle => {
            outside_tests
                && ((item.label.starts_with("impl Drop for") && code.contains("remove_dir_all"))
                    || code.contains("\"test-scratch\"")
                    || code.contains("/test-scratch")
                    || code.contains("CARGO_MANIFEST_DIR"))
        }
        SupportHelper::RecursiveCopy => {
            outside_tests && calls(code, "read_dir") && calls(code, "copy")
        }
        SupportHelper::GoldenStoragePreparation => {
            outside_tests
                && [
                    "\"golden-storage\"",
                    "compat/golden-storage",
                    "seal-master.key.bin",
                    "seal-master.key.hex",
                    "4558762474457838398",
                ]
                .iter()
                .any(|marker| code.contains(marker))
        }
        SupportHelper::LocalOptions => {
            outside_tests
                && code.contains("CliOptions")
                && code.contains("\"--listen-address\"")
                && code.contains("\"127.0.0.1\"")
        }
        SupportHelper::CommissionableDeviceSetup => {
            outside_tests && calls(code, "new_with_valid_attestation")
        }
        SupportHelper::LogCapture => {
            outside_tests
                && item.label.starts_with("impl")
                && (item.label.contains("Visit for ")
                    || (item.label.contains("Layer<") && calls(code, "on_event")))
        }
        SupportHelper::AttributeRead => outside_tests && code.contains("ApiCommand::ReadAttribute"),
        SupportHelper::UnixSocketDirectory => {
            joins_socket_file_name(code)
                || (outside_tests && (code.contains("env::temp_dir(") || code.contains("\"/tmp")))
        }
    }
}

/// Whether `code` joins a Unix domain socket file name onto a path: `.join("<name>.sock")`, with
/// any whitespace around the literal.
fn joins_socket_file_name(code: &str) -> bool {
    code.match_indices(".join(").any(|(position, call)| {
        code[position + call.len()..]
            .trim_start()
            .strip_prefix('"')
            .and_then(|literal| literal.split_once('"'))
            .is_some_and(|(name, rest)| {
                name.ends_with(".sock") && rest.trim_start().starts_with(')')
            })
    })
}

/// Checks `suites`, each the repository-relative path of a suite and its text, and returns one
/// violation for each helper of the suite's harness that an item re-implements, naming the file,
/// the line, the item, the helper, the harness, and the `support` items to use instead. A suite is
/// checked only for the helpers of the entry of [`TEST_HARNESSES`] whose `suites_dir` holds it, and
/// comments are not checked. An item that only calls `support`, such as a thin same-named wrapper,
/// contains none of the markers of [`reimplements`] and passes. Panics on a path that is no suite
/// of any entry.
fn support_helper_reimplementations(suites: &[(PathBuf, String)]) -> Vec<String> {
    let mut violations = Vec::new();
    for (path, text) in suites {
        let harness = TEST_HARNESSES
            .iter()
            .find(|harness| is_harness_suite(harness, path))
            .unwrap_or_else(|| {
                panic!(
                    "{} is a suite of no entry of TEST_HARNESSES",
                    path.display()
                )
            });
        for item in suite_items(text) {
            for &(helper, use_instead) in harness.helpers {
                if reimplements(helper, &item) {
                    violations.push(format!(
                        "{}:{}: `{}` re-implements the {helper} of `{}`; use {use_instead}, \
                         directly or through a wrapper that delegates to it",
                        path.display(),
                        item.line,
                        item.label,
                        harness.support
                    ));
                }
            }
        }
    }
    violations
}

/// Runs [`support_helper_reimplementations`] on the suites of `harness` in the working tree, after
/// checking that the harness exists and that its suites hold a test function.
fn live_support_helper_reimplementations(harness: &TestHarness) -> Vec<String> {
    let root = repo_root();
    assert!(
        root.join(harness.support).is_file(),
        "`{}` must exist: it provides the helpers this check protects",
        harness.support
    );
    let mut files = Vec::new();
    collect_files(&root.join(harness.suites_dir), &mut files);
    let relative: Vec<PathBuf> = files
        .iter()
        .map(|file| {
            file.strip_prefix(&root)
                .expect("file under the repository root")
                .to_path_buf()
        })
        .collect();
    let suites: Vec<(PathBuf, String)> = harness_suites(harness, &relative)
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(root.join(&path)).expect("read suite");
            (path, text)
        })
        .collect();
    assert!(
        suites
            .iter()
            .any(|(_, text)| suite_items(text).iter().any(|item| item.is_test)),
        "no test function found in the suites of {}/: {:?}",
        harness.suites_dir,
        suites.iter().map(|(path, _)| path).collect::<Vec<_>>()
    );
    support_helper_reimplementations(&suites)
}

#[test]
fn matter_rs_server_suites_reuse_the_shared_test_support_helpers() {
    let violations = live_support_helper_reimplementations(MATTER_SERVER_HARNESS);
    assert!(
        violations.is_empty(),
        "suites re-implement helpers of `{MATTER_SERVER_TEST_SUPPORT}`:\n{}",
        violations.join("\n")
    );
}

#[test]
fn rs_matter_ws_controller_suites_reuse_the_shared_test_support_helpers() {
    let violations = live_support_helper_reimplementations(WS_CONTROLLER_HARNESS);
    assert!(
        violations.is_empty(),
        "suites re-implement helpers of `{WS_CONTROLLER_TEST_SUPPORT}`:\n{}",
        violations.join("\n")
    );
}

#[test]
fn bite_support_helper_guardrail_names_file_line_item_helper_and_support_items() {
    // Renamed copies of the helpers that the suites defined before ticket 36.
    let suite = r##"#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(1);

fn workspace_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = workspace_dir().join("target").join("test-scratch").join(prefix);
        fs::create_dir_all(&path).expect("create scratch dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

fn copy_tree(src: &Path, dst: &Path) {
    for entry in fs::read_dir(src).expect("read copy source") {
        let entry = entry.expect("dir entry");
        fs::copy(entry.path(), dst.join(entry.file_name())).expect("copy file");
    }
}

/// Copy the golden set (comments are not checked: `seal-master.key.bin`).
fn golden_copy(scratch: &Path) -> PathBuf {
    let set_dir = workspace_dir()
        .join("fixtures")
        .join("compat")
        .join("golden-storage");
    copy_tree(&set_dir.join("storage"), &scratch.join("storage"));
    scratch.join("storage")
}

fn options(storage_dir: &Path) -> CliOptions {
    CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().expect("UTF-8 storage path"),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options")
}

fn add_device(vnet: &VirtualFabricNetwork) -> String {
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let mut vdev =
        VirtualCommissionableDevice::new_with_valid_attestation("NODE", 3840, passcode, 0xFFF1, 0x8000);
    vdev.ip_addresses = vec!["192.168.40.10:5540".parse().expect("socket address")];
    vnet.add_device(vdev);
    OnboardingPayload::from_raw(passcode, Discriminator::try_long(3840).expect("discriminator"))
        .encode_qr()
        .expect("encode QR Onboarding Payload")
}
"##;
    let path = "crates/matter-rs-server/tests/synthetic_e2e.rs";
    let line_of = |declaration: &str| {
        suite
            .lines()
            .position(|line| line.starts_with(declaration))
            .map(|index| index + 1)
            .expect("declaration in the synthetic suite")
    };
    let violations = support_helper_reimplementations(&[(PathBuf::from(path), suite.to_string())]);
    let expected = [
        ("fn workspace_dir", SupportHelper::ScratchDirLifecycle),
        ("impl TempDir", SupportHelper::ScratchDirLifecycle),
        ("impl Drop for TempDir", SupportHelper::ScratchDirLifecycle),
        ("fn copy_tree", SupportHelper::RecursiveCopy),
        ("fn golden_copy", SupportHelper::GoldenStoragePreparation),
        ("fn options", SupportHelper::LocalOptions),
        ("fn add_device", SupportHelper::CommissionableDeviceSetup),
    ];
    assert_eq!(violations.len(), expected.len(), "{violations:#?}");
    for (violation, (item, helper)) in violations.iter().zip(expected) {
        let use_instead = MATTER_SERVER_HARNESS.use_instead(helper);
        assert!(
            violation.starts_with(&format!("{path}:{}: `{item}` ", line_of(item))),
            "{violation}"
        );
        assert!(
            violation.contains(&format!("re-implements the {helper} of")),
            "{violation}"
        );
        assert!(
            violation.contains(MATTER_SERVER_TEST_SUPPORT),
            "{violation}"
        );
        assert!(violation.contains(use_instead), "{violation}");
    }
}

#[test]
fn bite_support_helper_guardrail_names_customized_devices_log_captures_and_attribute_reads() {
    // Copies of the helpers that the suites defined before the review remediation of ticket 36.
    let suite = r##"#![allow(clippy::unwrap_used, clippy::expect_used)]

fn add_root_endpoint_only_device(vnet: &VirtualFabricNetwork) -> String {
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let mut device =
        VirtualCommissionableDevice::new_with_valid_attestation("ROOT", 3841, passcode, 0xFFF1, 0x8009);
    device
        .endpoints
        .retain(|endpoint| endpoint.endpoint_id == 0);
    vnet.add_device(device);
    OnboardingPayload::from_raw(passcode, Discriminator::try_long(3841).expect("discriminator"))
        .encode_qr()
        .expect("encode QR Onboarding Payload")
}

async fn read_value(client: &MatterWsClient, node_id: u64, path: &str) -> Option<serde_json::Value> {
    let read = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(json!({"node_id": node_id, "attribute_path": path})),
        )
        .await
        .expect("read_attribute");
    read.get(path).cloned()
}

#[derive(Clone, Default)]
struct WarningLog {
    warnings: Arc<Mutex<Vec<BTreeMap<String, String>>>>,
}

impl<S: Subscriber> Layer<S> for WarningLog {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut fields = FieldText::default();
        event.record(&mut fields);
        self.warnings.lock().unwrap().push(fields.0);
    }
}

#[derive(Default)]
struct FieldText(BTreeMap<String, String>);

impl Visit for FieldText {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().to_string(), format!("{value:?}"));
    }
}
"##;
    let path = "crates/matter-rs-server/tests/synthetic_e2e.rs";
    let line_of = |declaration: &str| {
        suite
            .lines()
            .position(|line| line.starts_with(declaration))
            .map(|index| index + 1)
            .expect("declaration in the synthetic suite")
    };
    let violations = support_helper_reimplementations(&[(PathBuf::from(path), suite.to_string())]);
    let expected = [
        (
            "fn add_root_endpoint_only_device",
            SupportHelper::CommissionableDeviceSetup,
        ),
        ("async fn read_value", SupportHelper::AttributeRead),
        (
            "impl<S: Subscriber> Layer<S> for WarningLog",
            SupportHelper::LogCapture,
        ),
        ("impl Visit for FieldText", SupportHelper::LogCapture),
    ];
    assert_eq!(violations.len(), expected.len(), "{violations:#?}");
    for (violation, (item, helper)) in violations.iter().zip(expected) {
        let use_instead = MATTER_SERVER_HARNESS.use_instead(helper);
        assert!(
            violation.starts_with(&format!("{path}:{}: `{item}` ", line_of(item))),
            "{violation}"
        );
        assert!(
            violation.contains(&format!("re-implements the {helper} of")),
            "{violation}"
        );
        assert!(
            violation.contains(MATTER_SERVER_TEST_SUPPORT),
            "{violation}"
        );
        assert!(violation.contains(use_instead), "{violation}");
    }
}

#[test]
fn bite_support_helper_guardrail_accepts_thin_wrappers_and_test_bodies() {
    // Today's same-named wrappers, devices changed through `support::CommissionableDeviceBuilder`,
    // a renamed import of `support::EventCapture`, a scratch prefix that names the golden set,
    // comments, and tests that build everything inline.
    let suite = r##"//! Copies `fixtures/compat/golden-storage/storage/` with `seal-master.key.bin`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::{
    CommissionableDeviceBuilder, EventCapture as WarningCapture, ScopedScratchDir, SealKey,
    local_options, prepare_scratch_storage,
};

/// A scratch directory under `target/e2e/`, for short Unix domain socket paths.
struct ScopedE2eDir(ScopedScratchDir);

impl ScopedE2eDir {
    fn new(prefix: &str) -> Self {
        Self(ScopedScratchDir::new_in("e2e", prefix))
    }

    fn path(&self) -> &Path {
        self.0.path()
    }
}

/// Copy the golden storage set into `<scratch>/storage` with `seal-master.key.bin`.
fn copy_golden_storage(scratch: &Path) -> PathBuf {
    prepare_scratch_storage(scratch, SealKey::CommittedRaw)
}

fn add_commissionable_device(vnet: &VirtualFabricNetwork) -> String {
    support::add_commissionable_device(vnet, "NEW-NODE", 3840, 0x8009, "192.168.40.10:5540")
}

fn matter_server_builder(storage_dir: &Path) -> MatterServerBuilder {
    MatterServerBuilder::new(local_options(storage_dir))
}

fn credential_scratch() -> ScopedScratchDir {
    ScopedScratchDir::new("golden-storage-credential-readiness")
}

fn add_device_off_the_network(vnet: &VirtualFabricNetwork) -> (VirtualCommissionableDevice, String) {
    CommissionableDeviceBuilder::new("OFF", 2594, 0x800A)
        .customize_device(|device| {
            device.with_ble_address(BtAddr([0xAA, 0xBB, 0xCC, 0x22, 0x0A, 0x22]), Some(-50), 247)
        })
        .customize_payload(|payload| {
            payload.with_discovery_capabilities(DiscoveryCapabilities::new(DiscoveryCapabilities::BLE))
        })
        .add_to(vnet)
}

fn add_root_endpoint_only_device(vnet: &VirtualFabricNetwork) -> String {
    let (_, qr_code) = CommissionableDeviceBuilder::new("ROOT", 3841, 0x8009)
        .customize_device(|mut device| {
            device
                .endpoints
                .retain(|endpoint| endpoint.endpoint_id == 0);
            device
        })
        .ip_address("192.168.41.10:5540")
        .add_to(vnet);
    qr_code
}

/// `support::read_attribute_value`, with `null` when `read_attribute` serves no value.
async fn read_attribute_value(client: &MatterWsClient, node_id: u64, path: &str) -> serde_json::Value {
    support::read_attribute_value(client, node_id, path)
        .await
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_may_build_its_device_and_read_inline() {
    let warnings = WarningCapture::default();
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let device =
        VirtualCommissionableDevice::new_with_valid_attestation("ICD", 3500, passcode, 0xFFF1, 0x8002)
            .with_icd_support(true);
    let read = client
        .send_command(ApiCommand::ReadAttribute, Some(json!({"node_id": 5, "attribute_path": "0/40/1"})))
        .await;
}

#[tokio::test]
#[ignore = "fixture generator: writes target/compat-fixture-generator/golden-storage"]
async fn generate_fixture_set_inline() {
    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("golden-storage");
    for entry in fs::read_dir(&out_dir).expect("read") {
        fs::copy(entry.expect("entry").path(), out_dir.join("seal-master.key.bin")).expect("copy");
    }
    let options = CliOptions::parse_from(["matter-server", "--listen-address", "127.0.0.1"]);
    drop(fs::remove_dir_all(&out_dir));
}
"##;
    let violations = support_helper_reimplementations(&[(
        PathBuf::from("crates/matter-rs-server/tests/synthetic_e2e.rs"),
        suite.to_string(),
    )]);
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn bite_support_helper_guardrail_names_ws_controller_scratch_dirs_with_their_own_harness() {
    // Renamed copies of the scratch directories that the `rs-matter-ws-controller` suites defined
    // before ticket 44, and a test that builds its own inline.
    let suite = r##"use std::fs;
use std::io;

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

const SCRATCH_ROOT: &str = "target/test-scratch";

fn workspace_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn new(prefix: &str) -> io::Result<Self> {
        let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let path = workspace_dir()
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).ok();
    }
}

fn crate_scratch_dir(prefix: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(prefix)
}

#[test]
fn a_test_may_build_its_scratch_dir_inline() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("test-scratch");
    fs::create_dir_all(&dir).unwrap();
    drop(fs::remove_dir_all(&dir));
}
"##;
    let line_of = |declaration: &str| {
        suite
            .lines()
            .position(|line| line.starts_with(declaration))
            .map(|index| index + 1)
            .expect("declaration in the synthetic suite")
    };
    let items = [
        "const SCRATCH_ROOT",
        "fn workspace_dir",
        "impl StagingDir",
        "impl Drop for StagingDir",
        "fn crate_scratch_dir",
    ];
    // The same items in a suite of either crate name that crate's harness and its advice, and
    // only the `matter-rs-server` harness has a short socket directory to point to.
    let helper = SupportHelper::ScratchDirLifecycle;
    for (path, harness, other_harness) in [
        (
            "crates/rs-matter-ws-controller/tests/synthetic_suite.rs",
            WS_CONTROLLER_HARNESS,
            MATTER_SERVER_HARNESS,
        ),
        (
            "crates/matter-rs-server/tests/synthetic_e2e.rs",
            MATTER_SERVER_HARNESS,
            WS_CONTROLLER_HARNESS,
        ),
    ] {
        let (support, use_instead) = (harness.support, harness.use_instead(helper));
        let violations =
            support_helper_reimplementations(&[(PathBuf::from(path), suite.to_string())]);
        assert_eq!(violations.len(), items.len(), "{violations:#?}");
        for (violation, item) in violations.iter().zip(items) {
            assert!(
                violation.starts_with(&format!("{path}:{}: `{item}` ", line_of(item))),
                "{violation}"
            );
            assert!(
                violation.contains(&format!(
                    "re-implements the {helper} of `{support}`; use {use_instead}, directly"
                )),
                "{violation}"
            );
            assert!(!violation.contains(other_harness.support), "{violation}");
            assert_eq!(
                violation.contains("`support::ShortSocketDir`"),
                support == MATTER_SERVER_TEST_SUPPORT,
                "{violation}"
            );
        }
    }
}

#[test]
fn bite_support_helper_guardrail_names_unix_socket_dirs_and_socket_paths_joined_in_tests() {
    // A socket directory under the system temporary directory, and socket file names joined onto
    // scratch paths, in a helper and in a test, as ticket 39 removed them.
    let suite = r##"#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::ScopedScratchDir;

const SOCKET_ROOT: &str = "/tmp/matter-rs-server";

fn socket_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mrs-{prefix}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create socket dir");
    dir
}

struct SocketScratch {
    dir: PathBuf,
}

impl Drop for SocketScratch {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.dir));
    }
}

fn listen_socket_path(scratch: &ScopedScratchDir) -> PathBuf {
    scratch.path().join("matter.sock")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_graceful_shutdown_unlinks_its_unix_socket() {
    let scratch = ScopedScratchDir::new_in("e2e", "s6");
    let sock_path = scratch.path().join(
        "shutdown.sock"
    );
    assert!(!sock_path.exists());
}
"##;
    let path = "crates/matter-rs-server/tests/synthetic_e2e.rs";
    let line_of = |declaration: &str| {
        suite
            .lines()
            .position(|line| line.starts_with(declaration))
            .map(|index| index + 1)
            .expect("declaration in the synthetic suite")
    };
    let violations = support_helper_reimplementations(&[(PathBuf::from(path), suite.to_string())]);
    let expected = [
        ("const SOCKET_ROOT", SupportHelper::UnixSocketDirectory),
        ("fn socket_dir", SupportHelper::UnixSocketDirectory),
        (
            "impl Drop for SocketScratch",
            SupportHelper::ScratchDirLifecycle,
        ),
        ("fn listen_socket_path", SupportHelper::UnixSocketDirectory),
        (
            "async fn e2e_graceful_shutdown_unlinks_its_unix_socket",
            SupportHelper::UnixSocketDirectory,
        ),
    ];
    assert_eq!(violations.len(), expected.len(), "{violations:#?}");
    for (violation, (item, helper)) in violations.iter().zip(expected) {
        let use_instead = MATTER_SERVER_HARNESS.use_instead(helper);
        assert!(
            violation.starts_with(&format!("{path}:{}: `{item}` ", line_of(item))),
            "{violation}"
        );
        assert!(
            violation.contains(&format!(
                "re-implements the {helper} of `{MATTER_SERVER_TEST_SUPPORT}`; use {use_instead}, \
                 directly"
            )),
            "{violation}"
        );
        assert!(
            violation.contains("`support::ShortSocketDir`"),
            "{violation}"
        );
    }
}

#[test]
fn bite_support_helper_guardrail_accepts_short_socket_dirs_and_cli_socket_strings() {
    // Socket paths from `support::ShortSocketDir::socket_path`, socket paths that are CLI or peer
    // strings and never joined onto a path, as in `cli_dashboard_and_logging.rs`, and a method
    // named `temp_dir`.
    let suite = r##"#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::{ScopedScratchDir, ShortSocketDir};

/// A Unix domain socket path as `--listen-address` takes it.
const UNIX_LISTEN_ADDRESS: &str = "/run/matter.sock";

fn unix_bind_target() -> ResolvedBindTarget {
    ResolvedBindTarget::Unix(PathBuf::from("/var/run/matter.sock"))
}

fn shutdown_socket_path(socket_dir: &ShortSocketDir) -> PathBuf {
    socket_dir.socket_path("shutdown.sock")
}

fn staging_dir(registry: &OtaUploadRegistry) -> PathBuf {
    registry.temp_dir().join("uploads")
}

#[test]
fn listen_address_env_lists_tcp_and_unix_targets() {
    let options = options_from_env(&[("LISTEN_ADDRESS", "127.0.0.1, ::1 , /run/matter.sock")]);
    assert_eq!(options.listen_address[2], "/run/matter.sock".to_string());
    assert_eq!(normalize_peer_ip("unix:/var/run/matter.sock"), "loopback");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_listens_on_a_short_unix_socket_path() {
    let scratch = ScopedScratchDir::new_in("e2e", "s1");
    let socket_dir = ShortSocketDir::new("s1");
    let sock_path = socket_dir.socket_path("matter.sock");
    let log_file = scratch.path().join("matter-server.log");
}
"##;
    let violations = support_helper_reimplementations(&[(
        PathBuf::from("crates/matter-rs-server/tests/synthetic_e2e.rs"),
        suite.to_string(),
    )]);
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn bite_support_helper_guardrail_accepts_ws_controller_wrappers_and_log_capture() {
    // Today's adapters over `support` in the `rs-matter-ws-controller` suites (aliases, the
    // `io::Result` wrapper, and `repo_root`), a wrapper that keeps a directory of its own through
    // `new_in`, the crate's only log capture, and the ignored fixture generator, which builds its
    // output directory inline.
    let suite = r##"#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::ScopedScratchDir as ScopedProjectTempDir;
use support::ScopedScratchDir as ScopedTestDir;
use support::ScopedScratchDir as TempTestDir;
use support::{ScopedScratchDir, workspace_root};

/// A scratch directory under `target/test-staging/`, removed on drop.
struct StagingDir(ScopedScratchDir);

impl StagingDir {
    fn new(prefix: &str) -> Self {
        Self(ScopedScratchDir::new_in("test-staging", prefix))
    }

    fn path(&self) -> &Path {
        self.0.path()
    }
}

/// `support::ScopedScratchDir` with the `io::Result` that this suite's tests take with `?`.
struct ScratchDir(support::ScopedScratchDir);

impl ScratchDir {
    fn new(prefix: &str) -> io::Result<Self> {
        Ok(Self(support::ScopedScratchDir::new(prefix)))
    }
}

/// The workspace root, under the name that the ignored fixture generator calls.
fn repo_root() -> PathBuf {
    workspace_root()
}

fn ota_fixture_dir() -> PathBuf {
    repo_root().join("fixtures").join("compat").join("ota")
}

fn open_config(temp_dir: &TempTestDir, seal: Arc<dyn SecretSeal>) -> ConfigStorage {
    ConfigStorage::open_with_seal(temp_dir.path(), "server-1-fff1", seal).expect("open config")
}

/// Records the fields of every `ERROR` event dispatched while it is the default subscriber.
#[derive(Clone, Default)]
struct ErrorEventRecorder {
    events: Arc<Mutex<Vec<String>>>,
}

struct EventFieldText(String);

impl tracing::field::Visit for EventFieldText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{}={value:?} ", field.name()));
    }
}

impl tracing::Subscriber for ErrorEventRecorder {
    fn event(&self, event: &tracing::Event<'_>) {
        let mut text = EventFieldText(String::new());
        event.record(&mut text);
        self.events.lock().unwrap_or_else(|e| e.into_inner()).push(text.0);
    }
}

#[test]
#[ignore = "fixture generator: run manually; writes only under target/test-scratch/"]
fn generate_synthetic_ota_fixture_image_into_scratch_dir() {
    let out_dir = repo_root().join("target").join("test-scratch").join("compat-ota-generator");
    fs::create_dir_all(&out_dir).expect("create generator output dir");
}
"##;
    let violations = support_helper_reimplementations(&[(
        PathBuf::from("crates/rs-matter-ws-controller/tests/synthetic_suite.rs"),
        suite.to_string(),
    )]);
    assert_eq!(violations, Vec::<String>::new());

    // The same text in a `matter-rs-server` suite re-implements that harness's log capture.
    let path = "crates/matter-rs-server/tests/synthetic_e2e.rs";
    let item = "impl tracing::field::Visit for EventFieldText";
    let line = suite
        .lines()
        .position(|line| line.starts_with(item))
        .map(|index| index + 1)
        .expect("declaration in the synthetic suite");
    let helper = SupportHelper::LogCapture;
    let use_instead = MATTER_SERVER_HARNESS.use_instead(helper);
    let violations = support_helper_reimplementations(&[(PathBuf::from(path), suite.to_string())]);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(
        violations[0].starts_with(&format!("{path}:{line}: `{item}` ")),
        "{violations:#?}"
    );
    assert!(
        violations[0].contains(&format!(
            "re-implements the {helper} of `{MATTER_SERVER_TEST_SUPPORT}`; use {use_instead}, \
             directly"
        )),
        "{violations:#?}"
    );
}

#[test]
fn bite_support_helper_guardrail_checks_only_the_suites_directly_in_ws_controller_tests() {
    let files = [
        "crates/rs-matter-ws-controller/tests/ws_session_and_controller_handler.rs",
        "crates/rs-matter-ws-controller/tests/support/mod.rs",
        "crates/rs-matter-ws-controller/tests/README.md",
        "crates/rs-matter-ws-controller/src/session.rs",
        "crates/matter-rs-server/tests/e2e_matter_server.rs",
        "crates/rs-matter-ws-client/tests/repo_guardrails.rs",
        "crates/rs-matter-ws-controller/tests/compat_wire_formats.rs",
    ]
    .map(PathBuf::from);
    assert_eq!(
        harness_suites(WS_CONTROLLER_HARNESS, &files),
        vec![
            PathBuf::from("crates/rs-matter-ws-controller/tests/compat_wire_formats.rs"),
            PathBuf::from(
                "crates/rs-matter-ws-controller/tests/ws_session_and_controller_handler.rs"
            ),
        ]
    );
}

#[test]
fn bite_support_helper_guardrail_checks_only_the_suites_directly_in_matter_rs_server_tests() {
    let files = [
        "crates/matter-rs-server/tests/e2e_matter_server.rs",
        "crates/matter-rs-server/tests/support/mod.rs",
        "crates/matter-rs-server/tests/support/extra.rs",
        "crates/matter-rs-server/tests/README.md",
        "crates/matter-rs-server/src/lib.rs",
        "crates/rs-matter-ws-controller/tests/compat_wire_formats.rs",
        "crates/matter-rs-server/tests/compat_wire_e2e.rs",
    ]
    .map(PathBuf::from);
    assert_eq!(
        harness_suites(MATTER_SERVER_HARNESS, &files),
        vec![
            PathBuf::from("crates/matter-rs-server/tests/compat_wire_e2e.rs"),
            PathBuf::from("crates/matter-rs-server/tests/e2e_matter_server.rs"),
        ]
    );
}
