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

/// The compound forbidden `GLOSSARY.md` synonyms that `CODING_STANDARDS.md` Section 1 lists in
/// snake_case. No production identifier may contain one, and the docs citation check admits their
/// citations, which name what must not exist.
const FORBIDDEN_GLOSSARY_SYNONYMS: [&str; 69] = [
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

#[test]
fn zero_forbidden_glossary_synonyms_in_production_identifiers() {
    let root = repo_root();
    let crates_dir = root.join("crates");
    let mut files = Vec::new();
    collect_files(&crates_dir, &mut files);
    files.sort();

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
            for compound in FORBIDDEN_GLOSSARY_SYNONYMS {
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
        let Some(entry) = parse_wiki_index_entry(line) else {
            continue;
        };
        let trimmed = line.trim();
        let (link_target, summary) = entry.unwrap_or_else(|problem| panic!("{problem}: {trimmed}"));
        assert!(
            !summary.trim().is_empty(),
            "index.md entry has empty summary: {trimmed}"
        );
        assert!(
            indexed_pages.insert(link_target.to_string()),
            "duplicate wiki link in index.md: {link_target}"
        );
    }

    for indexed_page in &indexed_pages {
        let path_part = indexed_page.split('#').next().unwrap_or("");
        assert!(
            wiki_dir.join(path_part).is_file(),
            "indexed wiki page `{indexed_page}` in index.md does not exist on disk in .scratch/wiki/"
        );
    }

    let wiki_files = wiki_markdown_files(&wiki_dir);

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

            let commits_on_line = cited_commits(trimmed);
            for &sha in &commits_on_line {
                assert!(
                    sha.len() >= 7,
                    "{file_name}:{}: invalid commit sha after matter-rs-server@",
                    line_idx + 1
                );
                if !verified_commits.contains(sha) {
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
                    verified_commits.insert(sha.to_string());
                }
            }
            assert!(
                !commits_on_line.is_empty(),
                "{file_name}:{}: narrative line missing `matter-rs-server@<sha>` commit citation: {trimmed}",
                line_idx + 1
            );
        }
    }
}

// ============================================================================
// Wiki page byte budget and verbatim splits (ticket 46)
// ============================================================================

const WIKI_DIR: &str = ".scratch/wiki";
const WIKI_INDEX: &str = "index.md";
const WIKI_SCHEDULES: &str = "schedules.md";
const WIKI_INGEST_LOG: &str = "ingest-log.md";
const WIKI_PAGE_BUDGET_BYTES: usize = 20_000;
const WIKI_SPLIT_AIM_BYTES: usize = 16_000;
/// The most characters that the `index.md` entry of a page nested under its hub may take.
const WIKI_NESTED_ENTRY_MAX_CHARS: usize = 200;
const WIKI_SPLIT_TICKET: &str =
    ".scratch/matter-rs-server/issues/46-wiki-page-byte-budget-and-verbatim-splits.md";
/// What the provenance line of a page that a split creates, the first line after its title, says.
const WIKI_SPLIT_PROVENANCE: &str = "moved verbatim from";
/// The move claim of provenance lines and stubs, which a page holding only new entries never makes.
const WIKI_MOVE_CLAIM: &str = "moved verbatim";

/// The `.md` files directly in the wiki directory `wiki_dir`, sorted. The Schedule 1 wiki lint and
/// the ticket 46 checks read the same list.
fn wiki_markdown_files(wiki_dir: &Path) -> Vec<PathBuf> {
    let mut wiki_files = Vec::new();
    for entry in fs::read_dir(wiki_dir).expect("read wiki dir") {
        let entry = entry.expect("wiki entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("md") {
            wiki_files.push(path);
        }
    }
    wiki_files.sort();
    wiki_files
}

/// The link target and summary of the `index.md` entry `- [<title>](<target>) - <summary>` on
/// `line`, at any indentation: `None` when `line` is no entry, and an error that names what is
/// malformed otherwise. The Schedule 1 wiki lint and the ticket 46 checks parse entries alike.
fn parse_wiki_index_entry(line: &str) -> Option<Result<(&str, &str), &'static str>> {
    let trimmed = line.trim();
    if !trimmed.starts_with("- [") {
        return None;
    }
    let Some((_, after_open)) = trimmed.split_once("](") else {
        return Some(Err("malformed link in index.md"));
    };
    Some(
        after_open
            .split_once(") - ")
            .ok_or("index.md entry missing `) - ` summary separator"),
    )
}

/// The hexadecimal run after each `matter-rs-server@` on `line`, in order and however short. The
/// Schedule 1 wiki lint and the ticket 46 checks read commit citations alike.
fn cited_commits(line: &str) -> Vec<&str> {
    line.match_indices("matter-rs-server@")
        .map(|(position, marker)| {
            let after = &line[position + marker.len()..];
            let length = after.bytes().take_while(u8::is_ascii_hexdigit).count();
            &after[..length]
        })
        .collect()
}

/// The `.md` files directly in `wiki_dir`, as `(file name, text)` pairs sorted by name.
fn wiki_pages(wiki_dir: &Path) -> Vec<(String, String)> {
    wiki_markdown_files(wiki_dir)
        .into_iter()
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("UTF-8 wiki file name")
                .to_string();
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
            (name, text)
        })
        .collect()
}

/// The first non-blank line after the title of the page `text`: the provenance line of a page
/// that a split creates, or the dated introduction of a page that holds new entries.
fn wiki_provenance_line(text: &str) -> &str {
    text.lines()
        .skip(1)
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
}

/// The path part of each Markdown link target on `line`.
fn wiki_link_paths(line: &str) -> Vec<&str> {
    extract_markdown_link_targets(line)
        .into_iter()
        .map(|target| target.split('#').next().unwrap_or(target))
        .collect()
}

/// The page that the page `text` was split from, its hub: the first link of its provenance line,
/// if that line says that it moved verbatim from a page.
fn wiki_split_hub(text: &str) -> Option<&str> {
    let provenance = wiki_provenance_line(text);
    if !provenance.contains(WIKI_SPLIT_PROVENANCE) {
        return None;
    }
    wiki_link_paths(provenance).into_iter().next()
}

/// `text` without its last `count` bytes, and those bytes, when that splits it on a character
/// boundary.
fn split_tail(text: &str, count: usize) -> Option<(&str, &str)> {
    let at = text.len().checked_sub(count)?;
    text.is_char_boundary(at).then(|| text.split_at(at))
}

fn is_valid_iso_month(candidate: &str) -> bool {
    let bytes = candidate.as_bytes();
    bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && parse_decimal(&candidate[5..]).is_some_and(|month| (1..=12).contains(&month))
}

/// What the file name of a wiki page says about the page, parsed once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WikiPageName<'a> {
    /// `index.md`.
    Index,
    /// `<stem>-<YYYY-MM-DD>.md` or `<stem>-<YYYY-MM-DD>-<part>.md`: a date page, or a page named by
    /// date such as `audit-2026-11-09.md`.
    Dated {
        stem: &'a str,
        date: &'a str,
        part: Option<usize>,
    },
    /// `<stem>-<YYYY-MM>.md` or `<stem>-<YYYY-MM>-<part>.md`: a month page.
    Monthly {
        stem: &'a str,
        month: &'a str,
        part: Option<usize>,
    },
    /// `schedule-<N>-<slug>.md` or `schedule-<N>-<slug>-<part>.md`: a schedule page.
    Schedule {
        number: usize,
        slug: &'a str,
        part: Option<usize>,
    },
    /// Any other page.
    Other,
}

impl<'a> WikiPageName<'a> {
    /// Parses `file_name`. A date wins over a month and a part, so `x-2026-11-12.md` is dated
    /// 2026-11-12, never part 12 of 2026-11.
    fn parse(file_name: &'a str) -> Self {
        if file_name == WIKI_INDEX {
            return Self::Index;
        }
        let Some(stem) = file_name.strip_suffix(".md") else {
            return Self::Other;
        };
        if let Some(schedule) = Self::parse_schedule(stem) {
            return schedule;
        }
        if let Some(dated) = Self::parse_dated(stem, None) {
            return dated;
        }
        stem.rsplit_once('-')
            .and_then(|(rest, part)| Self::parse_dated(rest, Some(parse_decimal(part)?)))
            .unwrap_or(Self::Other)
    }

    /// `stem` as `<stem>-<YYYY-MM-DD>` or `<stem>-<YYYY-MM>`, of part `part`.
    fn parse_dated(stem: &'a str, part: Option<usize>) -> Option<Self> {
        let split = |width: usize| {
            let (head, tail) = split_tail(stem, width)?;
            let head = head.strip_suffix('-').filter(|head| !head.is_empty())?;
            Some((head, tail))
        };
        if let Some((stem, date)) = split(10)
            && is_valid_iso_date(date)
        {
            return Some(Self::Dated { stem, date, part });
        }
        let (stem, month) = split(7)?;
        is_valid_iso_month(month).then_some(Self::Monthly { stem, month, part })
    }

    /// `stem` as `schedule-<N>-<slug>` or `schedule-<N>-<slug>-<part>`.
    fn parse_schedule(stem: &'a str) -> Option<Self> {
        let (number, slug) = stem.strip_prefix("schedule-")?.split_once('-')?;
        let number = parse_decimal(number)?;
        let (slug, part) = match slug.rsplit_once('-') {
            Some((head, tail)) if parse_decimal(tail).is_some() => (head, parse_decimal(tail)),
            _ => (slug, None),
        };
        (!slug.is_empty()).then_some(Self::Schedule { number, slug, part })
    }

    /// The page that a page of this name hangs from: `<stem>.md` for a page named by a date or a
    /// month, and `schedules.md` for a schedule page.
    fn hub(self) -> Option<String> {
        match self {
            Self::Dated { stem, .. } | Self::Monthly { stem, .. } => Some(format!("{stem}.md")),
            Self::Schedule { .. } => Some(WIKI_SCHEDULES.to_string()),
            Self::Index | Self::Other => None,
        }
    }

    /// The ending, `(<date>)` or `(<date>, Part <N>)`, that the title of a page named by a date or
    /// a month must carry.
    fn title_ending(self) -> Option<String> {
        let (period, part) = match self {
            Self::Dated { date, part, .. } => (date, part),
            Self::Monthly { month, part, .. } => (month, part),
            Self::Schedule { .. } | Self::Index | Self::Other => return None,
        };
        Some(part.map_or_else(
            || format!("({period})"),
            |part| format!("({period}, Part {part})"),
        ))
    }

    /// The series of pages that this name belongs to, `<stem>-<date or month>` or
    /// `schedule-<N>-<slug>`, and its part in it, where an unsuffixed page is part 1.
    fn series(self) -> Option<(String, usize)> {
        match self {
            Self::Dated { stem, date, part } => Some((format!("{stem}-{date}"), part.unwrap_or(1))),
            Self::Monthly { stem, month, part } => {
                Some((format!("{stem}-{month}"), part.unwrap_or(1)))
            }
            Self::Schedule { number, slug, part } => {
                Some((format!("schedule-{number}-{slug}"), part.unwrap_or(1)))
            }
            Self::Index | Self::Other => None,
        }
    }

    /// The page that continues this page once it is full: the part after the highest part of its
    /// series among `names`, so that no page is ever renamed.
    fn next_part(self, names: &[WikiPageName<'_>]) -> Option<String> {
        let (series, _) = self.series()?;
        let highest = names
            .iter()
            .filter_map(|name| name.series())
            .filter(|(other, _)| *other == series)
            .map(|(_, part)| part)
            .max()
            .unwrap_or(1);
        Some(format!("{series}-{}.md", highest + 1))
    }
}

/// The hub that the page `name` with text `text` hangs from, among the pages `existing`: the page
/// its provenance line says it moved verbatim from, or else the existing page that its name
/// extends, as for a page that holds only new entries.
fn wiki_page_hub(name: &str, text: &str, existing: &BTreeSet<&str>) -> Option<String> {
    wiki_split_hub(text).map(str::to_string).or_else(|| {
        WikiPageName::parse(name)
            .hub()
            .filter(|hub| hub != name && existing.contains(hub.as_str()))
    })
}

/// One violation for each page of `pages` (the file name and text of each `.md` file directly in
/// `.scratch/wiki/`) that holds more than `WIKI_PAGE_BUDGET_BYTES` bytes, naming the file, its
/// size, the excess, and the fix that ticket 46 sets for its kind: a page that hangs from a hub
/// continues on its next part, which the message names; `index.md` keeps each entry to one line;
/// and any other page, a hub, moves its sections whole to pages named by date (by schedule for
/// `schedules.md`, by month for the `WaveIngest Log` of `ingest-log.md`, and to its dated peers
/// for a page named by date), leaving a dated stub under each heading.
fn wiki_page_budget_violations(pages: &[(String, String)]) -> Vec<String> {
    let names: Vec<WikiPageName<'_>> = pages
        .iter()
        .map(|(name, _)| WikiPageName::parse(name))
        .collect();
    let existing: BTreeSet<&str> = pages.iter().map(|(name, _)| name.as_str()).collect();
    let mut violations = Vec::new();
    for ((name, text), parsed) in pages.iter().zip(&names) {
        let size = text.len();
        if size <= WIKI_PAGE_BUDGET_BYTES {
            continue;
        }
        let fix = if *parsed == WikiPageName::Index {
            "keep each page's entry to one line, with dated history in `ingest-log.md`".to_string()
        } else if let Some(hub) = wiki_page_hub(name, text, &existing) {
            let next = parsed
                .next_part(&names)
                .map_or_else(|| "its next part".to_string(), |next| format!("`{next}`"));
            format!("continue this page on {next}, nested under `{hub}` in `index.md`")
        } else {
            let stem = name.strip_suffix(".md").unwrap_or(name);
            let moves = if name == WIKI_SCHEDULES {
                "move each schedule whole to its page, `schedule-<N>-<slug>.md`, with a dated stub \
                 that names its cadence under its heading"
                    .to_string()
            } else if name == WIKI_INGEST_LOG {
                "move its `WaveIngest Log` entries to month pages, `ingest-log-<YYYY-MM>.md`, with \
                 a dated stub under the heading"
                    .to_string()
            } else if let WikiPageName::Dated {
                stem, part: None, ..
            } = *parsed
            {
                format!(
                    "keep its own-date sections that fit and move the others whole to \
                     `{stem}-<YYYY-MM-DD>.md` by section date, with a dated stub under each \
                     heading"
                )
            } else {
                format!(
                    "move its `## ` sections whole to `{stem}-<YYYY-MM-DD>.md` by section date, \
                     with a dated stub under each heading"
                )
            };
            format!(
                "{moves}; pages over {WIKI_SPLIT_AIM_BYTES} bytes continue on parts `-1`, `-2`, \
                 and on, and each new page nests under `{name}` in `index.md`"
            )
        };
        violations.push(format!(
            "{name}: {size} bytes, {} over the {WIKI_PAGE_BUDGET_BYTES}-byte budget; {fix}",
            size - WIKI_PAGE_BUDGET_BYTES
        ));
    }
    violations
}

#[test]
fn schedule_1_wiki_pages_fit_the_byte_budget() {
    let pages = wiki_pages(&repo_root().join(WIKI_DIR));
    assert!(
        pages.iter().any(|(name, _)| name == WIKI_INDEX),
        "{WIKI_DIR}/{WIKI_INDEX} must exist"
    );
    let violations = wiki_page_budget_violations(&pages);
    assert!(
        violations.is_empty(),
        "Schedule 1 wiki page budget: each `.md` file directly in `{WIKI_DIR}/` must hold at most \
         {WIKI_PAGE_BUDGET_BYTES} bytes, so that an agent's file viewer shows it whole, and split \
         pages aim at {WIKI_SPLIT_AIM_BYTES}. Split history verbatim as {WIKI_SPLIT_TICKET} \
         describes, then prove it with `schedule_1_wiki_split_is_verbatim` before committing:\n{}",
        violations.join("\n")
    );
}

/// The name that the schedule heading `## <N>. Schedule <N>: <name>` of `schedules_md` gives
/// schedule `number`.
fn wiki_schedule_heading_name(schedules_md: &str, number: usize) -> Option<&str> {
    schedules_md
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .filter_map(parse_schedule_heading)
        .find(|(section, schedule, _)| *section == number && *schedule == number)
        .map(|(_, _, name)| name)
}

/// Checks how the pages of `pages` (the file name and text of each `.md` file directly in
/// `.scratch/wiki/`) hang from their hubs, as ticket 46 sets. A page that a split creates says on
/// its provenance line, the first line after its title, that it moved verbatim from a page, its
/// hub, which must exist and link it. A page that holds only new entries, such as a new month or
/// part, hangs from the hub that its name extends: its dated introduction links that hub and
/// claims no move. A page named after another page's stem and a date or a month, and a schedule
/// page, hang from that page and from `schedules.md`. Each hanging page's entry in `index.md` nests
/// under its hub's entry within `WIKI_NESTED_ENTRY_MAX_CHARS` characters; the title of a page named
/// by a date or a month ends with `(<date>)` or `(<date>, Part <N>)`; and a schedule page's title
/// names the schedule as its heading in `schedules.md` does. Returns one violation per finding,
/// naming the file and the fix.
fn wiki_split_page_violations(pages: &[(String, String)]) -> Vec<String> {
    let by_name: BTreeMap<&str, &str> = pages
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let Some(index) = by_name.get(WIKI_INDEX) else {
        return vec![format!(
            "{WIKI_INDEX}: missing, so no split page can be nested under its hub"
        )];
    };
    let mut violations = Vec::new();

    // Each page listed in `index.md`, with the top-level entry it is nested under, if any.
    let mut listed: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut parent = None;
    for (position, line) in index.lines().enumerate() {
        let Some(Ok((target, _))) = parse_wiki_index_entry(line) else {
            continue;
        };
        let target = target.split('#').next().unwrap_or(target);
        if line.starts_with("- [") {
            parent = Some(target);
            listed.insert(target, None);
            continue;
        }
        listed.insert(target, parent);
        let chars = line.chars().count();
        if chars > WIKI_NESTED_ENTRY_MAX_CHARS {
            violations.push(format!(
                "{WIKI_INDEX}:{}: the entry of `{target}`, nested under its hub, takes {chars} \
                 characters; keep it within {WIKI_NESTED_ENTRY_MAX_CHARS} with a shorter link \
                 title or summary",
                position + 1
            ));
        }
    }

    for (name, text) in pages {
        let name = name.as_str();
        let parsed = WikiPageName::parse(name);
        if parsed == WikiPageName::Index {
            continue;
        }
        let title = text.lines().next().unwrap_or("");
        let introduction = wiki_provenance_line(text);
        let split_hub = wiki_split_hub(text);
        let named_hub = parsed
            .hub()
            .filter(|hub| hub != name && by_name.contains_key(hub.as_str()));

        let hub = match (split_hub, named_hub.as_deref()) {
            (Some(split), Some(named)) if split != named => {
                violations.push(format!(
                    "{name}: named as a page of `{named}`, but its first line after the title \
                     says that it {WIKI_SPLIT_PROVENANCE} `{split}`"
                ));
                Some(split)
            }
            (Some(split), _) => Some(split),
            (None, Some(named)) => {
                if introduction.contains(WIKI_MOVE_CLAIM) {
                    violations.push(format!(
                        "{name}: its first line after the title claims a move but does not say \
                         that it {WIKI_SPLIT_PROVENANCE} `{named}`; a page that holds only new \
                         entries claims no move"
                    ));
                } else if !wiki_link_paths(introduction).contains(&named) {
                    violations.push(format!(
                        "{name}: named as a page of `{named}`, but its first line after the title \
                         neither says that it {WIKI_SPLIT_PROVENANCE} `{named}` nor links \
                         `{named}` as the hub that it continues"
                    ));
                }
                Some(named)
            }
            (None, None) => None,
        };

        if let Some(ending) = parsed.title_ending()
            && !title.ends_with(&ending)
        {
            violations.push(format!(
                "{name}: title `{title}` must end with `{ending}`, as the page's name does"
            ));
        }
        if let WikiPageName::Schedule { number, part, .. } = parsed {
            let heading_name = by_name
                .get(WIKI_SCHEDULES)
                .and_then(|schedules_md| wiki_schedule_heading_name(schedules_md, number));
            match heading_name {
                Some(heading_name) => {
                    let expected = part.map_or_else(
                        || format!("# Schedule {number}: {heading_name}"),
                        |part| format!("# Schedule {number}: {heading_name} (Part {part})"),
                    );
                    if title != expected {
                        violations.push(format!(
                            "{name}: title `{title}` must read `{expected}`, as the heading of \
                             Schedule {number} in `{WIKI_SCHEDULES}` names it"
                        ));
                    }
                }
                None => violations.push(format!(
                    "{name}: `{WIKI_SCHEDULES}` has no heading `## {number}. Schedule {number}: \
                     <name>` for this schedule page"
                )),
            }
        }

        let Some(hub) = hub else {
            continue;
        };
        if split_hub.is_some() {
            match by_name.get(hub) {
                None => violations.push(format!(
                    "{name}: its provenance line names `{hub}`, which is no page in `{WIKI_DIR}/`"
                )),
                Some(hub_text) => {
                    if !hub_text
                        .lines()
                        .any(|line| wiki_link_paths(line).contains(&name))
                    {
                        violations.push(format!(
                            "{name}: `{hub}` does not link it; leave a dated stub that links it \
                             under the heading of each section that moved here"
                        ));
                    }
                }
            }
        }
        match listed.get(name) {
            None => violations.push(format!(
                "{name}: `{WIKI_INDEX}` does not list it; nest its entry under the entry of `{hub}`"
            )),
            Some(None) => violations.push(format!(
                "{name}: `{WIKI_INDEX}` lists it at the top level; nest its entry under the entry \
                 of `{hub}`"
            )),
            Some(Some(parent)) if *parent != hub => violations.push(format!(
                "{name}: `{WIKI_INDEX}` nests it under `{parent}`; nest it under the entry of \
                 `{hub}`"
            )),
            Some(Some(_)) => {}
        }
    }
    violations
}

#[test]
fn schedule_1_wiki_split_pages_hang_from_their_hubs() {
    let violations = wiki_split_page_violations(&wiki_pages(&repo_root().join(WIKI_DIR)));
    assert!(
        violations.is_empty(),
        "Schedule 1 wiki split pages: a page that a split creates says on the first line after its \
         title that it moved verbatim from its hub, which links it; a page that holds only new \
         entries links there the hub it continues and claims no move; each nests under its hub's \
         entry in `{WIKI_INDEX}` within {WIKI_NESTED_ENTRY_MAX_CHARS} characters and carries the \
         title its name gives, as {WIKI_SPLIT_TICKET} describes. Fix each:\n{}",
        violations.join("\n")
    );
}

/// `line` trimmed and cut to 80 characters, for a violation message.
fn wiki_excerpt(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() <= 80 {
        return line.to_string();
    }
    let cut: String = line.chars().take(80).collect();
    format!("{cut}...")
}

/// Checks that the wiki pages `after` (the working tree) split the wiki pages `before` (a base
/// commit) verbatim, as ticket 46 sets and as upstream proved its own split: inlining each new
/// split page at its new stubs on its hub (its lines under the heading copy that matches the
/// stub's section, or, on a schedule or month page, which copies no heading, all its lines after
/// its provenance line) rebuilds the base hub's non-blank lines exactly and in order; every line of
/// a new split page is its title, its provenance line, a heading copy, or an inlined line; the
/// provenance line cites `matter-rs-server@<commit>` for a commit at which `hub_at(commit, hub)`
/// reads the hub as the base does; no page is deleted; no other page changes; and `index.md` loses
/// or changes no line. With `hubs`, only those hubs and their split pages are checked, apart from
/// deletions. Returns one violation per finding, naming the file and the fix.
fn wiki_split_violations(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    hubs: Option<&BTreeSet<String>>,
    hub_at: &dyn Fn(&str, &str) -> Option<String>,
) -> Vec<String> {
    let in_scope = |hub: &str| hubs.is_none_or(|hubs| hubs.contains(hub));
    let non_blank = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string)
            .collect()
    };
    let mut violations = Vec::new();

    for name in before.keys() {
        if !after.contains_key(name) {
            violations.push(format!(
                "{name}: deleted; a split keeps every page and replaces moved sections with stubs"
            ));
        }
    }

    let mut split_pages: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, text) in after {
        if before.contains_key(name) {
            continue;
        }
        match wiki_split_hub(text) {
            Some(hub) if before.contains_key(hub) => {
                split_pages.entry(hub).or_default().push(name);
            }
            Some(hub) if in_scope(hub) => violations.push(format!(
                "{name}: split from `{hub}`, which the base does not have"
            )),
            Some(_) => {}
            None if hubs.is_none() => violations.push(format!(
                "{name}: a new page that no hub was split into, such as a page of new entries; \
                 commit it apart from the split"
            )),
            None => {}
        }
    }

    for (name, old) in before {
        let Some(new) = after.get(name) else {
            continue;
        };
        if old != new
            && name != WIKI_INDEX
            && !split_pages.contains_key(name.as_str())
            && in_scope(name)
        {
            violations.push(format!(
                "{name}: changed although no page was split from it; commit other wiki edits apart \
                 from the split"
            ));
        }
    }

    for (&hub, pages) in &split_pages {
        if !in_scope(hub) {
            continue;
        }
        let old_lines: BTreeSet<&str> = before[hub].lines().collect();
        let mut consumed: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
        let mut rebuilt: Vec<String> = Vec::new();
        let mut heading: Option<&str> = None;
        for line in after[hub].lines() {
            if line.starts_with("## ") {
                heading = Some(line);
            }
            let linked: Vec<&str> = wiki_link_paths(line)
                .into_iter()
                .filter(|path| pages.contains(path))
                .collect();
            if let Some(heading) = heading
                && !linked.is_empty()
                && !old_lines.contains(line)
            {
                for page in linked {
                    let page_lines: Vec<&str> = after[page].lines().collect();
                    let used = consumed.entry(page).or_default();
                    used.insert(0);
                    let provenance = page_lines
                        .iter()
                        .skip(1)
                        .position(|line| !line.trim().is_empty())
                        .map_or(0, |position| position + 1);
                    used.insert(provenance);
                    let mut starts: Vec<usize> = page_lines
                        .iter()
                        .enumerate()
                        .filter(|(_, line)| **line == heading)
                        .map(|(position, _)| position)
                        .collect();
                    if starts.is_empty() {
                        // Only schedule and month pages hold a section without a heading copy.
                        if matches!(WikiPageName::parse(page), WikiPageName::Dated { .. }) {
                            violations.push(format!(
                                "{page}: holds lines of the section `{heading}` of `{hub}` without \
                                 a copy of its heading; a date page copies the heading above each \
                                 section's lines"
                            ));
                        }
                        starts.push(provenance);
                    }
                    for start in starts {
                        used.insert(start);
                        for (position, line) in page_lines.iter().enumerate().skip(start + 1) {
                            if line.starts_with("## ") {
                                break;
                            }
                            if !line.trim().is_empty() {
                                rebuilt.push((*line).to_string());
                                used.insert(position);
                            }
                        }
                    }
                }
                continue;
            }
            if !line.trim().is_empty() {
                rebuilt.push(line.to_string());
            }
        }

        let expected = non_blank(&before[hub]);
        if rebuilt != expected {
            let position = expected
                .iter()
                .zip(&rebuilt)
                .position(|(expected, rebuilt)| expected != rebuilt)
                .unwrap_or(expected.len().min(rebuilt.len()));
            let show = |lines: &[String]| {
                lines
                    .get(position)
                    .map_or_else(|| "(end of page)".to_string(), |line| wiki_excerpt(line))
            };
            violations.push(format!(
                "{hub}: inlining its split pages at their stubs gives `{}` where the base has `{}` \
                 (non-blank line {}); move lines verbatim and in order, each under its section's \
                 heading copy",
                show(&rebuilt),
                show(&expected),
                position + 1
            ));
        }

        for &page in pages {
            let page_lines: Vec<&str> = after[page].lines().collect();
            let used = consumed.get(page);
            let unused: Vec<usize> = page_lines
                .iter()
                .enumerate()
                .filter(|(position, line)| {
                    !line.trim().is_empty() && used.is_none_or(|used| !used.contains(position))
                })
                .map(|(position, _)| position)
                .collect();
            if let Some(&first) = unused.first() {
                violations.push(format!(
                    "{page}:{}: {} lines that no stub on `{hub}` inlines, from `{}`; a split page \
                     holds only its title, provenance line, heading copies, and moved lines",
                    first + 1,
                    unused.len(),
                    wiki_excerpt(page_lines[first])
                ));
            }
            let cites_base = cited_commits(wiki_provenance_line(&after[page]))
                .into_iter()
                .filter(|commit| commit.len() >= 7)
                .any(|commit| hub_at(commit, hub).as_deref() == Some(before[hub].as_str()));
            if !cites_base {
                violations.push(format!(
                    "{page}: its provenance line must cite `matter-rs-server@<commit>` for the \
                     commit the split was made over, at which `{hub}` reads as at the base"
                ));
            }
        }
    }

    if hubs.is_none()
        && let (Some(old), Some(new)) = (before.get(WIKI_INDEX), after.get(WIKI_INDEX))
    {
        let new_lines = non_blank(new);
        let mut next = 0;
        for line in non_blank(old) {
            match new_lines[next..]
                .iter()
                .position(|new_line| *new_line == line)
            {
                Some(position) => next += position + 1,
                None => {
                    violations.push(format!(
                        "{WIKI_INDEX}: the base line `{}` changed or was removed; a split only \
                         adds entries, nested under their hubs",
                        wiki_excerpt(&line)
                    ));
                    break;
                }
            }
        }
    }
    violations
}

#[test]
#[ignore = "run before committing a wiki split: WIKI_SPLIT_BASE names the base (default HEAD), \
            and WIKI_SPLIT_HUBS=<hub>,... limits the check to those hubs"]
fn schedule_1_wiki_split_is_verbatim() {
    let root = repo_root();
    let git = |args: &[&str]| -> Option<String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .expect("run git");
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).expect("git prints UTF-8"))
    };
    let base_name = std::env::var("WIKI_SPLIT_BASE").unwrap_or_else(|_| "HEAD".to_string());
    let base = git(&["rev-parse", "--verify", &format!("{base_name}^{{commit}}")])
        .unwrap_or_else(|| panic!("WIKI_SPLIT_BASE `{base_name}` names no commit"))
        .trim()
        .to_string();
    let listing = git(&["ls-tree", "--name-only", &format!("{base}:{WIKI_DIR}")])
        .expect("list the wiki pages at the base");
    let before: BTreeMap<String, String> = listing
        .lines()
        .filter(|name| name.ends_with(".md"))
        .map(|name| {
            let text = git(&["show", &format!("{base}:{WIKI_DIR}/{name}")])
                .unwrap_or_else(|| panic!("read `{WIKI_DIR}/{name}` at {base}"));
            (name.to_string(), text)
        })
        .collect();
    let after: BTreeMap<String, String> = wiki_pages(&root.join(WIKI_DIR)).into_iter().collect();
    let hubs: Option<BTreeSet<String>> = std::env::var("WIKI_SPLIT_HUBS").ok().map(|hubs| {
        hubs.split(',')
            .map(str::trim)
            .filter(|hub| !hub.is_empty())
            .map(str::to_string)
            .collect()
    });
    let hub_at = |commit: &str, hub: &str| git(&["show", &format!("{commit}:{WIKI_DIR}/{hub}")]);

    for (name, text) in &after {
        if !before.contains_key(name)
            && let Some(hub) = wiki_split_hub(text)
        {
            println!("{hub} -> {name} ({} bytes)", text.len());
        }
    }
    let violations = wiki_split_violations(&before, &after, hubs.as_ref(), &hub_at);
    assert!(
        violations.is_empty(),
        "Schedule 1 wiki split check against {base_name} ({base}) failed: inlining each new split \
         page at its stubs must rebuild every hub verbatim, and nothing else may change, as \
         {WIKI_SPLIT_TICKET} describes. Fix each:\n{}",
        violations.join("\n")
    );
}

/// A page of `size` bytes: `title`, then lines of `x`.
fn synthetic_wiki_page(title: &str, size: usize) -> String {
    let mut text = format!("{title}\n");
    while text.len() < size {
        let line = "x".repeat((size - text.len()).min(100));
        text.push_str(&line);
        if text.len() < size {
            text.push('\n');
        }
    }
    text
}

#[test]
fn bite_schedule_1_wiki_page_budget_names_each_page_over_the_budget_and_its_fix() {
    let split = |hub: &str, title: &str| {
        let mut text = format!(
            "# {title}\n\nOn 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved \
             verbatim from [Hub]({hub}) to keep each wiki page under the 20 KB single-read limit.\n"
        );
        text.push_str(&"x".repeat(20_001 - text.len()));
        text
    };
    // A page that holds only new entries names the hub it continues and claims no move.
    let continued = |hub: &str, title: &str| {
        let mut text = format!(
            "# {title}\n\nOn 2026-12-01, at `matter-rs-server@ac9937e`, this page continues the \
             `WaveIngest Log` of [Wiki Ingest Log]({hub}).\n"
        );
        text.push_str(&"x".repeat(20_001 - text.len()));
        text
    };
    let pages = vec![
        (
            "architecture-baseline-2026-11-10-1.md".to_string(),
            split(
                "architecture-baseline.md",
                "Architecture Baseline (2026-11-10, Part 1)",
            ),
        ),
        (
            "architecture-baseline-2026-11-10-2.md".to_string(),
            synthetic_wiki_page("# Architecture Baseline (2026-11-10, Part 2)", 300),
        ),
        (
            "architecture-baseline.md".to_string(),
            synthetic_wiki_page("# Architecture Baseline", 20_001),
        ),
        (
            "audit-2026-11-09.md".to_string(),
            synthetic_wiki_page("# Codebase Audit (2026-11-09)", 20_001),
        ),
        (
            "fleet-lessons.md".to_string(),
            format!("# Fleet Lessons\n{}", "\u{e9}".repeat(9_993)),
        ),
        (
            "index.md".to_string(),
            synthetic_wiki_page("# Index", 25_000),
        ),
        (
            "ingest-log-2026-12.md".to_string(),
            continued("ingest-log.md", "Wiki Ingest Log (2026-12)"),
        ),
        (
            "ingest-log.md".to_string(),
            synthetic_wiki_page("# Wiki Ingest Log", 20_001),
        ),
        (
            "schedule-6-upstream-drift.md".to_string(),
            split(
                "schedules.md",
                "Schedule 6: Upstream Drift and Coordination Watch",
            ),
        ),
        (
            "schedules.md".to_string(),
            synthetic_wiki_page("# Chief-of-Staff Schedules", 20_001),
        ),
        (
            "user-preferences.md".to_string(),
            synthetic_wiki_page("# User Preferences", 20_000),
        ),
    ];
    // Bytes, not characters: 16 bytes of title line and 9,993 two-byte characters.
    assert_eq!(pages[4].1.len(), 20_002);
    assert_eq!(pages[10].1.len(), 20_000);

    let parts = "pages over 16000 bytes continue on parts `-1`, `-2`, and on";
    assert_eq!(
        wiki_page_budget_violations(&pages),
        [
            "architecture-baseline-2026-11-10-1.md: 20001 bytes, 1 over the 20000-byte budget; \
             continue this page on `architecture-baseline-2026-11-10-3.md`, nested under \
             `architecture-baseline.md` in `index.md`"
                .to_string(),
            format!(
                "architecture-baseline.md: 20001 bytes, 1 over the 20000-byte budget; move its \
                 `## ` sections whole to `architecture-baseline-<YYYY-MM-DD>.md` by section date, \
                 with a dated stub under each heading; {parts}, and each new page nests under \
                 `architecture-baseline.md` in `index.md`"
            ),
            format!(
                "audit-2026-11-09.md: 20001 bytes, 1 over the 20000-byte budget; keep its \
                 own-date sections that fit and move the others whole to `audit-<YYYY-MM-DD>.md` \
                 by section date, with a dated stub under each heading; {parts}, and each new page \
                 nests under `audit-2026-11-09.md` in `index.md`"
            ),
            format!(
                "fleet-lessons.md: 20002 bytes, 2 over the 20000-byte budget; move its `## ` \
                 sections whole to `fleet-lessons-<YYYY-MM-DD>.md` by section date, with a dated \
                 stub under each heading; {parts}, and each new page nests under \
                 `fleet-lessons.md` in `index.md`"
            ),
            "index.md: 25000 bytes, 5000 over the 20000-byte budget; keep each page's entry to one \
             line, with dated history in `ingest-log.md`"
                .to_string(),
            "ingest-log-2026-12.md: 20001 bytes, 1 over the 20000-byte budget; continue this page \
             on `ingest-log-2026-12-2.md`, nested under `ingest-log.md` in `index.md`"
                .to_string(),
            format!(
                "ingest-log.md: 20001 bytes, 1 over the 20000-byte budget; move its `WaveIngest \
                 Log` entries to month pages, `ingest-log-<YYYY-MM>.md`, with a dated stub under \
                 the heading; {parts}, and each new page nests under `ingest-log.md` in `index.md`"
            ),
            "schedule-6-upstream-drift.md: 20001 bytes, 1 over the 20000-byte budget; continue \
             this page on `schedule-6-upstream-drift-2.md`, nested under `schedules.md` in \
             `index.md`"
                .to_string(),
            format!(
                "schedules.md: 20001 bytes, 1 over the 20000-byte budget; move each schedule whole \
                 to its page, `schedule-<N>-<slug>.md`, with a dated stub that names its cadence \
                 under its heading; {parts}, and each new page nests under `schedules.md` in \
                 `index.md`"
            ),
        ]
    );
}

#[test]
fn bite_schedule_1_wiki_page_budget_accepts_pages_within_the_budget() {
    let pages = vec![
        (
            "index.md".to_string(),
            synthetic_wiki_page("# Index", WIKI_PAGE_BUDGET_BYTES),
        ),
        (
            "schedules.md".to_string(),
            synthetic_wiki_page("# Chief-of-Staff Schedules", 7_398),
        ),
        (
            "user-preferences.md".to_string(),
            format!("# User Preferences\n{}", "\u{e9}".repeat(9_990)),
        ),
    ];
    assert_eq!(pages[2].1.len(), 19_999);
    assert_eq!(wiki_page_budget_violations(&pages), Vec::<String>::new());
}

/// A small wiki at a base commit, `aaaaaaa`, before a split: an index, a page of two dated
/// sections, a page split into dated parts, and one schedule, as ticket 46 splits them.
fn synthetic_wiki_split_base() -> BTreeMap<String, String> {
    [
        (
            "index.md",
            "# Wiki Index\n\n## Pages\n\n\
             - [Lessons](lessons.md) - On 2026-11-10, established at `matter-rs-server@aaaaaaa`.\n\
             - [Chief-of-Staff Schedules](schedules.md) - On 2026-11-10, established at \
             `matter-rs-server@aaaaaaa`.\n\
             - [Kept](kept.md) - On 2026-11-10, established at `matter-rs-server@aaaaaaa`.\n",
        ),
        (
            "kept.md",
            "# Kept\n\nOn 2026-11-10, at `matter-rs-server@aaaaaaa`, this page stays whole.\n",
        ),
        (
            "lessons.md",
            "# Lessons\n\nOn 2026-11-09, at `matter-rs-server@aaaaaaa`, this page began.\n\n\
             ## Setup\n\n\
             - On 2026-11-09, setup one at `matter-rs-server@aaaaaaa`.\n\
             - On 2026-11-09, setup two at `matter-rs-server@aaaaaaa`.\n\n\
             ## Setup Review\n\n\
             - On 2026-11-09, review at `matter-rs-server@aaaaaaa`.\n\n\
             ## Wave 2\n\n\
             - On 2026-11-10, wave one at `matter-rs-server@aaaaaaa`.\n\
             \x20 - On 2026-11-10, wave two at `matter-rs-server@aaaaaaa`.\n",
        ),
        (
            "schedules.md",
            "# Chief-of-Staff Schedules\n\nOn 2026-11-09, at `matter-rs-server@aaaaaaa`, schedules \
             began.\n\n\
             ## 1. Schedule 1: Wiki Lint & Link Check\n\n\
             - **Cadence**: On 2026-11-09, established at `matter-rs-server@aaaaaaa` to run \
             weekly.\n\
             - **Scope**: On 2026-11-09, established at `matter-rs-server@aaaaaaa`:\n\
             \x20 - On 2026-11-10, run one at `matter-rs-server@aaaaaaa`.\n",
        ),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect()
}

/// The wiki of `synthetic_wiki_split_base` after a verbatim split over `aaaaaaa`: `lessons.md`
/// keeps stubs for a 2026-11-09 page with two sections and a 2026-11-10 section across two parts,
/// and `schedules.md` keeps a stub for the schedule's page.
fn synthetic_wiki_split_after() -> BTreeMap<String, String> {
    let provenance = |sections: &str, hub_title: &str, hub: &str| {
        format!(
            "On 2026-11-11, as of `matter-rs-server@aaaaaaa`, {sections} moved verbatim from \
             [{hub_title}]({hub}) to keep each wiki page under the 20 KB single-read limit."
        )
    };
    [
        (
            "index.md".to_string(),
            "# Wiki Index\n\n## Pages\n\n\
             - [Lessons](lessons.md) - On 2026-11-10, established at `matter-rs-server@aaaaaaa`.\n\
             \x20 - [Lessons (2026-11-09)](lessons-2026-11-09.md) - On 2026-11-11, split out over \
             base `matter-rs-server@aaaaaaa` to hold the setup.\n\
             \x20 - [Lessons (2026-11-10, Part 1)](lessons-2026-11-10-1.md) - On 2026-11-11, split \
             out over base `matter-rs-server@aaaaaaa` to hold wave one.\n\
             \x20 - [Lessons (2026-11-10, Part 2)](lessons-2026-11-10-2.md) - On 2026-11-11, split \
             out over base `matter-rs-server@aaaaaaa` to hold wave two.\n\
             - [Chief-of-Staff Schedules](schedules.md) - On 2026-11-10, established at \
             `matter-rs-server@aaaaaaa`.\n\
             \x20 - [Schedule 1: Wiki Lint & Link Check](schedule-1-wiki-lint.md) - On 2026-11-11, \
             split out over base `matter-rs-server@aaaaaaa` to hold its run log.\n\
             - [Kept](kept.md) - On 2026-11-10, established at `matter-rs-server@aaaaaaa`.\n"
                .to_string(),
        ),
        (
            "kept.md".to_string(),
            "# Kept\n\nOn 2026-11-10, at `matter-rs-server@aaaaaaa`, this page stays whole.\n"
                .to_string(),
        ),
        (
            "lessons.md".to_string(),
            "# Lessons\n\nOn 2026-11-09, at `matter-rs-server@aaaaaaa`, this page began.\n\n\
             ## Setup\n\n\
             On 2026-11-11, as of `matter-rs-server@aaaaaaa`, this section moved verbatim to \
             [Lessons (2026-11-09)](lessons-2026-11-09.md).\n\n\
             ## Setup Review\n\n\
             On 2026-11-11, as of `matter-rs-server@aaaaaaa`, this section moved verbatim to \
             [Lessons (2026-11-09)](lessons-2026-11-09.md).\n\n\
             ## Wave 2\n\n\
             On 2026-11-11, as of `matter-rs-server@aaaaaaa`, this section moved verbatim, in \
             order, to [Lessons (2026-11-10, Part 1)](lessons-2026-11-10-1.md) and [Lessons \
             (2026-11-10, Part 2)](lessons-2026-11-10-2.md).\n"
                .to_string(),
        ),
        (
            "lessons-2026-11-09.md".to_string(),
            format!(
                "# Lessons (2026-11-09)\n\n{}\n\n\
                 ## Setup\n\n\
                 - On 2026-11-09, setup one at `matter-rs-server@aaaaaaa`.\n\
                 - On 2026-11-09, setup two at `matter-rs-server@aaaaaaa`.\n\n\
                 ## Setup Review\n\n\
                 - On 2026-11-09, review at `matter-rs-server@aaaaaaa`.\n",
                provenance("these sections", "Lessons", "lessons.md")
            ),
        ),
        (
            "lessons-2026-11-10-1.md".to_string(),
            format!(
                "# Lessons (2026-11-10, Part 1)\n\n{}\n\n\
                 ## Wave 2\n\n\
                 - On 2026-11-10, wave one at `matter-rs-server@aaaaaaa`.\n",
                provenance("this section", "Lessons", "lessons.md")
            ),
        ),
        (
            "lessons-2026-11-10-2.md".to_string(),
            format!(
                "# Lessons (2026-11-10, Part 2)\n\n{}\n\n\
                 ## Wave 2\n\n\
                 \x20 - On 2026-11-10, wave two at `matter-rs-server@aaaaaaa`.\n",
                provenance("this section", "Lessons", "lessons.md")
            ),
        ),
        (
            "schedule-1-wiki-lint.md".to_string(),
            format!(
                "# Schedule 1: Wiki Lint & Link Check\n\n{}\n\n\
                 - **Cadence**: On 2026-11-09, established at `matter-rs-server@aaaaaaa` to run \
                 weekly.\n\
                 - **Scope**: On 2026-11-09, established at `matter-rs-server@aaaaaaa`:\n\
                 \x20 - On 2026-11-10, run one at `matter-rs-server@aaaaaaa`.\n",
                provenance(
                    "this section",
                    "Chief-of-Staff Schedules",
                    "schedules.md"
                )
            ),
        ),
        (
            "schedules.md".to_string(),
            "# Chief-of-Staff Schedules\n\nOn 2026-11-09, at `matter-rs-server@aaaaaaa`, schedules \
             began.\n\n\
             ## 1. Schedule 1: Wiki Lint & Link Check\n\n\
             On 2026-11-11, as of `matter-rs-server@aaaaaaa`, this schedule (cadence: weekly) \
             moved verbatim, with its amendments and run log, to [Schedule 1: Wiki Lint & Link \
             Check](schedule-1-wiki-lint.md).\n"
                .to_string(),
        ),
    ]
    .into_iter()
    .collect()
}

/// `hub` as `synthetic_wiki_split_base` has it at `aaaaaaa`, and as a different page at `bbbbbbb`.
fn synthetic_wiki_hub_at(commit: &str, hub: &str) -> Option<String> {
    match commit {
        "aaaaaaa" => synthetic_wiki_split_base().remove(hub),
        "bbbbbbb" => Some(format!("# {hub} before the base\n")),
        _ => None,
    }
}

#[test]
fn bite_schedule_1_wiki_split_check_accepts_a_verbatim_split() {
    let before = synthetic_wiki_split_base();
    let after = synthetic_wiki_split_after();
    assert_eq!(
        wiki_split_violations(&before, &after, None, &synthetic_wiki_hub_at),
        Vec::<String>::new()
    );
    // Unchanged pages pass, and so do pages left for later when the check names its hubs.
    assert_eq!(
        wiki_split_violations(&before, &before, None, &synthetic_wiki_hub_at),
        Vec::<String>::new()
    );
    let mut later = after.clone();
    later.insert(
        "lessons.md".to_string(),
        after["lessons.md"].replace("this page began", "this page started"),
    );
    let schedules_only = BTreeSet::from(["schedules.md".to_string()]);
    assert_eq!(
        wiki_split_violations(
            &before,
            &later,
            Some(&schedules_only),
            &synthetic_wiki_hub_at
        ),
        Vec::<String>::new()
    );
}

#[test]
fn bite_schedule_1_wiki_split_check_names_edits_losses_and_inventions() {
    let before = synthetic_wiki_split_base();
    let check = |edit: &dyn Fn(&mut BTreeMap<String, String>)| {
        let mut after = synthetic_wiki_split_after();
        edit(&mut after);
        wiki_split_violations(&before, &after, None, &synthetic_wiki_hub_at)
    };
    let replace = |page: &str, from: &str, to: &str| {
        let (page, from, to) = (page.to_string(), from.to_string(), to.to_string());
        move |after: &mut BTreeMap<String, String>| {
            let text = after[&page].replacen(&from, &to, 1);
            assert_ne!(text, after[&page], "`{from}` must occur in {page}");
            after.insert(page.clone(), text);
        }
    };
    let lessons_differ = |found: &str, expected: &str, line: usize| {
        format!(
            "lessons.md: inlining its split pages at their stubs gives `{found}` where the base \
             has `{expected}` (non-blank line {line}); move lines verbatim and in order, each \
             under its section's heading copy"
        )
    };
    let setup_one = "- On 2026-11-09, setup one at `matter-rs-server@aaaaaaa`.";
    let setup_two = "- On 2026-11-09, setup two at `matter-rs-server@aaaaaaa`.";

    // A changed character.
    assert_eq!(
        check(&replace("lessons-2026-11-09.md", "setup one", "setup 1")),
        [lessons_differ(
            "- On 2026-11-09, setup 1 at `matter-rs-server@aaaaaaa`.",
            setup_one,
            4
        )]
    );
    // A dropped line, a duplicated line, and two reordered lines.
    let line = |text: &str| format!("{text}\n");
    assert_eq!(
        check(&replace("lessons-2026-11-09.md", &line(setup_two), "")),
        [lessons_differ("## Setup Review", setup_two, 5)]
    );
    assert_eq!(
        check(&replace(
            "lessons-2026-11-09.md",
            &line(setup_two),
            &format!("{setup_two}\n{setup_two}\n")
        )),
        [lessons_differ(setup_two, "## Setup Review", 6)]
    );
    assert_eq!(
        check(&replace(
            "lessons-2026-11-09.md",
            &format!("{setup_one}\n{setup_two}"),
            &format!("{setup_two}\n{setup_one}")
        )),
        [lessons_differ(setup_two, setup_one, 4)]
    );
    // A line under the wrong heading copy, and a missing heading copy.
    assert_eq!(
        check(&replace(
            "lessons-2026-11-09.md",
            &format!("{setup_two}\n\n## Setup Review\n\n"),
            &format!("\n## Setup Review\n\n{setup_two}\n")
        )),
        [lessons_differ("## Setup Review", setup_two, 5)]
    );
    assert_eq!(
        check(&replace("lessons-2026-11-10-2.md", "## Wave 2\n\n", "")),
        [
            "lessons-2026-11-10-2.md: holds lines of the section `## Wave 2` of `lessons.md` \
             without a copy of its heading; a date page copies the heading above each section's \
             lines"
        ]
    );
    // An edited hub line, an invented line, and a removed stub.
    assert_eq!(
        check(&replace(
            "lessons.md",
            "this page began",
            "this page started"
        )),
        [lessons_differ(
            "On 2026-11-09, at `matter-rs-server@aaaaaaa`, this page started.",
            "On 2026-11-09, at `matter-rs-server@aaaaaaa`, this page began.",
            2
        )]
    );
    assert_eq!(
        check(&replace(
            "schedule-1-wiki-lint.md",
            "run one",
            "run one at `matter-rs-server@aaaaaaa`.\n  - On 2026-11-10, run two"
        )),
        [
            "schedules.md: inlining its split pages at their stubs gives `- On 2026-11-10, run \
             two at `matter-rs-server@aaaaaaa`.` where the base has `(end of page)` (non-blank \
             line 7); move lines verbatim and in order, each under its section's heading copy"
        ]
    );
    let stub = "On 2026-11-11, as of `matter-rs-server@aaaaaaa`, this section moved verbatim to \
                [Lessons (2026-11-09)](lessons-2026-11-09.md).\n\n## Setup Review";
    assert_eq!(
        check(&replace("lessons.md", stub, "## Setup Review")),
        [
            lessons_differ("## Setup Review", setup_one, 4),
            "lessons-2026-11-09.md:5: 3 lines that no stub on `lessons.md` inlines, from \
             `## Setup`; a split page holds only its title, provenance line, heading copies, and \
             moved lines"
                .to_string(),
        ]
    );
    // A changed index line, a deleted page, a provenance line that cites another commit, an edit
    // to a page that was not split, and a new page that no hub was split into.
    assert_eq!(
        check(&replace("index.md", "## Pages", "## All Pages")),
        [
            "index.md: the base line `## Pages` changed or was removed; a split only adds \
             entries, nested under their hubs"
        ]
    );
    assert_eq!(
        check(&|after| {
            after.remove("kept.md");
        }),
        ["kept.md: deleted; a split keeps every page and replaces moved sections with stubs"]
    );
    assert_eq!(
        check(&replace(
            "lessons-2026-11-10-1.md",
            "as of `matter-rs-server@aaaaaaa`",
            "as of `matter-rs-server@bbbbbbb`"
        )),
        [
            "lessons-2026-11-10-1.md: its provenance line must cite `matter-rs-server@<commit>` \
             for the commit the split was made over, at which `lessons.md` reads as at the base"
        ]
    );
    assert_eq!(
        check(&replace("kept.md", "stays whole", "stays")),
        [
            "kept.md: changed although no page was split from it; commit other wiki edits apart \
             from the split"
        ]
    );
    assert_eq!(
        check(&|after| {
            after.insert(
                "extra.md".to_string(),
                "# Extra\n\nOn 2026-11-11, at `matter-rs-server@aaaaaaa`, a new page.\n"
                    .to_string(),
            );
        }),
        [
            "extra.md: a new page that no hub was split into, such as a page of new entries; \
             commit it apart from the split"
        ]
    );
    assert_eq!(
        check(&|after| {
            after.insert(
                "gone-2026-11-10.md".to_string(),
                "# Gone (2026-11-10)\n\nOn 2026-11-11, as of `matter-rs-server@aaaaaaa`, this \
                 section moved verbatim from [Gone](gone.md) to keep each wiki page under the 20 \
                 KB single-read limit.\n"
                    .to_string(),
            );
        }),
        ["gone-2026-11-10.md: split from `gone.md`, which the base does not have"]
    );
}

#[test]
fn bite_schedule_1_wiki_split_page_check_accepts_split_pages_of_each_kind() {
    let mut pages: Vec<(String, String)> = synthetic_wiki_split_after().into_iter().collect();
    // An audit page keeps its own-date sections; its overflow and later dates go to its peers.
    let audit_split = |title: &str| {
        format!(
            "# {title}\n\nOn 2026-11-11, as of `matter-rs-server@aaaaaaa`, this section moved \
             verbatim from [Codebase Audit (2026-11-09)](audit-2026-11-09.md) to keep each wiki \
             page under the 20 KB single-read limit.\n"
        )
    };
    pages.extend([
        (
            "audit-2026-11-09.md".to_string(),
            "# Codebase Audit (2026-11-09)\n\nOn 2026-11-09, at `matter-rs-server@aaaaaaa`, an \
             audit ran; see [Part 2](audit-2026-11-09-2.md) and [2026-11-10, Part \
             1](audit-2026-11-10-1.md).\n"
                .to_string(),
        ),
        (
            "audit-2026-11-09-2.md".to_string(),
            audit_split("Codebase Audit (2026-11-09, Part 2)"),
        ),
        (
            "audit-2026-11-10-1.md".to_string(),
            audit_split("Codebase Audit (2026-11-10, Part 1)"),
        ),
        (
            "ingest-log.md".to_string(),
            "# Wiki Ingest Log\n\nOn 2026-11-09, at `matter-rs-server@aaaaaaa`, the log began: \
             [Wiki Ingest Log (2026-11, Part 1)](ingest-log-2026-11-1.md).\n"
                .to_string(),
        ),
        (
            "ingest-log-2026-11-1.md".to_string(),
            "# Wiki Ingest Log (2026-11, Part 1)\n\nOn 2026-11-11, as of \
             `matter-rs-server@aaaaaaa`, these `WaveIngest Log` entries moved verbatim from [Wiki \
             Ingest Log](ingest-log.md) to keep each wiki page under the 20 KB single-read limit.\n"
                .to_string(),
        ),
    ]);
    let index = pages
        .iter_mut()
        .find(|(name, _)| name == WIKI_INDEX)
        .expect("the bite wiki has an index");
    index.1.push_str(
        "- [Codebase Audit (2026-11-09)](audit-2026-11-09.md) - On 2026-11-09, at \
         `matter-rs-server@aaaaaaa`.\n\
         \x20 - [Codebase Audit (2026-11-09, Part 2)](audit-2026-11-09-2.md) - On 2026-11-11, at \
         `matter-rs-server@aaaaaaa`.\n\
         \x20 - [Codebase Audit (2026-11-10, Part 1)](audit-2026-11-10-1.md) - On 2026-11-11, at \
         `matter-rs-server@aaaaaaa`.\n\
         - [Wiki Ingest Log](ingest-log.md) - On 2026-11-09, at `matter-rs-server@aaaaaaa`.\n\
         \x20 - [Wiki Ingest Log (2026-11, Part 1)](ingest-log-2026-11-1.md) - On 2026-11-11, at \
         `matter-rs-server@aaaaaaa`.\n",
    );
    pages.sort();
    assert_eq!(wiki_split_page_violations(&pages), Vec::<String>::new());
}

#[test]
fn bite_schedule_1_wiki_split_page_check_names_unhung_and_misnamed_split_pages() {
    let mut pages = synthetic_wiki_split_after();
    let edit = |pages: &mut BTreeMap<String, String>, page: &str, from: &str, to: &str| {
        let text = pages[page].replacen(from, to, 1);
        assert_ne!(text, pages[page], "`{from}` must occur in {page}");
        pages.insert(page.to_string(), text);
    };
    // The hub links only the first part of its 2026-11-10 section.
    edit(
        &mut pages,
        "lessons.md",
        " and [Lessons (2026-11-10, Part 2)](lessons-2026-11-10-2.md)",
        "",
    );
    // A title that does not match the name, and a schedule page that names its schedule wrong.
    edit(
        &mut pages,
        "lessons-2026-11-10-1.md",
        "# Lessons (2026-11-10, Part 1)",
        "# Lessons (2026-11-10)",
    );
    edit(
        &mut pages,
        "schedule-1-wiki-lint.md",
        "# Schedule 1: Wiki Lint & Link Check",
        "# Schedule 1: Wiki Lint",
    );
    // Index entries at the top level, under the wrong hub, and missing.
    edit(
        &mut pages,
        "index.md",
        "  - [Lessons (2026-11-10, Part 2)]",
        "- [Lessons (2026-11-10, Part 2)]",
    );
    edit(
        &mut pages,
        "index.md",
        "  - [Schedule 1: Wiki Lint & Link Check](schedule-1-wiki-lint.md) - On 2026-11-11, split \
         out over base `matter-rs-server@aaaaaaa` to hold its run log.\n",
        "",
    );
    let index = format!(
        "{}  - [Schedule 1: Wiki Lint & Link Check](schedule-1-wiki-lint.md) - On 2026-11-11, at \
         `matter-rs-server@aaaaaaa`.\n",
        pages["index.md"]
    );
    pages.insert("index.md".to_string(), index);
    // A page split from a hub that does not exist; pages named after `lessons.md` that neither
    // link it as the hub they continue nor say that they moved verbatim from it, one claiming a
    // move without saying from where and one naming another hub; and a schedule page for a
    // schedule that `schedules.md` does not have.
    pages.insert(
        "gone-2026-11-10.md".to_string(),
        "# Gone (2026-11-10)\n\nOn 2026-11-11, as of `matter-rs-server@aaaaaaa`, this section \
         moved verbatim from [Gone](gone.md) to keep each wiki page under the 20 KB single-read \
         limit.\n"
            .to_string(),
    );
    pages.insert(
        "lessons-2026-11-12.md".to_string(),
        "# Lessons (2026-11-12)\n\nOn 2026-11-12, at `matter-rs-server@aaaaaaa`, a new day.\n"
            .to_string(),
    );
    pages.insert(
        "lessons-2026-11-13.md".to_string(),
        "# Lessons (2026-11-13)\n\nOn 2026-11-13, at `matter-rs-server@aaaaaaa`, these entries \
         moved verbatim to keep the page small.\n"
            .to_string(),
    );
    pages.insert(
        "lessons-2026-11-14.md".to_string(),
        "# Lessons (2026-11-14)\n\nOn 2026-11-14, as of `matter-rs-server@aaaaaaa`, this section \
         moved verbatim from [Kept](kept.md) to keep each wiki page under the 20 KB single-read \
         limit.\n"
            .to_string(),
    );
    pages.insert(
        "schedule-7-extra.md".to_string(),
        "# Schedule 7: Extra\n\nOn 2026-11-11, as of `matter-rs-server@aaaaaaa`, this section \
         moved verbatim from [Chief-of-Staff Schedules](schedules.md) to keep each wiki page \
         under the 20 KB single-read limit.\n"
            .to_string(),
    );

    let pages: Vec<(String, String)> = pages.into_iter().collect();
    assert_eq!(
        wiki_split_page_violations(&pages),
        [
            "gone-2026-11-10.md: its provenance line names `gone.md`, which is no page in \
             `.scratch/wiki/`",
            "gone-2026-11-10.md: `index.md` does not list it; nest its entry under the entry of \
             `gone.md`",
            "lessons-2026-11-10-1.md: title `# Lessons (2026-11-10)` must end with `(2026-11-10, \
             Part 1)`, as the page's name does",
            "lessons-2026-11-10-2.md: `lessons.md` does not link it; leave a dated stub that links \
             it under the heading of each section that moved here",
            "lessons-2026-11-10-2.md: `index.md` lists it at the top level; nest its entry under \
             the entry of `lessons.md`",
            "lessons-2026-11-12.md: named as a page of `lessons.md`, but its first line after the \
             title neither says that it moved verbatim from `lessons.md` nor links `lessons.md` as \
             the hub that it continues",
            "lessons-2026-11-12.md: `index.md` does not list it; nest its entry under the entry of \
             `lessons.md`",
            "lessons-2026-11-13.md: its first line after the title claims a move but does not say \
             that it moved verbatim from `lessons.md`; a page that holds only new entries claims \
             no move",
            "lessons-2026-11-13.md: `index.md` does not list it; nest its entry under the entry of \
             `lessons.md`",
            "lessons-2026-11-14.md: named as a page of `lessons.md`, but its first line after the \
             title says that it moved verbatim from `kept.md`",
            "lessons-2026-11-14.md: `kept.md` does not link it; leave a dated stub that links it \
             under the heading of each section that moved here",
            "lessons-2026-11-14.md: `index.md` does not list it; nest its entry under the entry of \
             `kept.md`",
            "schedule-1-wiki-lint.md: title `# Schedule 1: Wiki Lint` must read `# Schedule 1: \
             Wiki Lint & Link Check`, as the heading of Schedule 1 in `schedules.md` names it",
            "schedule-1-wiki-lint.md: `index.md` nests it under `kept.md`; nest it under the entry \
             of `schedules.md`",
            "schedule-7-extra.md: `schedules.md` has no heading `## 7. Schedule 7: <name>` for \
             this schedule page",
            "schedule-7-extra.md: `schedules.md` does not link it; leave a dated stub that links \
             it under the heading of each section that moved here",
            "schedule-7-extra.md: `index.md` does not list it; nest its entry under the entry of \
             `schedules.md`",
        ]
    );
}

#[test]
fn bite_schedule_1_wiki_split_page_check_accepts_pages_that_continue_their_hub() {
    let mut pages = synthetic_wiki_split_after();
    // A new month and a new part hold only new entries: each dated introduction links the hub that
    // the page's name extends and claims no move, and the hub need not link the page.
    pages.insert(
        "ingest-log.md".to_string(),
        "# Wiki Ingest Log\n\nOn 2026-11-09, at `matter-rs-server@aaaaaaa`, the log began.\n"
            .to_string(),
    );
    pages.insert(
        "ingest-log-2026-12.md".to_string(),
        "# Wiki Ingest Log (2026-12)\n\nOn 2026-12-01, at `matter-rs-server@aaaaaaa`, this page \
         continues the `WaveIngest Log` of [Wiki Ingest Log](ingest-log.md) with the entries of \
         2026-12.\n\nOn 2026-12-01, at `matter-rs-server@aaaaaaa`, a wave landed.\n"
            .to_string(),
    );
    pages.insert(
        "schedule-1-wiki-lint-2.md".to_string(),
        "# Schedule 1: Wiki Lint & Link Check (Part 2)\n\nOn 2026-12-01, at \
         `matter-rs-server@aaaaaaa`, this page continues Schedule 1 of [Chief-of-Staff \
         Schedules](schedules.md) after [Part 1](schedule-1-wiki-lint.md).\n\n- On 2026-12-01, \
         run two at `matter-rs-server@aaaaaaa`.\n"
            .to_string(),
    );
    let index = pages["index.md"].replacen(
        "- [Kept](kept.md)",
        "  - [Schedule 1: Wiki Lint & Link Check (Part 2)](schedule-1-wiki-lint-2.md) - On \
         2026-12-01, at `matter-rs-server@aaaaaaa`, for later runs.\n- [Kept](kept.md)",
        1,
    ) + "- [Wiki Ingest Log](ingest-log.md) - On 2026-11-09, at `matter-rs-server@aaaaaaa`.\n\
         \x20 - [Wiki Ingest Log (2026-12)](ingest-log-2026-12.md) - On 2026-12-01, at \
         `matter-rs-server@aaaaaaa`.\n";
    pages.insert("index.md".to_string(), index);

    let pages: Vec<(String, String)> = pages.into_iter().collect();
    assert_eq!(wiki_split_page_violations(&pages), Vec::<String>::new());
}

#[test]
fn bite_schedule_1_wiki_split_page_check_limits_nested_index_entries_to_200_characters() {
    let mut pages = synthetic_wiki_split_after();
    let entry = |title: &str, target: &str, length: usize| {
        let head = format!(
            "  - [{title}]({target}) - On 2026-11-11, at `matter-rs-server@aaaaaaa`, to hold "
        );
        format!("{head}{}.", "x".repeat(length - head.len() - 1))
    };
    let mut index = String::new();
    for line in pages["index.md"].lines() {
        let line = if line.contains("(lessons-2026-11-09.md)") {
            entry("Lessons (2026-11-09)", "lessons-2026-11-09.md", 200)
        } else if line.contains("(lessons-2026-11-10-1.md)") {
            entry(
                "Lessons (2026-11-10, Part 1)",
                "lessons-2026-11-10-1.md",
                201,
            )
        } else {
            line.to_string()
        };
        index.push_str(&line);
        index.push('\n');
    }
    pages.insert("index.md".to_string(), index);

    let pages: Vec<(String, String)> = pages.into_iter().collect();
    assert_eq!(
        wiki_split_page_violations(&pages),
        [
            "index.md:7: the entry of `lessons-2026-11-10-1.md`, nested under its hub, takes 201 \
             characters; keep it within 200 with a shorter link title or summary"
        ]
    );
}

#[test]
fn bite_schedule_1_wiki_split_page_check_fails_loudly_without_an_index() {
    let pages: Vec<(String, String)> = synthetic_wiki_split_after()
        .into_iter()
        .filter(|(name, _)| name != WIKI_INDEX)
        .collect();
    assert_eq!(
        wiki_split_page_violations(&pages),
        ["index.md: missing, so no split page can be nested under its hub"]
    );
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

// ============================================================================
// Docs cite only existing Rust items (Schedule 1, ticket 45)
// ============================================================================

/// The guides whose backticked Rust names must resolve, besides every `docs/adr/*.md`.
const DOCS_CITING_RUST_ITEMS: [&str; 2] = ["AGENTS.md", "CODING_STANDARDS.md"];

/// This guardrail's path, which the fix hints and the `NON_ITEM_NAMES` violations name.
const DOCS_CITE_GUARDRAIL_PATH: &str = "crates/rs-matter-ws-client/tests/repo_guardrails.rs";

/// Crates that every Rust program can name without a dependency.
const SYSROOT_CRATES: [&str; 3] = ["std", "core", "alloc"];

/// Rust's primitive types, whose associated items (`f32::from_bits`) belong to the language.
const PRIMITIVE_TYPES: [&str; 17] = [
    "bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64",
    "u128", "usize", "f32", "f64",
];

/// Why the documents may cite a name that no Rust source of the workspace or upstream declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NonItemRule {
    /// A std or third-party Rust item cited without its crate path: its items are out of scope.
    ExternalRustItem,
    /// Rust syntax, a rustc or Clippy lint or lint namespace, or a rustfmt key: language and tools.
    Toolchain,
    /// An environment variable that no production source reads, so no data name admits it.
    EnvironmentVariable,
    /// A Matter specification name that the Cluster Codec Registry does not spell as data.
    MatterSpecification,
    /// A name that another Matter implementation gives its own item, cited where the documents
    /// compare behavior with it.
    ReferenceImplementation,
    /// An operating system API name.
    OperatingSystem,
}

/// A name that the documents may cite although no Rust source of the workspace or upstream
/// declares it: the rule that admits it, its origin, and the line of this file that declares the
/// entry, which the violation for an entry that admits no citation names.
#[derive(Debug, Clone, Copy)]
struct NonItemName {
    name: &'static str,
    rule: NonItemRule,
    origin: &'static str,
    line: u32,
}

/// A [`NonItemName`] that records the line of its own invocation.
macro_rules! non_item_name {
    ($name:expr, $rule:ident, $origin:expr $(,)?) => {
        NonItemName {
            name: $name,
            rule: NonItemRule::$rule,
            origin: $origin,
            line: line!(),
        }
    };
}

/// Names that the documents cite although no Rust source of the workspace or upstream declares
/// them, each with the rule that admits it and its origin. An entry also admits the paths that
/// start with it (`File::try_lock`). An entry that admits no citation fails the check, as a marked
/// name that resolves again does, so entries cannot outlive their citations.
const NON_ITEM_NAMES: [NonItemName; 34] = [
    non_item_name!("Client", ExternalRustItem, "reqwest::Client"),
    non_item_name!("ClientBuilder", ExternalRustItem, "reqwest::ClientBuilder"),
    non_item_name!(
        "CryptoProvider",
        ExternalRustItem,
        "rustls::crypto::CryptoProvider"
    ),
    non_item_name!("File", ExternalRustItem, "std::fs::File"),
    non_item_name!("FileType", ExternalRustItem, "std::fs::FileType"),
    non_item_name!("RwLock", ExternalRustItem, "std::sync::RwLock"),
    non_item_name!(
        "install_default",
        ExternalRustItem,
        "rustls::crypto::CryptoProvider::install_default"
    ),
    non_item_name!("io", ExternalRustItem, "std::io"),
    non_item_name!("remove_file", ExternalRustItem, "std::fs::remove_file"),
    non_item_name!(
        "symlink_metadata",
        ExternalRustItem,
        "std::fs::symlink_metadata"
    ),
    non_item_name!(
        "tls_certs_merge",
        ExternalRustItem,
        "reqwest::ClientBuilder::tls_certs_merge"
    ),
    non_item_name!(
        "tls_certs_only",
        ExternalRustItem,
        "reqwest::ClientBuilder::tls_certs_only"
    ),
    non_item_name!(
        "clippy",
        Toolchain,
        "Clippy lint namespace, as in `clippy::unwrap_used`"
    ),
    // Assembled with `concat!`, as the Edition 2024 hygiene check of this file assembles its needle.
    non_item_name!(
        concat!("expr", "_2021"),
        Toolchain,
        "edition 2021 `macro_rules!` fragment specifier"
    ),
    non_item_name!("macro_rules", Toolchain, "Rust macro definition syntax"),
    non_item_name!("style_edition", Toolchain, "`rustfmt.toml` key"),
    non_item_name!("unsafe_code", Toolchain, "rustc lint"),
    non_item_name!(
        "CARGO_MANIFEST_DIR",
        EnvironmentVariable,
        "set by Cargo for builds and tests"
    ),
    non_item_name!("GIT_DIR", EnvironmentVariable, "read by git"),
    non_item_name!(
        "MATTER_RS_UPSTREAM_COMMIT",
        EnvironmentVariable,
        "read by `dependency_rs_matter_controller_built_from_clean_upstream_main`"
    ),
    non_item_name!(
        "SSL_CERT_DIR",
        EnvironmentVariable,
        "CA directory override, empty in the empty-CA smoke test"
    ),
    non_item_name!(
        "SSL_CERT_FILE",
        EnvironmentVariable,
        "CA file override, empty in the empty-CA smoke test"
    ),
    non_item_name!(
        "INVALID_IN_STATE",
        MatterSpecification,
        "Interaction Model status code"
    ),
    non_item_name!(
        "InvokeRequest",
        MatterSpecification,
        "Interaction Model invoke action"
    ),
    non_item_name!(
        "KeySetReadResponse",
        MatterSpecification,
        "Group Key Management command"
    ),
    non_item_name!(
        "NO_COMMAND_RESPONSE",
        MatterSpecification,
        "Interaction Model status code"
    ),
    non_item_name!(
        "InteractionReportData",
        ReferenceImplementation,
        "matterjs-server wire model, `packages/ws-client/src/models/model.ts`"
    ),
    non_item_name!(
        "TLVReader",
        ReferenceImplementation,
        "CHIP SDK C++ TLV reader class"
    ),
    non_item_name!("TlvEpochS", ReferenceImplementation, "matter.js TLV type"),
    non_item_name!("TlvEpochUs", ReferenceImplementation, "matter.js TLV type"),
    non_item_name!(
        "TlvFabricMetadata",
        ReferenceImplementation,
        "matterjs-server TLV type, `packages/matter-server/src/converter/TlvSchemas.ts`"
    ),
    non_item_name!(
        "subscribe_attribute",
        ReferenceImplementation,
        "python-matter-server command, removed in 6.1.0"
    ),
    non_item_name!("LockFile", OperatingSystem, "Windows file locking API"),
    non_item_name!("SUN_LEN", OperatingSystem, "POSIX `sys/un.h` macro"),
];

/// A token of Rust source as [`RustItemIndex`] reads it. Comments are dropped, and lifetimes,
/// labels, char literals, and numbers become [`RustToken::Other`], since none of them declares a
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RustToken {
    /// An identifier or keyword, without any `r#` prefix.
    Ident(String),
    /// The text between the quotes of a string literal (plain, raw, byte, or C), escapes as written.
    Str(String),
    /// One punctuation character.
    Punct(char),
    /// `::`.
    PathSep,
    /// `->`, kept apart from `>` so that return types do not close generics.
    Arrow,
    Other,
}

fn is_rust_identifier_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

/// The index after the identifier characters of `chars` from `start` on.
fn rust_identifier_end(chars: &[char], start: usize) -> usize {
    let mut end = start;
    while chars
        .get(end)
        .is_some_and(|&c| c.is_alphanumeric() || c == '_')
    {
        end += 1;
    }
    end
}

/// The text and end of the string literal that starts at `chars[start]`: plain (`"..."`), raw
/// (`r"..."`, `r#"..."#`), byte (`b".."`, `br".."`), or C (`c".."`, `cr".."`).
fn rust_string_literal_at(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut i = start;
    if matches!(chars.get(i), Some('b' | 'c')) {
        i += 1;
    }
    let raw = chars.get(i) == Some(&'r');
    if raw {
        i += 1;
    }
    let hashes = if raw {
        chars[i..].iter().take_while(|&&c| c == '#').count()
    } else {
        0
    };
    i += hashes;
    if chars.get(i) != Some(&'"') {
        return None;
    }
    let content_start = i + 1;
    let mut j = content_start;
    while j < chars.len() {
        if chars[j] == '"'
            && chars
                .get(j + 1..j + 1 + hashes)
                .is_some_and(|tail| tail.iter().all(|&c| c == '#'))
        {
            return Some((chars[content_start..j].iter().collect(), j + 1 + hashes));
        }
        j += if chars[j] == '\\' && !raw { 2 } else { 1 };
    }
    Some((chars[content_start..].iter().collect(), chars.len()))
}

/// The end of the char literal (`'x'`, `'\n'`, `b'x'`), lifetime, or label (`'a`) at `chars[start]`.
fn rust_quote_token_end(chars: &[char], start: usize) -> usize {
    let quote = if chars[start] == 'b' {
        start + 1
    } else {
        start
    };
    match chars.get(quote + 1) {
        Some('\\') => {
            let mut end = quote + 3;
            while end < chars.len() && chars[end] != '\'' {
                end += 1;
            }
            (end + 1).min(chars.len())
        }
        Some(_) if chars.get(quote + 2) == Some(&'\'') => quote + 3,
        Some(&c) if is_rust_identifier_start(c) => rust_identifier_end(chars, quote + 1),
        _ => quote + 1,
    }
}

/// Splits Rust source `text` into [`RustToken`]s.
fn lex_rust(text: &str) -> Vec<RustToken> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0usize;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if let Some((literal, end)) = rust_string_literal_at(&chars, i) {
            tokens.push(RustToken::Str(literal));
            i = end;
        } else if c == '\'' || (c == 'b' && next == Some('\'')) {
            tokens.push(RustToken::Other);
            i = rust_quote_token_end(&chars, i);
        } else if c == 'r'
            && next == Some('#')
            && chars
                .get(i + 2)
                .is_some_and(|&first| is_rust_identifier_start(first))
        {
            let end = rust_identifier_end(&chars, i + 2);
            tokens.push(RustToken::Ident(chars[i + 2..end].iter().collect()));
            i = end;
        } else if is_rust_identifier_start(c) {
            let end = rust_identifier_end(&chars, i);
            tokens.push(RustToken::Ident(chars[i..end].iter().collect()));
            i = end;
        } else if c.is_ascii_digit() {
            i = rust_identifier_end(&chars, i);
            if chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(char::is_ascii_digit) {
                i = rust_identifier_end(&chars, i + 1);
            }
            tokens.push(RustToken::Other);
        } else if c == ':' && next == Some(':') {
            tokens.push(RustToken::PathSep);
            i += 2;
        } else if c == '-' && next == Some('>') {
            tokens.push(RustToken::Arrow);
            i += 2;
        } else {
            tokens.push(RustToken::Punct(c));
            i += 1;
        }
    }
    tokens
}

fn is_ident_token(token: Option<&RustToken>, word: &str) -> bool {
    matches!(token, Some(RustToken::Ident(ident)) if ident == word)
}

/// The index after the group that `tokens[open]` opens, counting only `open_char` and `close_char`.
fn skip_rust_group(tokens: &[RustToken], open: usize, open_char: char, close_char: char) -> usize {
    let mut depth = 0usize;
    let mut i = open;
    while i < tokens.len() {
        if tokens[i] == RustToken::Punct(open_char) {
            depth += 1;
        } else if tokens[i] == RustToken::Punct(close_char) {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    tokens.len()
}

/// The index after the generic parameters at `tokens[i]`, or `i` when none start there.
fn skip_rust_generics(tokens: &[RustToken], i: usize) -> usize {
    if tokens.get(i) == Some(&RustToken::Punct('<')) {
        skip_rust_group(tokens, i, '<', '>')
    } else {
        i
    }
}

/// The index after the attribute (`#[..]` or `#![..]`) at `tokens[i]`.
fn skip_rust_attribute(tokens: &[RustToken], i: usize) -> usize {
    let mut j = i + 1;
    if tokens.get(j) == Some(&RustToken::Punct('!')) {
        j += 1;
    }
    if tokens.get(j) == Some(&RustToken::Punct('[')) {
        skip_rust_group(tokens, j, '[', ']')
    } else {
        i + 1
    }
}

/// Whether the keyword at `tokens[i]` starts an item: first in its file, or after the end of a
/// statement, block, or attribute, or after `unsafe` or `default`.
fn is_rust_item_position(tokens: &[RustToken], i: usize) -> bool {
    i == 0
        || matches!(tokens[i - 1], RustToken::Punct(';' | '{' | '}' | ']'))
        || is_ident_token(Some(&tokens[i - 1]), "unsafe")
        || is_ident_token(Some(&tokens[i - 1]), "default")
}

/// Whether `pub`, possibly restricted (`pub(crate)`), directly precedes `tokens[i]`.
fn is_pub_before(tokens: &[RustToken], i: usize) -> bool {
    let mut k = i;
    if k > 0 && tokens[k - 1] == RustToken::Punct(')') {
        let mut depth = 0usize;
        while k > 0 {
            k -= 1;
            match tokens[k] {
                RustToken::Punct(')') => depth += 1,
                RustToken::Punct('(') => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    k > 0 && is_ident_token(Some(&tokens[k - 1]), "pub")
}

/// The names that the `use` tree after `tokens[start]` brings into scope (renames included, `self`
/// and globs excluded), and the index after its `;`.
fn rust_use_tree_leaves(tokens: &[RustToken], start: usize) -> (Vec<String>, usize) {
    let mut leaves = Vec::new();
    let mut last: Option<String> = None;
    let mut j = start;
    while j < tokens.len() && tokens[j] != RustToken::Punct(';') {
        match &tokens[j] {
            RustToken::Ident(word) if word == "as" => {
                if let Some(RustToken::Ident(alias)) = tokens.get(j + 1) {
                    last = Some(alias.clone());
                    j += 1;
                }
            }
            RustToken::Ident(word) => last = Some(word.clone()),
            RustToken::PathSep | RustToken::Punct('{' | '*') => last = None,
            RustToken::Punct(',' | '}') => leaves.extend(last.take()),
            _ => {}
        }
        j += 1;
    }
    leaves.extend(last);
    leaves.retain(|leaf| !matches!(leaf.as_str(), "self" | "super" | "crate" | "_"));
    (leaves, j + 1)
}

/// The self type of the `impl` whose header starts at `tokens[start]` (after `impl`), whether the
/// impl is inherent, and the index of its opening brace.
fn rust_impl_header(tokens: &[RustToken], start: usize) -> Option<(String, bool, usize)> {
    let header_start = skip_rust_generics(tokens, start);
    let mut open = header_start;
    let mut depth = 0usize;
    loop {
        match tokens.get(open)? {
            RustToken::Punct('<') => depth += 1,
            RustToken::Punct('>') => depth = depth.saturating_sub(1),
            RustToken::Punct('{') if depth == 0 => break,
            RustToken::Punct(';') if depth == 0 => return None,
            _ => {}
        }
        open += 1;
    }
    let header = &tokens[header_start..open];
    let mut depth = 0usize;
    let mut for_index = None;
    let mut where_index = header.len();
    for (k, token) in header.iter().enumerate() {
        match token {
            RustToken::Punct('<') => depth += 1,
            RustToken::Punct('>') => depth = depth.saturating_sub(1),
            RustToken::Ident(word) if depth == 0 && word == "for" => for_index = Some(k),
            RustToken::Ident(word) if depth == 0 && word == "where" => {
                where_index = k;
                break;
            }
            _ => {}
        }
    }
    let self_tokens = &header[for_index.map_or(0, |k| k + 1)..where_index];
    let mut depth = 0usize;
    let mut self_type = None;
    for token in self_tokens {
        match token {
            RustToken::Punct('<') => depth += 1,
            RustToken::Punct('>') => depth = depth.saturating_sub(1),
            RustToken::Ident(word)
                if depth == 0 && !matches!(word.as_str(), "dyn" | "mut" | "const" | "impl") =>
            {
                self_type = Some(word.clone());
            }
            _ => {}
        }
    }
    self_type.map(|name| (name, for_index.is_none(), open))
}

/// Where a Rust source comes from, which decides what its string literals count for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RustSourceKind {
    /// Under a workspace member's `src/`: its string literals above a column-0 `#[cfg(test)]` are
    /// data names.
    WorkspaceProduction,
    /// Any other `.rs` file of a workspace member: tests, test support, benches, and examples.
    WorkspaceTest,
    /// A file of the upstream `rs-matter-controller` package that `cargo metadata` resolves.
    Upstream,
}

/// A Rust source for [`RustItemIndex::from_sources`]: its path as documents cite it
/// (repository-relative; for upstream, relative to the upstream repository), the name of the
/// module it is (the crate name of a crate root, the target name of an integration test, the
/// directory name of a `mod.rs`, otherwise the file stem), its kind, and its text.
struct RustSource {
    path: PathBuf,
    module: String,
    kind: RustSourceKind,
    text: String,
}

/// What [`RustItemIndex::declare`] records a name as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RustDeclaration {
    /// A `fn`, `const`, `static`, or `macro_rules!` item.
    Item,
    /// A `struct`, `enum`, `union`, `trait`, or `type` item, or the self type of an inherent `impl`.
    Type,
    /// A `mod` item.
    Module,
    /// An enum variant, a struct or struct-variant field, or a function parameter.
    Member,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RustBlockKind {
    Module,
    Struct,
    Enum,
    Trait,
    Impl,
    Other,
}

/// The names that Rust sources declare, which the documents' citations resolve against.
#[derive(Default)]
struct RustItemIndex {
    /// Every declared name: items, enum variants, struct and struct-variant fields, function
    /// parameters, modules, and the self types of inherent `impl` blocks.
    names: BTreeSet<String>,
    /// Structs, enums, unions, traits, type aliases, and the self types of inherent `impl` blocks
    /// (only the declaring crate can write one, so this admits macro-generated types).
    types: BTreeSet<String>,
    /// Crate roots, integration test targets, and file and inline modules.
    modules: BTreeSet<String>,
    /// Per type or trait: its variants, fields, and the `fn`, `const`, and `type` items of its
    /// inherent impls, trait impls, or trait body.
    members: BTreeMap<String, BTreeSet<String>>,
    /// Per module name: the items it declares and the names it re-exports with `pub use`.
    module_items: BTreeMap<String, BTreeSet<String>>,
    /// Per type alias: the type it names.
    aliases: BTreeMap<String, BTreeSet<String>>,
    /// Per source path: the names it declares, not those it imports or re-exports.
    file_declarations: BTreeMap<PathBuf, BTreeSet<String>>,
    /// The whole string literals of the workspace's production sources.
    data_names: BTreeSet<String>,
}

impl RustItemIndex {
    fn from_sources(sources: &[RustSource]) -> Self {
        let mut index = Self::default();
        for source in sources {
            index.modules.insert(source.module.clone());
            index.names.insert(source.module.clone());
            index
                .file_declarations
                .entry(source.path.clone())
                .or_default();
            if source.kind == RustSourceKind::WorkspaceProduction {
                let production_end = source
                    .text
                    .match_indices("#[cfg(test)]")
                    .map(|(pos, _)| pos)
                    .find(|&pos| pos == 0 || source.text[..pos].ends_with('\n'))
                    .unwrap_or(source.text.len());
                for token in lex_rust(&source.text[..production_end]) {
                    if let RustToken::Str(literal) = token {
                        index.data_names.insert(literal);
                    }
                }
            }
            index.scan_declarations(source);
        }
        index
    }

    fn declare(
        &mut self,
        source: &RustSource,
        stack: &[(RustBlockKind, String)],
        name: &str,
        declaration: RustDeclaration,
    ) {
        self.names.insert(name.to_string());
        self.file_declarations
            .entry(source.path.clone())
            .or_default()
            .insert(name.to_string());
        match declaration {
            RustDeclaration::Type => {
                self.types.insert(name.to_string());
            }
            RustDeclaration::Module => {
                self.modules.insert(name.to_string());
            }
            RustDeclaration::Item | RustDeclaration::Member => {}
        }
        if declaration != RustDeclaration::Member
            && stack.iter().all(|(kind, _)| *kind == RustBlockKind::Module)
        {
            self.module_items
                .entry(current_rust_module(source, stack))
                .or_default()
                .insert(name.to_string());
        }
    }

    fn scan_declarations(&mut self, source: &RustSource) {
        let tokens = lex_rust(&source.text);
        let mut stack: Vec<(RustBlockKind, String)> = Vec::new();
        let mut pending: Option<(RustBlockKind, String)> = None;
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                RustToken::Punct('#') => {
                    i = skip_rust_attribute(&tokens, i);
                    continue;
                }
                RustToken::Punct(';') => pending = None,
                RustToken::Punct('(') if matches!(pending, Some((RustBlockKind::Struct, _))) => {
                    pending = None;
                    i = skip_rust_group(&tokens, i, '(', ')');
                    continue;
                }
                RustToken::Punct('{') => match pending.take() {
                    Some((RustBlockKind::Struct, owner)) => {
                        i = self.scan_field_list(source, &tokens, i, &owner);
                        continue;
                    }
                    Some((RustBlockKind::Enum, owner)) => {
                        i = self.scan_variant_list(source, &tokens, i, &owner);
                        continue;
                    }
                    Some(block) => stack.push(block),
                    None => stack.push((RustBlockKind::Other, String::new())),
                },
                RustToken::Punct('}') => {
                    stack.pop();
                }
                RustToken::Ident(word) => {
                    if let Some(next) =
                        self.scan_keyword(source, &tokens, i, word, &mut stack, &mut pending)
                    {
                        i = next;
                        continue;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// Reads the keyword `word` at `tokens[i]` and returns the index to continue at, or `None` when
    /// `word` starts no declaration there.
    fn scan_keyword(
        &mut self,
        source: &RustSource,
        tokens: &[RustToken],
        i: usize,
        word: &str,
        stack: &mut Vec<(RustBlockKind, String)>,
        pending: &mut Option<(RustBlockKind, String)>,
    ) -> Option<usize> {
        match word {
            "macro_rules" => {
                let Some(RustToken::Ident(name)) = tokens.get(i + 2) else {
                    return None;
                };
                if tokens.get(i + 1) != Some(&RustToken::Punct('!')) {
                    return None;
                }
                self.declare(source, stack, name, RustDeclaration::Item);
                let rules = i + 3;
                Some(match tokens.get(rules) {
                    Some(RustToken::Punct('(')) => skip_rust_group(tokens, rules, '(', ')'),
                    Some(RustToken::Punct('[')) => skip_rust_group(tokens, rules, '[', ']'),
                    Some(RustToken::Punct('{')) => skip_rust_group(tokens, rules, '{', '}'),
                    _ => rules,
                })
            }
            // Not `use<..>` capture syntax in a return type.
            "use" if is_rust_item_position(tokens, i) || is_pub_before(tokens, i) => {
                let (leaves, end) = rust_use_tree_leaves(tokens, i + 1);
                if is_pub_before(tokens, i)
                    && stack.iter().all(|(kind, _)| *kind == RustBlockKind::Module)
                {
                    self.module_items
                        .entry(current_rust_module(source, stack))
                        .or_default()
                        .extend(leaves);
                }
                Some(end)
            }
            "impl" if is_rust_item_position(tokens, i) => {
                let (self_type, inherent, open) = rust_impl_header(tokens, i + 1)?;
                if inherent {
                    self.declare(source, stack, &self_type, RustDeclaration::Type);
                }
                stack.push((RustBlockKind::Impl, self_type));
                *pending = None;
                Some(open + 1)
            }
            "fn" | "struct" | "enum" | "union" | "trait" | "type" | "mod" | "const" | "static" => {
                let mut name_index = i + 1;
                // Not a raw pointer, a const generic parameter, a const block, or a `const fn`.
                if word == "const"
                    && (i > 0 && matches!(tokens[i - 1], RustToken::Punct('*' | '<' | ','))
                        || ["fn", "unsafe", "async", "extern"]
                            .iter()
                            .any(|qualifier| is_ident_token(tokens.get(i + 1), qualifier)))
                {
                    return None;
                }
                if word == "static" && is_ident_token(tokens.get(i + 1), "mut") {
                    name_index += 1;
                }
                let Some(RustToken::Ident(name)) = tokens.get(name_index) else {
                    return None;
                };
                if name == "_" {
                    return None;
                }
                let declaration = match word {
                    "fn" | "const" | "static" => RustDeclaration::Item,
                    "mod" => RustDeclaration::Module,
                    _ => RustDeclaration::Type,
                };
                if let Some((RustBlockKind::Impl | RustBlockKind::Trait, owner)) = stack.last()
                    && matches!(word, "fn" | "const" | "type")
                {
                    self.members
                        .entry(owner.clone())
                        .or_default()
                        .insert(name.clone());
                }
                self.declare(source, stack, name, declaration);
                *pending = match word {
                    "struct" | "union" => Some((RustBlockKind::Struct, name.clone())),
                    "enum" => Some((RustBlockKind::Enum, name.clone())),
                    "trait" => Some((RustBlockKind::Trait, name.clone())),
                    "mod" => Some((RustBlockKind::Module, name.clone())),
                    _ => None,
                };
                match word {
                    "fn" => Some(self.scan_parameters(source, stack, tokens, name_index + 1)),
                    "type" => {
                        self.record_alias(tokens, name_index + 1, name);
                        Some(name_index + 1)
                    }
                    _ => Some(name_index + 1),
                }
            }
            _ => None,
        }
    }

    /// Declares the parameters of the function whose generics or parameter list start at
    /// `tokens[start]`, and returns the index after the parameter list.
    fn scan_parameters(
        &mut self,
        source: &RustSource,
        stack: &[(RustBlockKind, String)],
        tokens: &[RustToken],
        start: usize,
    ) -> usize {
        let open = skip_rust_generics(tokens, start);
        if tokens.get(open) != Some(&RustToken::Punct('(')) {
            return start;
        }
        let end = skip_rust_group(tokens, open, '(', ')');
        let mut depth = 0usize;
        for (k, token) in tokens.iter().enumerate().take(end).skip(open) {
            match token {
                RustToken::Punct('(' | '[' | '{' | '<') => depth += 1,
                RustToken::Punct(')' | ']' | '}' | '>') => depth = depth.saturating_sub(1),
                RustToken::Ident(name)
                    if depth == 1
                        && tokens.get(k + 1) == Some(&RustToken::Punct(':'))
                        && (matches!(tokens[k - 1], RustToken::Punct('(' | ','))
                            || is_ident_token(Some(&tokens[k - 1]), "mut")) =>
                {
                    self.declare(source, stack, name, RustDeclaration::Member);
                }
                _ => {}
            }
        }
        end
    }

    /// Records the type that the alias `name` names, when `tokens[start]` (after the name) starts
    /// its generics or its `=`.
    fn record_alias(&mut self, tokens: &[RustToken], start: usize, name: &str) {
        let mut k = skip_rust_generics(tokens, start);
        if tokens.get(k) != Some(&RustToken::Punct('=')) {
            return;
        }
        let mut depth = 0usize;
        let mut target = None;
        k += 1;
        while let Some(token) = tokens.get(k) {
            match token {
                RustToken::Punct(';') if depth == 0 => break,
                RustToken::Punct('<') => depth += 1,
                RustToken::Punct('>') => depth = depth.saturating_sub(1),
                RustToken::Ident(word) if depth == 0 => target = Some(word.clone()),
                _ => {}
            }
            k += 1;
        }
        if let Some(target) = target {
            self.aliases
                .entry(name.to_string())
                .or_default()
                .insert(target);
        }
    }

    /// Declares the fields of the `{ .. }` list that `tokens[open]` opens as members of `owner`, and
    /// returns the index after it.
    fn scan_field_list(
        &mut self,
        source: &RustSource,
        tokens: &[RustToken],
        open: usize,
        owner: &str,
    ) -> usize {
        let end = skip_rust_group(tokens, open, '{', '}');
        let mut depth = 0usize;
        let mut field_start = true;
        let mut k = open + 1;
        while k + 1 < end {
            match &tokens[k] {
                RustToken::Punct('#') if depth == 0 => {
                    k = skip_rust_attribute(tokens, k);
                    continue;
                }
                RustToken::Punct('(' | '[' | '{' | '<') => depth += 1,
                RustToken::Punct(')' | ']' | '}' | '>') => depth = depth.saturating_sub(1),
                RustToken::Punct(',') if depth == 0 => field_start = true,
                RustToken::Ident(word) if depth == 0 && field_start && word == "pub" => {
                    if tokens.get(k + 1) == Some(&RustToken::Punct('(')) {
                        k = skip_rust_group(tokens, k + 1, '(', ')');
                        continue;
                    }
                }
                RustToken::Ident(name) if depth == 0 && field_start => {
                    if tokens.get(k + 1) == Some(&RustToken::Punct(':')) {
                        self.declare(source, &[], name, RustDeclaration::Member);
                        self.members
                            .entry(owner.to_string())
                            .or_default()
                            .insert(name.clone());
                    }
                    field_start = false;
                }
                _ => {}
            }
            k += 1;
        }
        end
    }

    /// Declares the variants of the `{ .. }` list that `tokens[open]` opens as members of `owner`,
    /// and the fields of its struct-like variants, and returns the index after it.
    fn scan_variant_list(
        &mut self,
        source: &RustSource,
        tokens: &[RustToken],
        open: usize,
        owner: &str,
    ) -> usize {
        let end = skip_rust_group(tokens, open, '{', '}');
        let mut variant: Option<String> = None;
        let mut variant_start = true;
        let mut k = open + 1;
        while k + 1 < end {
            match &tokens[k] {
                RustToken::Punct('#') => {
                    k = skip_rust_attribute(tokens, k);
                    continue;
                }
                RustToken::Punct(',') => variant_start = true,
                RustToken::Punct('(') => {
                    k = skip_rust_group(tokens, k, '(', ')');
                    continue;
                }
                RustToken::Punct('{') => {
                    let fields_owner = variant.clone().unwrap_or_default();
                    k = self.scan_field_list(source, tokens, k, &fields_owner);
                    continue;
                }
                RustToken::Punct('=') => {
                    let mut depth = 0usize;
                    k += 1;
                    while k + 1 < end {
                        match tokens[k] {
                            RustToken::Punct('(' | '[' | '{') => depth += 1,
                            RustToken::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
                            RustToken::Punct(',') if depth == 0 => break,
                            _ => {}
                        }
                        k += 1;
                    }
                    continue;
                }
                RustToken::Ident(name) if variant_start => {
                    self.declare(source, &[], name, RustDeclaration::Member);
                    self.members
                        .entry(owner.to_string())
                        .or_default()
                        .insert(name.clone());
                    variant = Some(name.clone());
                    variant_start = false;
                }
                _ => {}
            }
            k += 1;
        }
        end
    }

    /// The members of `owner`, followed through type aliases.
    fn members_of(&self, owner: &str) -> BTreeSet<&str> {
        let mut members = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut queue = vec![owner];
        while let Some(name) = queue.pop() {
            if !seen.insert(name) {
                continue;
            }
            members.extend(
                self.members
                    .get(name)
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            );
            queue.extend(
                self.aliases
                    .get(name)
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            );
        }
        members
    }

    /// Whether `name`, or for a PascalCase `name` its lowerCamelCase form, is a whole string literal
    /// of the workspace's production sources.
    fn is_data_name(&self, name: &str) -> bool {
        self.data_names.contains(name)
            || (is_pascal_case_name(name) && self.data_names.contains(&lower_camel_case(name)))
    }
}

/// The module that a declaration at the top of `stack` belongs to: the innermost inline module,
/// or else the source's own module.
fn current_rust_module(source: &RustSource, stack: &[(RustBlockKind, String)]) -> String {
    stack
        .iter()
        .rev()
        .find(|(kind, _)| *kind == RustBlockKind::Module)
        .map_or_else(|| source.module.clone(), |(_, name)| name.clone())
}

fn is_rust_identifier(segment: &str) -> bool {
    segment != "_"
        && segment.starts_with(is_rust_identifier_start)
        && segment.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// snake_case with at least one underscore, such as `diagnostic_snapshot`.
fn is_snake_case_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.contains('_')
        && name.split('_').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// SCREAMING_CASE with at least one underscore, such as `TEST_NODE_START`.
fn is_screaming_case_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.contains('_')
        && name.split('_').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        })
}

/// PascalCase with at least two capitals and one lowercase letter, such as `MatterServer`.
fn is_pascal_case_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric())
        && name.chars().filter(char::is_ascii_uppercase).count() >= 2
        && name.chars().any(|c| c.is_ascii_lowercase())
}

/// The lowerCamelCase form of a PascalCase name, an acronym counting as one word, as the Cluster
/// Codec Registry spells Matter names: `SetUTCTime` becomes `setUtcTime`.
fn lower_camel_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut words: Vec<String> = Vec::new();
    for (k, &c) in chars.iter().enumerate() {
        let starts_word = k > 0
            && c.is_ascii_uppercase()
            && (chars[k - 1].is_ascii_lowercase()
                || chars[k - 1].is_ascii_digit()
                || chars.get(k + 1).is_some_and(char::is_ascii_lowercase));
        match words.last_mut() {
            Some(word) if !starts_word => word.push(c),
            _ => words.push(c.to_string()),
        }
    }
    words
        .iter()
        .enumerate()
        .map(|(k, word)| {
            let lower = word.to_ascii_lowercase();
            if k == 0 {
                lower
            } else {
                lower[..1].to_ascii_uppercase() + &lower[1..]
            }
        })
        .collect()
}

/// How a citation writes its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CitationForm {
    /// `name`
    Bare,
    /// `name(..)`
    Call,
    /// `name!` or `name!(..)`
    Macro,
}

/// A backticked span that cites a Rust item: the segments of its name (without `r#`), and the
/// form the span writes it in.
struct RustCitation {
    segments: Vec<String>,
    form: CitationForm,
}

impl RustCitation {
    /// The span's citation, when its whole text, without one trailing call-argument group and a
    /// trailing macro `!`, is one name shaped snake_case or SCREAMING_CASE with an underscore or
    /// PascalCase with two capitals, or a `::` path of two or more identifiers.
    fn parse(span: &str) -> Option<Self> {
        let (name, call) = match span.find('(') {
            None => (span, false),
            Some(open) => {
                let mut depth = 0usize;
                for (k, c) in span[open..].char_indices() {
                    if c == '(' {
                        depth += 1;
                    } else if c == ')' {
                        depth = depth.checked_sub(1)?;
                        if depth == 0 && open + k + 1 != span.len() {
                            return None;
                        }
                    }
                }
                if depth != 0 {
                    return None;
                }
                (&span[..open], true)
            }
        };
        let (name, form) = match name.strip_suffix('!') {
            Some(name) => (name, CitationForm::Macro),
            None if call => (name, CitationForm::Call),
            None => (name, CitationForm::Bare),
        };
        let segments: Vec<String> = name
            .split("::")
            .map(|segment| segment.strip_prefix("r#").unwrap_or(segment).to_string())
            .collect();
        if !segments.iter().all(|segment| is_rust_identifier(segment)) {
            return None;
        }
        let shaped = segments.len() > 1
            || is_snake_case_name(&segments[0])
            || is_screaming_case_name(&segments[0])
            || is_pascal_case_name(&segments[0]);
        shaped.then_some(Self { segments, form })
    }

    fn name(&self) -> String {
        self.segments.join("::")
    }
}

/// The exemptions that admit a citation no declaration resolves.
struct CitationExemptions<'a> {
    /// The crate names that `cargo metadata` resolves outside the workspace and upstream.
    external_crates: &'a BTreeSet<String>,
    forbidden_synonyms: &'a [&'a str],
    non_item_names: &'a [NonItemName],
}

impl CitationExemptions<'_> {
    fn is_external_crate(&self, name: &str) -> bool {
        SYSROOT_CRATES.contains(&name) || self.external_crates.contains(name)
    }

    fn non_item_entry(&self, name: &str) -> Option<usize> {
        self.non_item_names
            .iter()
            .position(|entry| entry.name == name)
    }
}

/// How a citation resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CitationAdmission {
    Declaration,
    DataName,
    ExternalCrate,
    PrimitiveType,
    ForbiddenSynonym,
    /// The index of the [`NON_ITEM_NAMES`] entry.
    NonItemEntry(usize),
}

/// Why a citation resolved to nothing, and how to fix it.
struct CitationFailure {
    reason: String,
    fixes: Vec<String>,
}

/// Up to 12 of `names`, backticked, for a message.
fn backticked_list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    let mut listed: Vec<String> = names
        .iter()
        .take(12)
        .map(|name| format!("`{name}`"))
        .collect();
    if names.len() > 12 {
        listed.push(format!("and {} more", names.len() - 12));
    }
    listed.join(", ")
}

/// Resolves `citation` against `index`, then against the exemptions.
fn admit_rust_citation(
    index: &RustItemIndex,
    exemptions: &CitationExemptions<'_>,
    citation: &RustCitation,
) -> Result<CitationAdmission, CitationFailure> {
    let name = citation.name();
    let marker_fix = format!(
        "if the line cites a former name on purpose, append `<!-- historical: {name} -->` to the line"
    );
    let non_item_fix = |entry: &str| {
        format!(
            "if `{entry}` names something outside the Rust sources of the workspace and upstream, \
             add it to `NON_ITEM_NAMES` in `{DOCS_CITE_GUARDRAIL_PATH}` with the rule that admits \
             it and its origin"
        )
    };
    let skip = citation
        .segments
        .iter()
        .take_while(|segment| matches!(segment.as_str(), "crate" | "self" | "super"))
        .count()
        .min(citation.segments.len() - 1);
    let segments = &citation.segments[skip..];
    let first = &segments[0];
    if citation.segments.len() == 1 {
        if index.names.contains(first) {
            return Ok(CitationAdmission::Declaration);
        }
        if index.is_data_name(first) {
            if citation.form == CitationForm::Bare {
                return Ok(CitationAdmission::DataName);
            }
            return Err(CitationFailure {
                reason: format!(
                    "no Rust source of the workspace or of upstream `rs-matter-controller` \
                     declares `{first}`, and the string literal `\"{first}\"` of the workspace's \
                     production code admits only a bare citation, not a call or a macro"
                ),
                fixes: vec![
                    format!("cite the data name bare, as `{first}`"),
                    "cite the item's current name".to_string(),
                    marker_fix,
                ],
            });
        }
        if exemptions.is_external_crate(first) {
            return Ok(CitationAdmission::ExternalCrate);
        }
        if exemptions.forbidden_synonyms.contains(&first.as_str()) {
            return Ok(CitationAdmission::ForbiddenSynonym);
        }
        if let Some(entry) = exemptions.non_item_entry(first) {
            return Ok(CitationAdmission::NonItemEntry(entry));
        }
        return Err(CitationFailure {
            reason: format!(
                "no Rust source of the workspace or of upstream `rs-matter-controller` declares \
                 `{first}`, and no named exemption admits it"
            ),
            fixes: vec![
                "cite the item's current name".to_string(),
                marker_fix,
                non_item_fix(first),
            ],
        });
    }
    if segments.len() == 1 {
        return if index.names.contains(first) {
            Ok(CitationAdmission::Declaration)
        } else {
            Err(CitationFailure {
                reason: format!(
                    "no Rust source of the workspace or of upstream `rs-matter-controller` \
                     declares `{first}`"
                ),
                fixes: vec!["cite the item's current path".to_string(), marker_fix],
            })
        };
    }
    // Each scope is a module or a type that the segments so far name.
    let mut scopes: Vec<(RustDeclaration, &str)> = Vec::new();
    if index.modules.contains(first) {
        scopes.push((RustDeclaration::Module, first));
    }
    if index.types.contains(first) {
        scopes.push((RustDeclaration::Type, first));
    }
    if scopes.is_empty() {
        if exemptions.is_external_crate(first) {
            return Ok(CitationAdmission::ExternalCrate);
        }
        if PRIMITIVE_TYPES.contains(&first.as_str()) {
            return Ok(CitationAdmission::PrimitiveType);
        }
        if let Some(entry) = exemptions.non_item_entry(first) {
            return Ok(CitationAdmission::NonItemEntry(entry));
        }
        return Err(CitationFailure {
            reason: format!(
                "`{first}` is no crate, module, or type that a Rust source of the workspace or of \
                 upstream `rs-matter-controller` declares, and no external crate"
            ),
            fixes: vec![
                "cite the item's current path".to_string(),
                "write an external item with its crate path (`std::..`, `<crate>::..`)".to_string(),
                marker_fix,
                non_item_fix(first),
            ],
        });
    }
    for (depth, segment) in segments.iter().enumerate().skip(1) {
        let mut next: Vec<(RustDeclaration, &str)> = Vec::new();
        let mut searched: BTreeSet<&str> = BTreeSet::new();
        let mut resolved_here = false;
        for &(declaration, scope) in &scopes {
            let found = if declaration == RustDeclaration::Module {
                let items = index.module_items.get(scope);
                searched.extend(items.into_iter().flatten().map(String::as_str));
                items.is_some_and(|items| items.contains(segment))
            } else {
                let members = index.members_of(scope);
                let found = members.contains(segment.as_str());
                searched.extend(members);
                found
            };
            if found {
                resolved_here = true;
                if index.modules.contains(segment) {
                    next.push((RustDeclaration::Module, segment));
                }
                if index.types.contains(segment) {
                    next.push((RustDeclaration::Type, segment));
                }
            }
        }
        if !resolved_here {
            let prefix = segments[..depth].join("::");
            let listing = if searched.is_empty() {
                String::new()
            } else {
                format!(
                    " (it declares {})",
                    backticked_list(searched.iter().copied())
                )
            };
            return Err(CitationFailure {
                reason: format!("`{prefix}` declares no `{segment}`{listing}"),
                fixes: vec!["cite the item's current path".to_string(), marker_fix],
            });
        }
        scopes = next;
        if scopes.is_empty() && depth + 1 < segments.len() {
            let prefix = segments[..=depth].join("::");
            return Err(CitationFailure {
                reason: format!(
                    "`{prefix}` is a function, constant, static, variant, or field, which declares \
                     no `{}`",
                    segments[depth + 1]
                ),
                fixes: vec!["cite the item's current path".to_string(), marker_fix],
            });
        }
    }
    Ok(CitationAdmission::Declaration)
}

fn citation_admission_label(
    admission: CitationAdmission,
    non_item_names: &[NonItemName],
) -> String {
    match admission {
        CitationAdmission::Declaration => {
            "a declaration of the workspace or of upstream `rs-matter-controller`".to_string()
        }
        CitationAdmission::DataName => {
            "a string literal of the workspace's production code".to_string()
        }
        CitationAdmission::ExternalCrate => "an external crate path".to_string(),
        CitationAdmission::PrimitiveType => "a primitive type path".to_string(),
        CitationAdmission::ForbiddenSynonym => {
            "a forbidden `GLOSSARY.md` synonym of `FORBIDDEN_GLOSSARY_SYNONYMS`".to_string()
        }
        CitationAdmission::NonItemEntry(entry) => {
            let NonItemName {
                name, rule, origin, ..
            } = non_item_names[entry];
            format!("the `NON_ITEM_NAMES` entry `{name}` ({rule:?}: {origin})")
        }
    }
}

/// A line of a Markdown document outside fenced code blocks, with its inline code spans.
struct MarkdownLine<'a> {
    /// The 1-based line number.
    number: usize,
    text: &'a str,
    /// Each span's text, and the byte range in `text` from its opening to after its closing
    /// backticks.
    spans: Vec<(&'a str, std::ops::Range<usize>)>,
}

/// The lines of Markdown `text` outside fenced code blocks (``` or ~~~, indented or not), with
/// their inline code spans.
fn markdown_code_spans(text: &str) -> Vec<MarkdownLine<'_>> {
    let mut lines = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for (line_idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let fence_char = trimmed.chars().next().filter(|&c| matches!(c, '`' | '~'));
        let fence_len = fence_char.map_or(0, |c| trimmed.chars().take_while(|&d| d == c).count());
        // A backtick fence's info string has no backtick; such a line holds inline code instead.
        let info_has_backtick = fence_char == Some('`') && trimmed[fence_len..].contains('`');
        if let Some(c) = fence_char
            && fence_len >= 3
            && !info_has_backtick
        {
            match fence {
                None => {
                    fence = Some((c, fence_len));
                    continue;
                }
                Some((open_char, open_len))
                    if c == open_char
                        && fence_len >= open_len
                        && trimmed.trim_end().chars().all(|d| d == c) =>
                {
                    fence = None;
                    continue;
                }
                Some(_) => {}
            }
        }
        if fence.is_some() {
            continue;
        }
        let bytes = line.as_bytes();
        let mut spans = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != b'`' {
                i += 1;
                continue;
            }
            let run_start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - run_start;
            let mut j = i;
            while j < bytes.len() {
                if bytes[j] != b'`' {
                    j += 1;
                    continue;
                }
                let close_start = j;
                while j < bytes.len() && bytes[j] == b'`' {
                    j += 1;
                }
                if j - close_start == run {
                    let content = &line[i..close_start];
                    let content = match content.strip_prefix(' ').and_then(|c| c.strip_suffix(' '))
                    {
                        Some(inner) if !inner.trim().is_empty() => inner,
                        _ => content,
                    };
                    spans.push((content, run_start..j));
                    i = j;
                    break;
                }
            }
        }
        lines.push(MarkdownLine {
            number: line_idx + 1,
            text: line,
            spans,
        });
    }
    lines
}

/// The names that `<!-- historical: NAME -->` comments on `line` mark.
fn historical_markers(line: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find("<!--") {
        let after = &rest[start + 4..];
        let Some(end) = after.find("-->") else {
            break;
        };
        if let Some(name) = after[..end].trim().strip_prefix("historical:") {
            names.push(name.trim());
        }
        rest = &after[end + 3..];
    }
    names
}

/// The `.rs` file that `rest`, the text of a line after a code span, pairs the span with: the
/// exact form "`X` in `P.rs`".
fn cited_rust_file(rest: &str) -> Option<&str> {
    let after = rest.strip_prefix(" in `")?;
    let path = &after[..after.find('`')?];
    path.ends_with(".rs").then_some(path)
}

/// What [`docs_rust_citation_violations`] read: the number of citations, and the violations.
struct CitationReport {
    citations: usize,
    violations: Vec<String>,
}

/// Checks every identifier-like code span of `documents` (path and text) outside fenced code
/// blocks: each must resolve to a declaration of `index` or pass a named exemption, the file of
/// the form "`X` in `P.rs`" must declare `X`, a `<!-- historical: NAME -->` marker must mark a
/// citation of its line that nothing else admits, and every `NON_ITEM_NAMES` entry must admit a
/// citation. Each violation names the document, the line, the citation, why it fails, and how to
/// fix or mark it.
fn docs_rust_citation_violations(
    documents: &[(PathBuf, String)],
    index: &RustItemIndex,
    exemptions: &CitationExemptions<'_>,
) -> CitationReport {
    let mut report = CitationReport {
        citations: 0,
        violations: Vec::new(),
    };
    let mut used_entries = BTreeSet::new();
    for (document, text) in documents {
        for MarkdownLine {
            number,
            text: line,
            spans,
        } in markdown_code_spans(text)
        {
            let location = format!("{}:{number}", document.display());
            // A comment inside a code span is literal text, so markers are read around the spans.
            let mut outside_spans = String::with_capacity(line.len());
            let mut cursor = 0;
            for (_, range) in &spans {
                outside_spans.push_str(&line[cursor..range.start]);
                outside_spans.push_str(&" ".repeat(range.len()));
                cursor = range.end;
            }
            outside_spans.push_str(&line[cursor..]);
            let markers = historical_markers(&outside_spans);
            let mut marked = BTreeSet::new();
            for (span, range) in spans {
                let Some(citation) = RustCitation::parse(span) else {
                    continue;
                };
                report.citations += 1;
                let name = citation.name();
                let admission = admit_rust_citation(index, exemptions, &citation);
                if let Ok(CitationAdmission::NonItemEntry(entry)) = admission {
                    used_entries.insert(entry);
                }
                if markers.contains(&name.as_str()) {
                    marked.insert(name.clone());
                    if let Ok(admission) = admission {
                        report.violations.push(format!(
                            "{location}: `{span}` is marked `<!-- historical: {name} -->` but \
                             resolves as {}; remove the marker",
                            citation_admission_label(admission, exemptions.non_item_names)
                        ));
                    }
                    continue;
                }
                match admission {
                    Err(failure) => report.violations.push(format!(
                        "{location}: `{span}` resolves to no Rust item: {}. Fix it: {}",
                        failure.reason,
                        failure.fixes.join("; or, ")
                    )),
                    Ok(CitationAdmission::Declaration) => {
                        let Some(file) = cited_rust_file(&line[range.end..]) else {
                            continue;
                        };
                        let last = citation.segments.last().expect("a citation has a segment");
                        let declares =
                            |declarations: &BTreeSet<String>| declarations.contains(last);
                        if index
                            .file_declarations
                            .get(Path::new(file))
                            .is_some_and(declares)
                        {
                            continue;
                        }
                        let declaring: Vec<String> = index
                            .file_declarations
                            .iter()
                            .filter(|(_, declarations)| declares(declarations))
                            .map(|(path, _)| path.display().to_string())
                            .collect();
                        let fix = if declaring.is_empty() {
                            format!(
                                "no Rust source declares `{last}` itself; cite it without a file"
                            )
                        } else {
                            format!(
                                "cite the file that declares `{last}`: {}",
                                backticked_list(declaring.iter().map(String::as_str))
                            )
                        };
                        let problem = if index.file_declarations.contains_key(Path::new(file)) {
                            format!(
                                "which does not declare `{last}` (a `use` re-export does not count)"
                            )
                        } else {
                            "which is no Rust source of the workspace or of upstream \
                             `rs-matter-controller`"
                                .to_string()
                        };
                        report.violations.push(format!(
                            "{location}: `{span}` is cited in `{file}`, {problem}. Fix it: {fix}"
                        ));
                    }
                    Ok(_) => {}
                }
            }
            for marker in markers {
                if !marked.contains(marker) {
                    report.violations.push(format!(
                        "{location}: `<!-- historical: {marker} -->` marks no identifier-like code \
                         span of its line. Fix it: write the marker with the cited name, without \
                         call arguments or `r#`, or remove it"
                    ));
                }
            }
        }
    }
    for (entry, non_item) in exemptions.non_item_names.iter().enumerate() {
        if !used_entries.contains(&entry) {
            let NonItemName {
                name,
                rule,
                origin,
                line,
            } = non_item;
            report.violations.push(format!(
                "{DOCS_CITE_GUARDRAIL_PATH}:{line}: the `NON_ITEM_NAMES` entry `{name}` ({rule:?}: \
                 {origin}) admits no citation: no document cites it, or a declaration resolves \
                 each citation of it. Fix it: remove the entry"
            ));
        }
    }
    let mut seen = BTreeSet::new();
    report
        .violations
        .retain(|violation| seen.insert(violation.clone()));
    report
}

/// The name of the module that a `.rs` file at `relative` (to its package directory) is.
fn rust_source_module(relative: &Path, package_name: &str) -> String {
    let parts: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["src", "lib.rs" | "main.rs"] => package_name.replace('-', "_"),
        [.., parent, "mod.rs"] => (*parent).to_string(),
        [.., file] => file.trim_end_matches(".rs").replace('-', "_"),
        [] => String::new(),
    }
}

/// The `.rs` files of the package in `package_dir` as [`RustSource`]s, with paths relative to
/// `path_base` and each file's kind as `kind_of` gives it for the file's path relative to
/// `package_dir`.
fn package_rust_sources(
    package_dir: &Path,
    package_name: &str,
    path_base: &Path,
    kind_of: impl Fn(&Path) -> RustSourceKind,
) -> Vec<RustSource> {
    let mut files = Vec::new();
    collect_files(package_dir, &mut files);
    files.sort();
    files
        .into_iter()
        .filter(|file| file.extension().is_some_and(|extension| extension == "rs"))
        .map(|file| {
            let relative = file
                .strip_prefix(package_dir)
                .expect("collect_files returns paths under the package directory");
            RustSource {
                path: file.strip_prefix(path_base).unwrap_or(&file).to_path_buf(),
                module: rust_source_module(relative, package_name),
                kind: kind_of(relative),
                text: fs::read_to_string(&file)
                    .unwrap_or_else(|err| panic!("read `{}`: {err}", file.display())),
            }
        })
        .collect()
}

/// The kind of a workspace member's `.rs` file at `relative` (to the member's directory):
/// production under `src/`, test anywhere else.
fn workspace_source_kind(relative: &Path) -> RustSourceKind {
    if relative.starts_with("src") {
        RustSourceKind::WorkspaceProduction
    } else {
        RustSourceKind::WorkspaceTest
    }
}

/// `cargo metadata` JSON with the resolve graph, offline, locked, and for the host platform, as
/// the toolchain guardrail reads it.
fn cargo_metadata_with_resolve(root: &Path) -> serde_json::Value {
    let host_triple = host_target_triple();
    let output = Command::new(env!("CARGO"))
        .current_dir(root)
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
        output.status.success(),
        "cargo metadata failed, so the workspace members, upstream `{UPSTREAM_CONTROLLER_PACKAGE}`, \
         and the external crates cannot be resolved:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("parse cargo metadata JSON")
}

/// The name and directory of every workspace member in `cargo metadata` JSON.
fn workspace_member_packages(metadata: &serde_json::Value) -> Vec<(String, PathBuf)> {
    let packages = metadata["packages"]
        .as_array()
        .expect("cargo metadata `packages` array");
    metadata["workspace_members"]
        .as_array()
        .expect("cargo metadata `workspace_members` array")
        .iter()
        .map(|member_id| {
            let package = packages
                .iter()
                .find(|package| package["id"] == *member_id)
                .expect("workspace member id listed in cargo metadata `packages`");
            let manifest = PathBuf::from(
                package["manifest_path"]
                    .as_str()
                    .expect("cargo metadata package `manifest_path` string"),
            );
            (
                package["name"]
                    .as_str()
                    .expect("cargo metadata package `name` string")
                    .to_string(),
                manifest
                    .parent()
                    .expect("member manifest directory")
                    .to_path_buf(),
            )
        })
        .collect()
}

/// The library crate names of every package in `cargo metadata` JSON that is neither a workspace
/// member nor upstream `rs-matter-controller`, hyphens as underscores.
fn external_crate_names(metadata: &serde_json::Value) -> BTreeSet<String> {
    let members: BTreeSet<&str> = metadata["workspace_members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect();
    metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|package| {
            package["id"]
                .as_str()
                .is_some_and(|id| !members.contains(id))
                && package["name"] != UPSTREAM_CONTROLLER_PACKAGE
        })
        .flat_map(|package| package["targets"].as_array().into_iter().flatten())
        .filter(|target| {
            target["kind"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .any(|kind| kind.contains("lib") || kind == "proc-macro")
        })
        .filter_map(|target| target["name"].as_str())
        .map(|name| name.replace('-', "_"))
        .collect()
}

#[test]
fn schedule_1_docs_cite_only_existing_rust_items() {
    let root = repo_root();
    let mut document_paths: Vec<PathBuf> = fs::read_dir(root.join("docs").join("adr"))
        .expect("read docs/adr")
        .map(|entry| entry.expect("docs/adr entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .map(|path| {
            path.strip_prefix(&root)
                .expect("docs/adr lies under the repository root")
                .to_path_buf()
        })
        .collect();
    document_paths.sort();
    assert!(
        !document_paths.is_empty(),
        "docs/adr must hold the ADRs whose citations this check reads"
    );
    document_paths.extend(DOCS_CITING_RUST_ITEMS.map(PathBuf::from));
    let documents: Vec<(PathBuf, String)> = document_paths
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(root.join(&path))
                .unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()));
            (path, text)
        })
        .collect();

    let metadata = cargo_metadata_with_resolve(&root);
    let mut sources = Vec::new();
    for (package_name, package_dir) in workspace_member_packages(&metadata) {
        sources.extend(package_rust_sources(
            &package_dir,
            &package_name,
            &root,
            workspace_source_kind,
        ));
    }
    let upstream_manifests = upstream_controller_manifests(&metadata).unwrap_or_else(|err| {
        panic!("cannot resolve the upstream `{UPSTREAM_CONTROLLER_PACKAGE}` sources: {err}")
    });
    let mut upstream_dirs = Vec::new();
    for manifest in upstream_manifests.keys() {
        let package_dir = manifest.parent().expect("upstream manifest directory");
        // Upstream paths as upstream's repository spells them (`crates/rs-matter-controller/..`).
        let path_base = package_dir.ancestors().nth(2).unwrap_or(package_dir);
        sources.extend(package_rust_sources(
            package_dir,
            UPSTREAM_CONTROLLER_PACKAGE,
            path_base,
            |_| RustSourceKind::Upstream,
        ));
        upstream_dirs.push(package_dir.display().to_string());
    }
    for kind in [
        RustSourceKind::WorkspaceProduction,
        RustSourceKind::Upstream,
    ] {
        assert!(
            sources.iter().any(|source| source.kind == kind),
            "read no {kind:?} Rust source (upstream from {upstream_dirs:?}), so citations cannot \
             be resolved"
        );
    }
    let index = RustItemIndex::from_sources(&sources);
    let external_crates = external_crate_names(&metadata);
    let report = docs_rust_citation_violations(
        &documents,
        &index,
        &CitationExemptions {
            external_crates: &external_crates,
            forbidden_synonyms: &FORBIDDEN_GLOSSARY_SYNONYMS,
            non_item_names: &NON_ITEM_NAMES,
        },
    );
    assert!(
        report.citations > 0,
        "found no identifier-like code span in the {} documents, so the span reader is broken",
        documents.len()
    );
    assert!(
        report.violations.is_empty(),
        "Schedule 1 docs citation check failed: every backticked Rust name in `docs/adr/*.md`, \
         `AGENTS.md`, and `CODING_STANDARDS.md` must resolve to a declaration of the workspace or \
         of upstream `{UPSTREAM_CONTROLLER_PACKAGE}` (read from {}), or pass a named exemption \
         (`CODING_STANDARDS.md` Section 5). Fix or mark each citation:\n{}",
        upstream_dirs.join(", "),
        report.violations.join("\n")
    );

    // An unused entry's violation names its line, so each line must hold the entry's invocation.
    let guardrail_text = fs::read_to_string(root.join(DOCS_CITE_GUARDRAIL_PATH))
        .unwrap_or_else(|err| panic!("read `{DOCS_CITE_GUARDRAIL_PATH}`: {err}"));
    let guardrail_lines: Vec<&str> = guardrail_text.lines().collect();
    for entry in &NON_ITEM_NAMES {
        let line = usize::try_from(entry.line).expect("a line number fits in usize");
        assert!(
            line.checked_sub(1)
                .and_then(|index| guardrail_lines.get(index))
                .is_some_and(|text| text.contains("non_item_name!(")),
            "{DOCS_CITE_GUARDRAIL_PATH}:{line}: the `NON_ITEM_NAMES` entry `{}` must be written \
             with `non_item_name!`, which records this line",
            entry.name
        );
    }
}

/// An index of synthetic `(path, module, kind, text)` sources.
fn synthetic_rust_index(sources: &[(&str, &str, RustSourceKind, &str)]) -> RustItemIndex {
    let sources: Vec<RustSource> = sources
        .iter()
        .map(|&(path, module, kind, text)| RustSource {
            path: PathBuf::from(path),
            module: module.to_string(),
            kind,
            text: text.to_string(),
        })
        .collect();
    RustItemIndex::from_sources(&sources)
}

/// The violations of synthetic `(path, text)` documents against `index`, with `serde_json` as the
/// only external crate and `mock_device` as the only forbidden synonym.
fn synthetic_citation_violations(
    documents: &[(&str, &str)],
    index: &RustItemIndex,
    non_item_names: &[NonItemName],
) -> Vec<String> {
    let documents: Vec<(PathBuf, String)> = documents
        .iter()
        .map(|&(path, text)| (PathBuf::from(path), text.to_string()))
        .collect();
    let external_crates = BTreeSet::from(["serde_json".to_string()]);
    docs_rust_citation_violations(
        &documents,
        index,
        &CitationExemptions {
            external_crates: &external_crates,
            forbidden_synonyms: &["mock_device"],
            non_item_names,
        },
    )
    .violations
}

fn assert_violation_names(violation: &str, parts: &[&str]) {
    for part in parts {
        assert!(violation.contains(part), "missing `{part}` in: {violation}");
    }
}

#[test]
fn bite_docs_cite_check_rejects_a_renamed_function() {
    // ADR-0003 line 107 at `36c6997` cited the name that ticket 34 renamed.
    let index = synthetic_rust_index(&[(
        "crates/rs-matter-ws-controller/src/handler.rs",
        "handler",
        RustSourceKind::WorkspaceProduction,
        "impl WebSocketControllerHandler {\n    fn attributes_rebuilt_from_records(&self) {}\n}\n",
    )]);
    let stale = "# ADR-0003\n\n- Only `commissioning_session_attributes` rebuilds attributes.\n";
    let violations =
        synthetic_citation_violations(&[("docs/adr/0003-demo.md", stale)], &index, &[]);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_violation_names(
        &violations[0],
        &[
            "docs/adr/0003-demo.md:3: `commissioning_session_attributes` resolves to no Rust item",
            "cite the item's current name",
            "append `<!-- historical: commissioning_session_attributes -->` to the line",
            "add it to `NON_ITEM_NAMES` in `crates/rs-matter-ws-client/tests/repo_guardrails.rs`",
        ],
    );

    let fixed = stale.replace(
        "commissioning_session_attributes",
        "attributes_rebuilt_from_records",
    );
    let violations =
        synthetic_citation_violations(&[("docs/adr/0003-demo.md", &fixed)], &index, &[]);
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn bite_docs_cite_check_rejects_a_renamed_snapshot_field() {
    // CODING_STANDARDS.md line 109 at `ac9937e` named fields the snapshot never had.
    let index = synthetic_rust_index(&[(
        "crates/rs-matter-ws-controller/src/codec.rs",
        "codec",
        RustSourceKind::WorkspaceProduction,
        "#[derive(Debug, Clone)]\n#[serde(deny_unknown_fields)]\npub struct ClusterCodecRegistrySnapshot {\n    \
         pub standard_cluster_count: usize,\n    pub custom_cluster_count: usize,\n    \
         pub(crate) standard_cluster_ids: Vec<u32>,\n}\n",
    )]);
    let document = "- Reports `standard_cluster_count` and `custom_vendor_cluster_count`.\n\
                    - Field `ClusterCodecRegistrySnapshot::total_registered_clusters`.\n\
                    - Field `ClusterCodecRegistrySnapshot::standard_cluster_ids`.\n";
    let violations =
        synthetic_citation_violations(&[("CODING_STANDARDS.md", document)], &index, &[]);
    assert_eq!(violations.len(), 2, "{violations:#?}");
    assert_violation_names(
        &violations[0],
        &[
            "CODING_STANDARDS.md:1: `custom_vendor_cluster_count` resolves to no Rust item",
            "<!-- historical: custom_vendor_cluster_count -->",
        ],
    );
    assert_violation_names(
        &violations[1],
        &[
            "CODING_STANDARDS.md:2: `ClusterCodecRegistrySnapshot::total_registered_clusters`",
            "`ClusterCodecRegistrySnapshot` declares no `total_registered_clusters`",
            "(it declares `custom_cluster_count`, `standard_cluster_count`, `standard_cluster_ids`)",
            "<!-- historical: ClusterCodecRegistrySnapshot::total_registered_clusters -->",
        ],
    );
}

#[test]
fn bite_docs_cite_check_resolves_paths_segment_by_segment() {
    let index = synthetic_rust_index(&[
        (
            "crates/matter-rs-server/src/cli.rs",
            "cli",
            RustSourceKind::WorkspaceProduction,
            "pub enum ResolvedBindTarget {\n    Tcp(SocketAddr),\n    Unix(PathBuf),\n}\n\
             pub type ListenTarget = ResolvedBindTarget;\n\
             pub enum ServerErrorCode {\n    InvalidArguments = 8,\n    StackError = (1 << 3) + 1,\n}\n",
        ),
        (
            "crates/rs-matter-ws-controller/src/handler.rs",
            "handler",
            RustSourceKind::WorkspaceProduction,
            "pub use crate::node_availability::{\n    \
             RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY, next_node_availability,\n};\n",
        ),
        (
            "crates/rs-matter-ws-controller/src/node_availability.rs",
            "node_availability",
            RustSourceKind::WorkspaceProduction,
            "pub fn next_node_availability() {}\npub const RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY: u8 = 2;\n",
        ),
        (
            "crates/rs-matter-controller/src/lib.rs",
            "rs_matter_controller",
            RustSourceKind::Upstream,
            "pub mod rs_matter;\n",
        ),
        (
            "crates/rs-matter-controller/src/rs_matter.rs",
            "rs_matter",
            RustSourceKind::Upstream,
            // Upstream's raw module name, assembled so the Edition 2024 hygiene check, which
            // accepts it only after `cert::`, does not match it here.
            concat!(
                "pub mod cert {\n    pub mod r#",
                "gen {\n        pub struct CertBuilder;\n    }\n}\n"
            ),
        ),
        (
            "crates/rs-matter-controller/src/clusters.rs",
            "clusters",
            RustSourceKind::Upstream,
            "macro_rules! define_cluster_handle {\n    ($cluster:ident) => {\n        \
             pub struct $cluster;\n    };\n}\ndefine_cluster_handle!(TimeSynchronization);\n\
             impl TimeSynchronization {\n    pub const CMD_SET_UTC_TIME: u32 = 0x00;\n}\n",
        ),
    ]);
    let document = [
        "Binds `ListenTarget::Unix(path)` and `ResolvedBindTarget::Tcp`.",
        "Fails with `ServerErrorCode::Unix`.",
        "Re-exported as `handler::next_node_availability` and `crate::handler::next_node_availability`.",
        "Imports `rs_matter_controller::rs_matter::cert::r#gen::CertBuilder`.",
        "Sends `TimeSynchronization::CMD_SET_UTC_TIME` and `clusters::TimeSynchronization`.",
        "Calls `Nonexistent::thing` and `handler::missing_function()`.",
        "Reads `next_node_availability::field`.",
    ]
    .join("\n");
    let violations =
        synthetic_citation_violations(&[("docs/adr/0002-demo.md", &document)], &index, &[]);
    assert_eq!(violations.len(), 4, "{violations:#?}");
    // A last-segment check would accept this: `ResolvedBindTarget` has a `Unix` variant.
    assert_violation_names(
        &violations[0],
        &[
            "docs/adr/0002-demo.md:2: `ServerErrorCode::Unix` resolves to no Rust item",
            "`ServerErrorCode` declares no `Unix` (it declares `InvalidArguments`, `StackError`)",
        ],
    );
    assert_violation_names(
        &violations[1],
        &[
            "docs/adr/0002-demo.md:6: `Nonexistent::thing`",
            "`Nonexistent` is no crate, module, or type",
            "write an external item with its crate path",
            "add it to `NON_ITEM_NAMES`",
        ],
    );
    assert_violation_names(
        &violations[2],
        &[
            "docs/adr/0002-demo.md:6: `handler::missing_function()`",
            "`handler` declares no `missing_function` (it declares \
             `RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY`, `next_node_availability`)",
            "<!-- historical: handler::missing_function -->",
        ],
    );
    assert_violation_names(
        &violations[3],
        &[
            "docs/adr/0002-demo.md:7: `next_node_availability::field`",
            "`next_node_availability` is no crate, module, or type",
        ],
    );
}

#[test]
fn bite_docs_cite_check_accepts_marked_historical_names() {
    let index = synthetic_rust_index(&[(
        "crates/matter-rs-server/src/cli.rs",
        "cli",
        RustSourceKind::WorkspaceProduction,
        "pub fn prepare_unix_socket_path(path: &Path) {}\npub enum ListenTarget { Unix }\n",
    )]);
    let document = "\
On 2026-11-09, `remove_stale_socket(&path)` became `prepare_unix_socket_path`. <!-- historical: remove_stale_socket -->
Ticket 34 renamed `commissioning_session_attributes` and `OldSnapshot::high_water`. <!-- historical: commissioning_session_attributes --> <!-- historical: OldSnapshot::high_water -->
A comment inside a code span is text, not a marker: write `<!-- historical: NAME -->`.
";
    let violations =
        synthetic_citation_violations(&[("docs/adr/0001-demo.md", document)], &index, &[]);
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn bite_docs_cite_check_rejects_markers_that_resolve_or_name_no_citation() {
    let index = synthetic_rust_index(&[(
        "crates/rs-matter-ws-client/src/lib.rs",
        "rs_matter_ws_client",
        RustSourceKind::WorkspaceProduction,
        "pub fn attributes_rebuilt_from_records() {}\npub const COMMAND: &str = \"get_log_level\";\n",
    )]);
    let document = "\
Renamed to `attributes_rebuilt_from_records`. <!-- historical: attributes_rebuilt_from_records -->
The alias `get_log_level` stays. <!-- historical: get_log_level -->
No citation here. <!-- historical: commissioning_session_attributes -->
";
    let violations =
        synthetic_citation_violations(&[("docs/adr/0003-demo.md", document)], &index, &[]);
    assert_eq!(violations.len(), 3, "{violations:#?}");
    assert_violation_names(
        &violations[0],
        &[
            "docs/adr/0003-demo.md:1: `attributes_rebuilt_from_records` is marked \
             `<!-- historical: attributes_rebuilt_from_records -->` but resolves as a declaration",
            "remove the marker",
        ],
    );
    assert_violation_names(
        &violations[1],
        &[
            "docs/adr/0003-demo.md:2: `get_log_level` is marked",
            "resolves as a string literal of the workspace's production code",
            "remove the marker",
        ],
    );
    assert_violation_names(
        &violations[2],
        &[
            "docs/adr/0003-demo.md:3: `<!-- historical: commissioning_session_attributes -->` marks \
             no identifier-like code span of its line",
            "remove it",
        ],
    );
}

#[test]
fn bite_docs_cite_check_rejects_an_item_cited_with_a_file_that_only_reexports_it() {
    // ADR-0002 line 88 at `36c6997` placed the function in the file that only re-exports it.
    let index = synthetic_rust_index(&[
        (
            "crates/rs-matter-ws-controller/src/handler.rs",
            "handler",
            RustSourceKind::WorkspaceProduction,
            "pub use crate::node_availability::next_node_availability;\n",
        ),
        (
            "crates/rs-matter-ws-controller/src/node_availability.rs",
            "node_availability",
            RustSourceKind::WorkspaceProduction,
            "pub fn next_node_availability(previous: bool) -> bool { previous }\n",
        ),
    ]);
    let document = "\
- One function, `next_node_availability` in `crates/rs-matter-ws-controller/src/handler.rs`.
- One function, `next_node_availability` in `crates/rs-matter-ws-controller/src/node_availability.rs`.
- One function, `next_node_availability` in `crates/rs-matter-ws-controller/src/availability.rs`.
";
    let violations =
        synthetic_citation_violations(&[("docs/adr/0002-demo.md", document)], &index, &[]);
    assert_eq!(violations.len(), 2, "{violations:#?}");
    assert_violation_names(
        &violations[0],
        &[
            "docs/adr/0002-demo.md:1: `next_node_availability` is cited in \
             `crates/rs-matter-ws-controller/src/handler.rs`, which does not declare \
             `next_node_availability` (a `use` re-export does not count)",
            "cite the file that declares `next_node_availability`: \
             `crates/rs-matter-ws-controller/src/node_availability.rs`",
        ],
    );
    assert_violation_names(
        &violations[1],
        &[
            "docs/adr/0002-demo.md:3: `next_node_availability` is cited in \
             `crates/rs-matter-ws-controller/src/availability.rs`, which is no Rust source",
            "`crates/rs-matter-ws-controller/src/node_availability.rs`",
        ],
    );
}

#[test]
fn bite_docs_cite_check_accepts_each_named_exemption() {
    let index = synthetic_rust_index(&[(
        "crates/rs-matter-ws-client/src/lib.rs",
        "rs_matter_ws_client",
        RustSourceKind::WorkspaceProduction,
        "pub fn parse(name: &str) -> u8 {\n    match name {\n        \"get_log_level\" => 1,\n        \
         \"STORAGE_PATH\" => 2,\n        \"partsList\" => 3,\n        \"setUtcTime\" => 4,\n        \
         _ => 0,\n    }\n}\n",
    )]);
    let non_item_names = [
        non_item_name!("File", ExternalRustItem, "std::fs::File"),
        non_item_name!("unsafe_code", Toolchain, "rustc lint"),
        non_item_name!("GIT_DIR", EnvironmentVariable, "read by git"),
        non_item_name!(
            "InvokeRequest",
            MatterSpecification,
            "Interaction Model invoke action"
        ),
        non_item_name!("TlvEpochS", ReferenceImplementation, "matter.js TLV type"),
        non_item_name!("SUN_LEN", OperatingSystem, "POSIX `sys/un.h` macro"),
    ];
    let document = "\
Data names: `get_log_level`, `STORAGE_PATH`, `PartsList`, and `SetUTCTime`.
External crates: `serde_json`, `serde_json::from_slice`, and `std::env::set_var`; a primitive: `f32::from_bits`.
A forbidden synonym: `mock_device`.
Non-items: `File::try_lock`, `unsafe_code`, `GIT_DIR`, `InvokeRequest`, `TlvEpochS`, and `SUN_LEN`.
";
    let violations = synthetic_citation_violations(
        &[("CODING_STANDARDS.md", document)],
        &index,
        &non_item_names,
    );
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn bite_docs_cite_check_admits_data_names_only_as_bare_production_literals() {
    let index = synthetic_rust_index(&[
        (
            "crates/rs-matter-ws-client/src/lib.rs",
            "rs_matter_ws_client",
            RustSourceKind::WorkspaceProduction,
            "pub enum ApiCommand { GetIcdState }\npub const NAME: &str = \"get_icd_state\";\n\
             #[cfg(test)]\nmod tests {\n    const BELOW_CFG_TEST: &str = \"test_module_literal\";\n}\n",
        ),
        (
            "crates/rs-matter-ws-client/tests/wire.rs",
            "wire",
            RustSourceKind::WorkspaceTest,
            "const NAME: &str = \"test_only_literal\";\n",
        ),
        (
            "crates/rs-matter-controller/src/lib.rs",
            "rs_matter_controller",
            RustSourceKind::Upstream,
            "const NAME: &str = \"upstream_only_literal\";\n",
        ),
    ]);
    let document = "\
Bare: `get_icd_state`.
Call: `get_icd_state()`.
Paths: `ApiCommand::get_icd_state` and `wire_names::get_icd_state`.
Not data: `test_module_literal`, `test_only_literal`, and `upstream_only_literal`.
";
    let violations =
        synthetic_citation_violations(&[("docs/adr/0002-demo.md", document)], &index, &[]);
    assert_eq!(violations.len(), 6, "{violations:#?}");
    assert_violation_names(
        &violations[0],
        &[
            "docs/adr/0002-demo.md:2: `get_icd_state()` resolves to no Rust item",
            "the string literal `\"get_icd_state\"` of the workspace's production code admits only \
             a bare citation",
            "cite the data name bare, as `get_icd_state`",
        ],
    );
    assert_violation_names(
        &violations[1],
        &["`ApiCommand` declares no `get_icd_state` (it declares `GetIcdState`)"],
    );
    assert_violation_names(
        &violations[2],
        &["`wire_names` is no crate, module, or type"],
    );
    for (violation, name) in violations[3..].iter().zip([
        "test_module_literal",
        "test_only_literal",
        "upstream_only_literal",
    ]) {
        assert_violation_names(
            violation,
            &[&format!(
                "docs/adr/0002-demo.md:4: `{name}` resolves to no Rust item"
            )],
        );
    }
}

#[test]
fn bite_docs_cite_check_admits_no_data_name_cited_as_a_macro() {
    for (span, form) in [
        ("get_icd_state", CitationForm::Bare),
        ("get_icd_state(node_id)", CitationForm::Call),
        ("get_icd_state!", CitationForm::Macro),
        ("get_icd_state!(node_id)", CitationForm::Macro),
    ] {
        let citation = RustCitation::parse(span).expect("an identifier-like span");
        assert_eq!(
            (citation.name(), citation.form),
            ("get_icd_state".to_string(), form),
            "{span}"
        );
    }
    let index = synthetic_rust_index(&[(
        "crates/rs-matter-ws-client/src/lib.rs",
        "rs_matter_ws_client",
        RustSourceKind::WorkspaceProduction,
        "pub const NAME: &str = \"get_icd_state\";\n\
         macro_rules! define_cluster_handle {\n    ($cluster:ident) => {};\n}\n",
    )]);
    let document = "\
Bare: `get_icd_state`; declared macros: `define_cluster_handle!` and `define_cluster_handle!(TimeSynchronization)`.
Macros: `get_icd_state!` and `get_icd_state!(node_id)`.
";
    let violations =
        synthetic_citation_violations(&[("docs/adr/0002-demo.md", document)], &index, &[]);
    assert_eq!(violations.len(), 2, "{violations:#?}");
    for (violation, span) in violations
        .iter()
        .zip(["get_icd_state!", "get_icd_state!(node_id)"])
    {
        assert_violation_names(
            violation,
            &[
                &format!("docs/adr/0002-demo.md:2: `{span}` resolves to no Rust item"),
                "admits only a bare citation, not a call or a macro",
                "cite the data name bare, as `get_icd_state`",
            ],
        );
    }
}

#[test]
fn bite_docs_cite_check_rejects_unused_or_shadowed_non_item_names() {
    let index = synthetic_rust_index(&[(
        "crates/matter-rs-server/src/cli.rs",
        "cli",
        RustSourceKind::WorkspaceProduction,
        "fn symlink_metadata(path: &Path) {}\n",
    )]);
    // Synthetic lines, which the violations must name.
    let non_item_names = [
        NonItemName {
            name: "LockFile",
            rule: NonItemRule::OperatingSystem,
            origin: "Windows file locking API",
            line: 41,
        },
        NonItemName {
            name: "symlink_metadata",
            rule: NonItemRule::ExternalRustItem,
            origin: "std::fs::symlink_metadata",
            line: 42,
        },
    ];
    let document = "Checks `symlink_metadata(&path)`.\n";
    let violations = synthetic_citation_violations(
        &[("docs/adr/0001-demo.md", document)],
        &index,
        &non_item_names,
    );
    assert_eq!(violations.len(), 2, "{violations:#?}");
    assert_violation_names(
        &violations[0],
        &[
            "crates/rs-matter-ws-client/tests/repo_guardrails.rs:41: the `NON_ITEM_NAMES` entry \
             `LockFile` (OperatingSystem: Windows file locking API) admits no citation",
            "remove the entry",
        ],
    );
    assert_violation_names(
        &violations[1],
        &[
            "crates/rs-matter-ws-client/tests/repo_guardrails.rs:42: the `NON_ITEM_NAMES` entry \
             `symlink_metadata` (ExternalRustItem: std::fs::symlink_metadata) admits no citation",
            "a declaration resolves each citation of it",
        ],
    );
}

#[test]
fn bite_docs_cite_check_reads_only_identifier_spans_outside_fenced_code() {
    let index = synthetic_rust_index(&[]);
    let document = "\
Not names: `--storage-path`, `\"hex:00\"`, `0..=65535`, `Noc`, `node`, `Vec<Foo>`, `name: Type`, `f(a)(b)`.
Double backticks: `` `missing_inside_double_backticks` ``, and a lone ` backtick.

```rust
fn fenced_code_is_not_checked() { missing_function_name(); }
```

~~~
`missing_in_tilde_fence`
~~~

  ```toml
  missing_toml_key = \"x\"
  ```

Checked: `missing_function_name(arg, other)` and `MISSING_CONSTANT`.
```not_a_fence``` keeps `missing_after_inline_code` checked.
";
    let violations = synthetic_citation_violations(&[("AGENTS.md", document)], &index, &[]);
    assert_eq!(violations.len(), 4, "{violations:#?}");
    assert_violation_names(
        &violations[0],
        &[
            "AGENTS.md:16: `missing_function_name(arg, other)` resolves to no Rust item",
            "declares `missing_function_name`",
            "<!-- historical: missing_function_name -->",
        ],
    );
    assert_violation_names(
        &violations[1],
        &["AGENTS.md:16: `MISSING_CONSTANT` resolves to no Rust item"],
    );
    // A line that opens with three backticks but holds another one is inline code, not a fence.
    assert_violation_names(
        &violations[2],
        &["AGENTS.md:17: `not_a_fence` resolves to no Rust item"],
    );
    assert_violation_names(
        &violations[3],
        &["AGENTS.md:17: `missing_after_inline_code` resolves to no Rust item"],
    );
}

#[test]
fn bite_docs_cite_check_index_ignores_comments_strings_and_char_literals() {
    let index = synthetic_rust_index(&[(
        "crates/rs-matter-ws-client/src/lib.rs",
        "rs_matter_ws_client",
        RustSourceKind::WorkspaceTest,
        r####"
// fn commented_out_function() {}
/* struct BlockCommented; /* nested */ fn nested_comment_function() {} */
/// Doc comment naming `doc_comment_name`.
pub fn real_function(build_fn: impl Fn() -> u8, mut other_param: u8) {
    let text = "fn string_literal_function() {}";
    let raw = r#"struct RawStringStruct { "# ;
    let quote = '"';
    let brace = '{';
    fn nested_function<'a>(label: &'a str) {}
}
pub enum WireEvent {
    Disconnected { connection_handle: u16, reason: Option<String> },
    Pong,
}
"####,
    )]);
    let document = "\
Declared: `real_function`, `build_fn`, `other_param`, `nested_function`, `connection_handle`, `WireEvent::Disconnected`, `WireEvent::Pong`.
Not declared: `commented_out_function`, `BlockCommented`, `nested_comment_function`, `doc_comment_name`, `string_literal_function`, `RawStringStruct`.
";
    let violations =
        synthetic_citation_violations(&[("CODING_STANDARDS.md", document)], &index, &[]);
    let rejected: Vec<&str> = violations
        .iter()
        .map(|violation| {
            violation
                .split('`')
                .nth(1)
                .expect("a violation names its citation")
        })
        .collect();
    assert_eq!(
        rejected,
        [
            "commented_out_function",
            "BlockCommented",
            "nested_comment_function",
            "doc_comment_name",
            "string_literal_function",
            "RawStringStruct",
        ],
        "{violations:#?}"
    );
}
