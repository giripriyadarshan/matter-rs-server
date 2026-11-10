//! Dependency guardrails for the shared dependency major upgrades
//! (`.scratch/dependency-major-upgrades/spec.md`, Implementation Decisions 2, 4, and 6, recorded
//! in `docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md`).
//!
//! Each guardrail is a pure checker over its inputs (manifest text, source text, `cargo metadata`
//! JSON, digests, or per-commit file lists) that returns violation messages. Every
//! `dependency_*` test runs one checker over the live repository, and the `bite_*` tests prove
//! each checker against synthetic inputs: at least one deliberate violation, asserted together
//! with its message parts, and one passing case. Nothing here writes to the working tree: bite
//! tests never mutate it (`docs/agents/parallel-work.md` rule 5), and `cargo metadata` runs with
//! `--locked`, so Cargo fails instead of rewriting `Cargo.lock`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SPEC_PATH: &str = ".scratch/dependency-major-upgrades/spec.md";
const ADR_0005_PATH: &str =
    "docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md";
const THIS_FILE: &str = "crates/rs-matter-ws-client/tests/dependency_guardrails.rs";
const UPSTREAM_PACKAGE: &str = "rs-matter-controller";
const HTTP_CLIENT_FACTORY_PATH: &str = "crates/rs-matter-ws-controller/src/http_client.rs";
const TLS_CRYPTO_PROVIDERS: [&str; 2] = ["ring", "aws-lc-rs"];
/// The TLS crypto provider the resolved graph may hold in this phase: `ring` before Phase 2. The
/// Phase 2 bump (`.scratch/dependency-major-upgrades/issues/09-phase-2-shared-dependency-bump.md`)
/// flips it to `aws-lc-rs`.
const EXPECTED_TLS_CRYPTO_PROVIDER: &str = "ring";
const COMPAT_FIXTURES_DIR: &str = "fixtures/compat";
/// Files of a fixture set that its `SHA256SUMS` does not pin: the digest list itself and the
/// provenance notes.
const UNPINNED_SET_FILES: [&str; 2] = ["SHA256SUMS", "README.md"];

/// Source files of one workspace member, keyed by path relative to the member directory.
type MemberSources = BTreeMap<String, String>;

// Repository and `cargo metadata` access.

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
        let path = entry.expect("dir entry").path();
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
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

/// `path` relative to `base` with `/` separators, or all of `path` when it lies outside `base`.
fn relative_path(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("read `{}`: {err}", path.display()))
}

/// Every `.rs` file under `dir`, keyed by its path relative to `base`.
fn rust_sources(dir: &Path, base: &Path) -> BTreeMap<String, String> {
    let mut files = Vec::new();
    collect_files(dir, &mut files);
    files
        .into_iter()
        .filter(|file| file.extension().is_some_and(|ext| ext == "rs"))
        .map(|file| (relative_path(&file, base), read_text(&file)))
        .collect()
}

/// Full `cargo metadata` of the workspace for the host platform, loaded once per test binary.
/// `--filter-platform` keeps an offline run from needing packages of other targets (such as the
/// wasm-only `js-sys`), and `--locked` makes Cargo fail instead of rewriting `Cargo.lock`.
fn workspace_metadata() -> &'static Value {
    static METADATA: OnceLock<Value> = OnceLock::new();
    METADATA.get_or_init(|| {
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let rustc_version = Command::new(&rustc)
            .arg("-vV")
            .output()
            .expect("run `rustc -vV`");
        assert!(
            rustc_version.status.success(),
            "`rustc -vV` failed:\n{}",
            String::from_utf8_lossy(&rustc_version.stderr)
        );
        let host = String::from_utf8_lossy(&rustc_version.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .map(|host| host.trim().to_string())
            .expect("`rustc -vV` reports a `host:` line");
        let output = Command::new(env!("CARGO"))
            .current_dir(repo_root())
            .args(["metadata", "--format-version", "1", "--locked", "--offline"])
            .args(["--filter-platform", &host])
            .output()
            .expect("run cargo metadata");
        assert!(
            output.status.success(),
            "`cargo metadata --format-version 1 --locked --offline --filter-platform {host}` \
             failed. Either a member manifest and `Cargo.lock` disagree (the manifest owner \
             updates the lockfile; during a parallel wave another agent may be mid-edit, so wait \
             and retry, docs/agents/parallel-work.md rules 3 and 8), or the local registry cache \
             lacks a package (run `cargo fetch`):\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("parse cargo metadata JSON")
    })
}

/// A workspace member as `cargo metadata` reports it.
struct Member<'a> {
    id: &'a str,
    name: &'a str,
    manifest_path: PathBuf,
    package: &'a Value,
}

impl Member<'_> {
    fn dir(&self) -> &Path {
        self.manifest_path.parent().unwrap_or_else(|| Path::new(""))
    }
}

/// The workspace members of `metadata`, sorted by manifest path.
fn workspace_members(metadata: &Value) -> Result<Vec<Member<'_>>, String> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or("`cargo metadata` JSON has no `packages` array")?;
    let member_ids = metadata["workspace_members"]
        .as_array()
        .ok_or("`cargo metadata` JSON has no `workspace_members` array")?;
    let mut members = Vec::new();
    for member_id in member_ids {
        let id = member_id
            .as_str()
            .ok_or("`cargo metadata` `workspace_members` holds a non-string id")?;
        let package = packages
            .iter()
            .find(|package| package["id"] == *member_id)
            .ok_or_else(|| {
                format!("workspace member `{id}` is missing from `cargo metadata` `packages`")
            })?;
        members.push(Member {
            id,
            name: package["name"].as_str().unwrap_or(id),
            manifest_path: PathBuf::from(package["manifest_path"].as_str().unwrap_or_default()),
            package,
        });
    }
    if members.is_empty() {
        return Err("`cargo metadata` reports no workspace members".to_string());
    }
    members.sort_by(|a, b| a.manifest_path.cmp(&b.manifest_path));
    Ok(members)
}

fn workspace_root(metadata: &Value) -> PathBuf {
    PathBuf::from(metadata["workspace_root"].as_str().unwrap_or_default())
}

fn metadata_packages(metadata: &Value) -> &[Value] {
    metadata["packages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn members_or_panic(metadata: &Value) -> Vec<Member<'_>> {
    workspace_members(metadata).unwrap_or_else(|err| panic!("{err}"))
}

/// Builds the assertion message of a live guardrail test: what failed, which rule, and how to fix.
fn guardrail_report(guardrail: &str, citation: &str, violations: &[String]) -> String {
    format!(
        "Dependency guardrail `{guardrail}` failed ({citation}; the contributor rules are in \
         `CODING_STANDARDS.md` Section 7). Each line says what is wrong, where, and how to fix \
         it:\n{}",
        violations.join("\n")
    )
}

// Rule citations, one per guardrail. Each checker's violation messages and its live test's
// failure report use the same function, so the two can never cite different rules.

fn unused_or_misplaced_dependencies_citation() -> String {
    format!(
        "{SPEC_PATH} Implementation Decision 4: no unused or misplaced direct dependencies; \
         {ADR_0005_PATH}"
    )
}

fn workspace_inheritance_citation() -> String {
    format!("{SPEC_PATH} Implementation Decisions 3 and 4; {ADR_0005_PATH}")
}

fn upstream_lockstep_citation() -> String {
    format!("{SPEC_PATH} Implementation Decisions 2 and 4; {ADR_0005_PATH}")
}

fn tls_crypto_provider_citation() -> String {
    format!("{SPEC_PATH} Implementation Decisions 4 and 5; {ADR_0005_PATH}")
}

fn http_client_factory_citation() -> String {
    format!("{SPEC_PATH} Implementation Decisions 4 and 5; {ADR_0005_PATH}")
}

fn compat_fixtures_citation() -> String {
    format!(
        "{SPEC_PATH} Implementation Decision 6 and US 28; {ADR_0005_PATH}; \
         `{COMPAT_FIXTURES_DIR}/README.md`"
    )
}

// A small Rust lexer shared by guardrails 1 and 5.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    Ident,
    Punct,
    /// A string, byte string, raw string, or character literal; its text is the raw content.
    Literal,
    Lifetime,
    Number,
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    text: String,
    line: usize,
}

impl Token {
    fn is_punct(&self, punct: &str) -> bool {
        self.kind == TokenKind::Punct && self.text == punct
    }

    fn is_ident(&self, ident: &str) -> bool {
        self.kind == TokenKind::Ident && self.text == ident
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn ident_end(chars: &[char], start: usize) -> usize {
    let mut end = start;
    while chars.get(end).is_some_and(|&c| is_ident_continue(c)) {
        end += 1;
    }
    end
}

/// Index just past the (possibly nested) block comment that starts at `chars[start]`.
fn block_comment_end(chars: &[char], start: usize) -> usize {
    let mut depth = 0usize;
    let mut at = start;
    while at < chars.len() {
        if chars[at] == '/' && chars.get(at + 1) == Some(&'*') {
            depth += 1;
            at += 2;
        } else if chars[at] == '*' && chars.get(at + 1) == Some(&'/') {
            depth = depth.saturating_sub(1);
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    chars.len()
}

/// The string-like literal starting at `chars[start]` (`"..."`, `b"..."`, `c"..."`, `r"..."`,
/// `r#"..."#`, `br#"..."#`, `cr#"..."#`, or `b'x'`): its raw content and the index just past it.
fn quoted_literal(chars: &[char], start: usize) -> Option<(String, usize)> {
    let at = |offset: usize| chars.get(start + offset).copied();
    let (raw, open) = match (at(0)?, at(1), at(2)) {
        ('"', _, _) => (false, start),
        ('b' | 'c', Some('"'), _) => (false, start + 1),
        ('b', Some('\''), _) => {
            let mut end = start + if at(2) == Some('\\') { 4 } else { 3 };
            while chars.get(end).is_some_and(|&c| c != '\'') {
                end += 1;
            }
            let content = chars[start + 2..end.min(chars.len())].iter().collect();
            return Some((content, (end + 1).min(chars.len())));
        }
        ('r', Some('"' | '#'), _) => (true, start + 1),
        ('b' | 'c', Some('r'), Some('"' | '#')) => (true, start + 2),
        _ => return None,
    };
    if !raw {
        let mut end = open + 1;
        while let Some(&c) = chars.get(end) {
            match c {
                '\\' => end += 2,
                '"' => break,
                _ => end += 1,
            }
        }
        let content = chars[open + 1..end.min(chars.len())].iter().collect();
        return Some((content, (end + 1).min(chars.len())));
    }
    let hashes = chars[open..].iter().take_while(|&&c| c == '#').count();
    let quote = open + hashes;
    if chars.get(quote) != Some(&'"') {
        // A raw identifier such as `r#type`, not a raw string.
        return None;
    }
    let mut end = quote + 1;
    while end < chars.len() {
        if chars[end] == '"' && (1..=hashes).all(|offset| chars.get(end + offset) == Some(&'#')) {
            return Some((chars[quote + 1..end].iter().collect(), end + 1 + hashes));
        }
        end += 1;
    }
    Some((chars[quote + 1..].iter().collect(), chars.len()))
}

/// Tokenizes Rust source text without its comments (doc comments included). It keeps enough of
/// the lexical grammar to find paths reliably: identifiers (raw ones without their `r#`), `::`,
/// single-character punctuation, lifetimes, numbers, and string, byte string, raw string, and
/// character literals, whose content never reads as code.
fn lex_rust(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut line = 1;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let start = at;
        let next = chars.get(at + 1).copied();
        let token = if c.is_whitespace() {
            at += 1;
            None
        } else if c == '/' && next == Some('/') {
            while chars.get(at).is_some_and(|&c| c != '\n') {
                at += 1;
            }
            None
        } else if c == '/' && next == Some('*') {
            at = block_comment_end(&chars, at);
            None
        } else if let Some((content, end)) = quoted_literal(&chars, at) {
            at = end;
            Some((TokenKind::Literal, content))
        } else if c == '\'' && next == Some('\\') {
            let mut end = at + 3;
            while chars.get(end).is_some_and(|&c| c != '\'') {
                end += 1;
            }
            let content = chars[at + 1..end.min(chars.len())].iter().collect();
            at = (end + 1).min(chars.len());
            Some((TokenKind::Literal, content))
        } else if c == '\'' && chars.get(at + 2) == Some(&'\'') {
            at += 3;
            Some((
                TokenKind::Literal,
                next.map(String::from).unwrap_or_default(),
            ))
        } else if c == '\'' {
            let end = ident_end(&chars, at + 1);
            let lifetime = chars[at..end].iter().collect();
            at = end;
            Some((TokenKind::Lifetime, lifetime))
        } else if c == 'r'
            && next == Some('#')
            && chars.get(at + 2).is_some_and(|&c| is_ident_start(c))
        {
            let end = ident_end(&chars, at + 2);
            let ident = chars[at + 2..end].iter().collect();
            at = end;
            Some((TokenKind::Ident, ident))
        } else if is_ident_start(c) {
            let end = ident_end(&chars, at);
            let ident = chars[at..end].iter().collect();
            at = end;
            Some((TokenKind::Ident, ident))
        } else if c.is_ascii_digit() {
            let mut end = at;
            while chars.get(end).is_some_and(|&c| {
                is_ident_continue(c)
                    || (c == '.' && chars.get(end + 1).is_some_and(char::is_ascii_digit))
            }) {
                end += 1;
            }
            let number = chars[at..end].iter().collect();
            at = end;
            Some((TokenKind::Number, number))
        } else if c == ':' && next == Some(':') {
            at += 2;
            Some((TokenKind::Punct, "::".to_string()))
        } else {
            at += 1;
            Some((TokenKind::Punct, c.to_string()))
        };
        if let Some((kind, text)) = token {
            tokens.push(Token { kind, text, line });
        }
        line += chars[start..at].iter().filter(|&&c| c == '\n').count();
    }
    tokens
}

/// Index just past the bracket that closes the bracket at `tokens[open]`, counting `()`, `[]`,
/// and `{}` together; `tokens.len()` when it is never closed.
fn skip_balanced(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        if token.kind != TokenKind::Punct {
            continue;
        }
        match token.text.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// Index just past a `#[cfg(test)]` attribute (`#![cfg(test)]` when `inner`) at `tokens[at]`.
fn cfg_test_attribute_end(tokens: &[Token], at: usize, inner: bool) -> Option<usize> {
    let mut expected = vec!["#"];
    if inner {
        expected.push("!");
    }
    expected.extend(["[", "cfg", "(", "test", ")", "]"]);
    for (offset, text) in expected.iter().enumerate() {
        let token = tokens.get(at + offset)?;
        if token.kind == TokenKind::Literal || token.text != *text {
            return None;
        }
    }
    Some(at + expected.len())
}

/// Keywords that can start an item after its attributes and visibility.
const ITEM_KEYWORDS: [&str; 15] = [
    "mod",
    "fn",
    "impl",
    "trait",
    "struct",
    "enum",
    "union",
    "macro_rules",
    "use",
    "const",
    "static",
    "type",
    "extern",
    "async",
    "unsafe",
];
/// Item keywords whose item ends with its `{ .. }` body.
const BLOCK_ITEM_KEYWORDS: [&str; 8] = [
    "mod",
    "fn",
    "impl",
    "trait",
    "struct",
    "enum",
    "union",
    "macro_rules",
];

/// Exclusive end of the item, statement, field, or match arm that starts at `tokens[start]`,
/// right after its `#[cfg(test)]` attribute.
fn gated_item_end(tokens: &[Token], start: usize) -> usize {
    let mut at = start;
    while tokens.get(at).is_some_and(|t| t.is_punct("#"))
        && tokens.get(at + 1).is_some_and(|t| t.is_punct("["))
    {
        at = skip_balanced(tokens, at + 1);
    }
    let mut cursor = at;
    let mut is_item = false;
    let mut ends_with_block = false;
    while let Some(token) = tokens.get(cursor) {
        if token.is_ident("pub") {
            cursor += 1;
            if tokens.get(cursor).is_some_and(|t| t.is_punct("(")) {
                cursor = skip_balanced(tokens, cursor);
            }
        } else if token.kind == TokenKind::Ident && ITEM_KEYWORDS.contains(&token.text.as_str()) {
            ends_with_block |= BLOCK_ITEM_KEYWORDS.contains(&token.text.as_str());
            cursor += 1;
        } else {
            break;
        }
        is_item = true;
    }
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(at) {
        if token.kind != TokenKind::Punct {
            continue;
        }
        match token.text.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" if depth == 0 => return index,
            ")" | "]" | "}" => {
                depth -= 1;
                if depth == 0 && token.text == "}" && ends_with_block {
                    return index + 1;
                }
            }
            ";" if depth == 0 => return index + 1,
            "," if depth == 0 && !is_item => return index + 1,
            _ => {}
        }
    }
    tokens.len()
}

/// Splits `tokens` into production code and test-only code: `#[cfg(test)]` items, or the whole
/// file when it starts with `#![cfg(test)]`.
fn split_cfg_test(tokens: &[Token]) -> (Vec<Token>, Vec<Token>) {
    let mut at = 0;
    while tokens.get(at).is_some_and(|t| t.is_punct("#"))
        && tokens.get(at + 1).is_some_and(|t| t.is_punct("!"))
        && tokens.get(at + 2).is_some_and(|t| t.is_punct("["))
    {
        if cfg_test_attribute_end(tokens, at, true).is_some() {
            return (Vec::new(), tokens.to_vec());
        }
        at = skip_balanced(tokens, at + 2);
    }
    let mut production = Vec::new();
    let mut test = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        if let Some(attribute_end) = cfg_test_attribute_end(tokens, index, false) {
            let end = gated_item_end(tokens, attribute_end);
            test.extend_from_slice(&tokens[index..end]);
            index = end;
        } else {
            production.push(tokens[index].clone());
            index += 1;
        }
    }
    (production, test)
}

/// Rust keywords that are never path segments. They never start a path, and one directly
/// before `::` makes that `::` a leading one (`use ::serde::Serialize`).
const RUST_KEYWORDS: [&str; 36] = [
    "as", "async", "await", "box", "break", "const", "continue", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "static", "struct", "trait", "true", "type", "unsafe", "use", "where",
    "while", "yield",
];

/// Whether `tokens[index]` starts a path instead of continuing one (`a::b`), naming a field or
/// method (`x.b`), or naming a macro metavariable (`$b`).
fn starts_path(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = index.checked_sub(1).and_then(|at| tokens.get(at)) else {
        return true;
    };
    if previous.is_punct(".") || previous.is_punct("$") {
        return false;
    }
    if !previous.is_punct("::") {
        return true;
    }
    // A leading `::` starts a global path unless a path segment precedes it.
    index
        .checked_sub(2)
        .and_then(|at| tokens.get(at))
        .is_none_or(|before| {
            !before.is_punct(">")
                && (before.kind != TokenKind::Ident
                    || RUST_KEYWORDS.contains(&before.text.as_str()))
        })
}

/// The path that starts at `tokens[start]` (`a::b::c`, optionally with a leading `::`), stopping
/// before generic arguments (`::<`) and import lists (`::{`), with the index just past it.
fn path_at(tokens: &[Token], start: usize) -> Option<(Vec<String>, usize)> {
    let mut at = start;
    if tokens.get(at)?.is_punct("::") {
        at += 1;
    }
    let first = tokens
        .get(at)
        .filter(|t| t.kind == TokenKind::Ident && !RUST_KEYWORDS.contains(&t.text.as_str()))?;
    let mut segments = vec![first.text.clone()];
    at += 1;
    while tokens.get(at).is_some_and(|t| t.is_punct("::"))
        && let Some(next) = tokens.get(at + 1).filter(|t| t.kind == TokenKind::Ident)
    {
        segments.push(next.text.clone());
        at += 2;
    }
    Some((segments, at))
}

/// Attribute keys whose string values hold paths (`#[serde(with = "hex")]`).
const PATH_VALUED_ATTRIBUTE_KEYS: [&str; 11] = [
    "with",
    "serialize_with",
    "deserialize_with",
    "crate",
    "remote",
    "bound",
    "default",
    "from",
    "try_from",
    "into",
    "getter",
];

/// Marks the tokens inside `#[..]` and `#![..]` attributes.
fn attribute_mask(tokens: &[Token]) -> Vec<bool> {
    let mut mask = vec![false; tokens.len()];
    let mut index = 0;
    while index < tokens.len() {
        let open = if tokens.get(index + 1).is_some_and(|t| t.is_punct("!")) {
            index + 2
        } else {
            index + 1
        };
        if tokens[index].is_punct("#") && tokens.get(open).is_some_and(|t| t.is_punct("[")) {
            let end = skip_balanced(tokens, open);
            mask[index..end].fill(true);
            index = end;
        } else {
            index += 1;
        }
    }
    mask
}

/// Names that `tokens` use as crates: first segments of `name::..` and `::name::..` paths,
/// `use name;` and `use name as alias;` imports, `extern crate name`, and paths inside
/// path-valued attribute strings such as `#[serde(with = "name")]`.
fn referenced_crate_names(tokens: &[Token]) -> BTreeSet<String> {
    let in_attribute = attribute_mask(tokens);
    let mut names = BTreeSet::new();
    for (index, token) in tokens.iter().enumerate() {
        let next = tokens.get(index + 1);
        match token.kind {
            TokenKind::Ident => {
                let path_follows = next.is_some_and(|t| t.is_punct("::"))
                    && tokens.get(index + 2).is_some_and(|t| {
                        t.kind == TokenKind::Ident || t.is_punct("{") || t.is_punct("*")
                    });
                if path_follows
                    && !RUST_KEYWORDS.contains(&token.text.as_str())
                    && starts_path(tokens, index)
                {
                    names.insert(token.text.clone());
                }
                let imports_crate = token.is_ident("use")
                    || (token.is_ident("crate")
                        && index
                            .checked_sub(1)
                            .is_some_and(|at| tokens[at].is_ident("extern")));
                if imports_crate {
                    let at = if next.is_some_and(|t| t.is_punct("::")) {
                        index + 2
                    } else {
                        index + 1
                    };
                    if let Some(name) = tokens.get(at).filter(|t| t.kind == TokenKind::Ident)
                        && tokens
                            .get(at + 1)
                            .is_some_and(|t| t.is_punct(";") || t.is_ident("as"))
                    {
                        names.insert(name.text.clone());
                    }
                }
            }
            TokenKind::Literal if in_attribute[index] => {
                let assigned = index
                    .checked_sub(1)
                    .is_some_and(|at| tokens[at].is_punct("="));
                let key = index.checked_sub(2).map(|at| &tokens[at]).filter(|key| {
                    assigned
                        && key.kind == TokenKind::Ident
                        && PATH_VALUED_ATTRIBUTE_KEYS.contains(&key.text.as_str())
                });
                if let Some(key) = key {
                    let value = lex_rust(&token.text);
                    if let [single] = value.as_slice()
                        && single.kind == TokenKind::Ident
                        && matches!(key.text.as_str(), "with" | "crate")
                    {
                        names.insert(single.text.clone());
                    }
                    names.extend(referenced_crate_names(&value));
                }
            }
            _ => {}
        }
    }
    for keyword in ["crate", "self", "super", "Self"] {
        names.remove(keyword);
    }
    names
}

// Guardrail 1: no unused or misplaced direct dependencies.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DependencyKind {
    Normal,
    Dev,
    Build,
}

impl DependencyKind {
    fn of(dependency: &Value) -> Self {
        match dependency["kind"].as_str() {
            Some("dev") => Self::Dev,
            Some("build") => Self::Build,
            _ => Self::Normal,
        }
    }
}

/// The manifest table that a `cargo metadata` dependency entry comes from, such as
/// `[dev-dependencies]` or `[target.'cfg(unix)'.dependencies]`.
fn dependency_table(dependency: &Value) -> String {
    let table = match DependencyKind::of(dependency) {
        DependencyKind::Normal => "dependencies",
        DependencyKind::Dev => "dev-dependencies",
        DependencyKind::Build => "build-dependencies",
    };
    match dependency["target"].as_str() {
        Some(target) => format!("[target.'{target}'.{table}]"),
        None => format!("[{table}]"),
    }
}

/// The name a member's code uses for a dependency: its rename, else the library target name of
/// the package it resolves to, else the package name with `-` replaced by `_`.
fn dependency_crate_name(dependency: &Value, packages: &[Value]) -> String {
    if let Some(rename) = dependency["rename"].as_str() {
        return rename.replace('-', "_");
    }
    let package_name = dependency["name"].as_str().unwrap_or_default();
    packages
        .iter()
        .filter(|package| package["name"] == package_name)
        .flat_map(|package| package["targets"].as_array().into_iter().flatten())
        .find(|target| {
            target["kind"].as_array().is_some_and(|kinds| {
                kinds.iter().any(|kind| {
                    matches!(kind.as_str(), Some("lib" | "rlib" | "dylib" | "proc-macro"))
                })
            })
        })
        .and_then(|target| target["name"].as_str())
        .unwrap_or(package_name)
        .replace('-', "_")
}

/// Guardrail 1: every `[dependencies]` entry of a member is referenced from its production code
/// (`src/` outside `#[cfg(test)]` items), every `[dev-dependencies]` entry from its test code
/// (`tests/`, `benches/`, `examples/`, or `#[cfg(test)]` items), and every `[build-dependencies]`
/// entry from its build script. Packages are matched by the name in use (rename, library target
/// name, or package name with `-` as `_`). `sources` maps each member's package id to its `.rs`
/// files.
fn check_unused_or_misplaced_dependencies(
    metadata: &Value,
    sources: &BTreeMap<String, MemberSources>,
) -> Vec<String> {
    let members = match workspace_members(metadata) {
        Ok(members) => members,
        Err(err) => return vec![err],
    };
    let packages = metadata_packages(metadata);
    let root = workspace_root(metadata);
    let citation = unused_or_misplaced_dependencies_citation();
    let mut violations = Vec::new();
    for member in &members {
        let manifest = relative_path(&member.manifest_path, &root);
        let build_scripts: BTreeSet<String> = member.package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|target| {
                target["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "custom-build"))
            })
            .filter_map(|target| target["src_path"].as_str())
            .map(|src_path| relative_path(Path::new(src_path), member.dir()))
            .collect();
        let mut production = BTreeSet::new();
        let mut test_code = BTreeSet::new();
        let mut build_script = BTreeSet::new();
        for (path, text) in sources.get(member.id).into_iter().flatten() {
            let tokens = lex_rust(text);
            if build_scripts.contains(path) {
                build_script.extend(referenced_crate_names(&tokens));
            } else if path.starts_with("src/") {
                let (production_tokens, test_tokens) = split_cfg_test(&tokens);
                production.extend(referenced_crate_names(&production_tokens));
                test_code.extend(referenced_crate_names(&test_tokens));
            } else if ["tests/", "benches/", "examples/"]
                .iter()
                .any(|dir| path.starts_with(dir))
            {
                test_code.extend(referenced_crate_names(&tokens));
            }
        }
        let member_name = member.name;
        for dependency in member.package["dependencies"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let package = dependency["name"].as_str().unwrap_or_default();
            let name = dependency_crate_name(dependency, packages);
            let problem = match DependencyKind::of(dependency) {
                DependencyKind::Normal if production.contains(&name) => continue,
                DependencyKind::Normal if test_code.contains(&name) => format!(
                    "only test code of `{member_name}` (`tests/`, `benches/`, `examples/`, or \
                     `#[cfg(test)]` items) references `{name}`; move the declaration to \
                     `[dev-dependencies]` so production builds stop compiling it"
                ),
                DependencyKind::Normal if build_script.contains(&name) => format!(
                    "only the build script of `{member_name}` references `{name}`; move the \
                     declaration to `[build-dependencies]`"
                ),
                DependencyKind::Normal => format!(
                    "no source of `{member_name}` references `{name}` (as a `{name}::` path, \
                     `use {name}`, or `extern crate {name}`); remove the declaration"
                ),
                DependencyKind::Dev if test_code.contains(&name) => continue,
                DependencyKind::Dev => format!(
                    "no test, bench, example, or `#[cfg(test)]` item of `{member_name}` \
                     references `{name}`; remove the declaration"
                ),
                DependencyKind::Build if build_script.contains(&name) => continue,
                DependencyKind::Build => format!(
                    "the build script of `{member_name}` does not reference `{name}`; remove the \
                     declaration"
                ),
            };
            violations.push(format!(
                "{manifest} {} `{package}`: {problem} ({citation})",
                dependency_table(dependency)
            ));
        }
    }
    violations
}

#[test]
fn dependency_no_unused_or_misplaced_direct_dependencies() {
    let metadata = workspace_metadata();
    let sources = members_or_panic(metadata)
        .iter()
        .map(|member| {
            (
                member.id.to_string(),
                rust_sources(member.dir(), member.dir()),
            )
        })
        .collect();
    let violations = check_unused_or_misplaced_dependencies(metadata, &sources);
    assert!(
        violations.is_empty(),
        "{}",
        guardrail_report(
            "dependency_no_unused_or_misplaced_direct_dependencies",
            &unused_or_misplaced_dependencies_citation(),
            &violations
        )
    );
}

// Synthetic `cargo metadata` for the bite tests.

/// A synthetic `cargo metadata` package with a library target, rooted at `dir`.
fn synthetic_package(name: &str, version: &str, dir: &str, dependencies: Value) -> Value {
    json!({
        "id": format!("{name} {version}"),
        "name": name,
        "version": version,
        "manifest_path": format!("{dir}/Cargo.toml"),
        "dependencies": dependencies,
        "targets": [{
            "kind": ["lib"],
            "name": name.replace('-', "_"),
            "src_path": format!("{dir}/src/lib.rs"),
        }],
    })
}

/// A synthetic `cargo metadata` dependency entry; `kind` is `None`, `Some("dev")`, or
/// `Some("build")`.
fn synthetic_dependency(name: &str, req: &str, kind: Option<&str>) -> Value {
    json!({
        "name": name,
        "req": req,
        "kind": kind,
        "rename": null,
        "target": null,
        "optional": false,
    })
}

/// Synthetic `cargo metadata` JSON over `packages` rooted at `/work`, with the packages named in
/// `members` as workspace members and `edges` as `(from, to, kind)` resolve edges between
/// package names.
fn synthetic_metadata(
    packages: &[Value],
    members: &[&str],
    edges: &[(&str, &str, Option<&str>)],
) -> Value {
    let id_of = |name: &str| {
        packages
            .iter()
            .find(|package| package["name"] == name)
            .and_then(|package| package["id"].as_str())
            .unwrap_or_else(|| panic!("no synthetic package `{name}`"))
            .to_string()
    };
    let nodes: Vec<Value> = packages
        .iter()
        .map(|package| {
            let deps: Vec<Value> = edges
                .iter()
                .filter(|(from, _, _)| package["name"] == *from)
                .map(|(_, to, kind)| {
                    json!({
                        "name": to.replace('-', "_"),
                        "pkg": id_of(to),
                        "dep_kinds": [{ "kind": kind, "target": null }],
                    })
                })
                .collect();
            json!({ "id": package["id"], "deps": deps })
        })
        .collect();
    json!({
        "packages": packages,
        "workspace_members": members.iter().map(|name| id_of(name)).collect::<Vec<_>>(),
        "workspace_root": "/work",
        "resolve": { "nodes": nodes, "root": null },
    })
}

fn add_build_script(package: &mut Value) {
    let dir = package["manifest_path"]
        .as_str()
        .and_then(|path| path.strip_suffix("/Cargo.toml"))
        .expect("synthetic manifest path")
        .to_string();
    package["targets"]
        .as_array_mut()
        .expect("targets")
        .push(json!({
            "kind": ["custom-build"],
            "name": "build-script-build",
            "src_path": format!("{dir}/build.rs"),
        }));
}

fn sources_of(files: &[(&str, &str)]) -> MemberSources {
    files
        .iter()
        .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
        .collect()
}

/// Asserts that exactly one violation contains `selector` and that it contains every part.
fn assert_violation(violations: &[String], selector: &str, parts: &[&str]) {
    let matching: Vec<&String> = violations
        .iter()
        .filter(|violation| violation.contains(selector))
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "expected exactly one violation containing `{selector}`, got:\n{violations:#?}"
    );
    for part in parts {
        assert!(
            matching[0].contains(part),
            "missing `{part}` in: {}",
            matching[0]
        );
    }
}

/// The 1-based number of the first line of `text` that contains `needle`.
fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|line| line.contains(needle))
        .map(|index| index + 1)
        .unwrap_or_else(|| panic!("`{needle}` not found"))
}

/// Asserts that every violation carries `citation`, the guardrail's shared citation that its live
/// test also reports, and that the citation names the spec and ADR-0005.
fn assert_every_violation_cites(violations: &[String], citation: &str) {
    assert!(
        citation.contains(SPEC_PATH) && citation.contains(ADR_0005_PATH),
        "the citation must name the spec and ADR-0005: {citation}"
    );
    assert!(!violations.is_empty(), "no violations to check");
    for violation in violations {
        assert!(
            violation.contains(citation),
            "missing the shared citation `{citation}` in: {violation}"
        );
    }
}

#[test]
fn bite_unused_or_misplaced_dependencies_rejects_unreferenced_and_test_only_declarations() {
    let mut demo = synthetic_package(
        "demo",
        "0.1.0",
        "/work/crates/demo",
        json!([
            synthetic_dependency("serde", "^1.0", None),
            synthetic_dependency("tokio-util", "^0.7", None),
            synthetic_dependency("base64", "^0.22", None),
            synthetic_dependency("similar-asserts", "^1.7", Some("dev")),
            synthetic_dependency("cc", "^1.2", Some("build")),
        ]),
    );
    add_build_script(&mut demo);
    let metadata = synthetic_metadata(&[demo], &["demo"], &[]);
    let lib = r##"//! Comments, doc comments, and strings never count: tokio_util::codec::Decoder.
use serde::Serialize;

/// See `tokio_util::io::ReaderStream`.
pub const NOTE: &str = "tokio_util::sync::CancellationToken";
pub const RAW: &str = r#"use tokio_util::codec;"#;
/* Block comments neither: /* nested */ tokio_util::udp */

#[derive(Serialize)]
pub struct Wire;

#[cfg(test)]
mod tests {
    use base64::Engine as _;
}
"##;
    let sources = BTreeMap::from([(
        "demo 0.1.0".to_string(),
        sources_of(&[
            ("src/lib.rs", lib),
            (
                "tests/wire.rs",
                "use base64::engine::general_purpose::STANDARD;\n",
            ),
            ("build.rs", "fn main() {}\n"),
        ]),
    )]);

    let violations = check_unused_or_misplaced_dependencies(&metadata, &sources);

    assert_eq!(violations.len(), 4, "{violations:#?}");
    assert_every_violation_cites(&violations, &unused_or_misplaced_dependencies_citation());
    assert_violation(
        &violations,
        "crates/demo/Cargo.toml [dependencies] `tokio-util`",
        &[
            "no source of `demo` references `tokio_util`",
            "remove the declaration",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );
    assert_violation(
        &violations,
        "crates/demo/Cargo.toml [dependencies] `base64`",
        &[
            "only test code of `demo`",
            "references `base64`",
            "move the declaration to `[dev-dependencies]`",
            SPEC_PATH,
        ],
    );
    assert_violation(
        &violations,
        "crates/demo/Cargo.toml [dev-dependencies] `similar-asserts`",
        &[
            "no test, bench, example, or `#[cfg(test)]` item of `demo` references \
             `similar_asserts`",
            "remove the declaration",
        ],
    );
    assert_violation(
        &violations,
        "crates/demo/Cargo.toml [build-dependencies] `cc`",
        &["the build script of `demo` does not reference `cc`"],
    );
}

#[test]
fn bite_unused_or_misplaced_dependencies_accepts_hyphenated_renamed_and_attribute_references() {
    let mut json_dependency = synthetic_dependency("serde_json", "^1.0", None);
    json_dependency["rename"] = json!("json");
    let mut demo = synthetic_package(
        "demo",
        "0.1.0",
        "/work/crates/demo",
        json!([
            json_dependency,
            synthetic_dependency("tokio-stream", "^0.1", None),
            synthetic_dependency("rustls-webpki", "^0.103", None),
            synthetic_dependency("hex", "^0.4", None),
            synthetic_dependency("tokio", "^1.50", None),
            synthetic_dependency("log", "^0.4", None),
            synthetic_dependency("getrandom", "^0.2", None),
            synthetic_dependency("base64", "^0.22", Some("dev")),
            synthetic_dependency("sha2", "^0.10", Some("dev")),
            synthetic_dependency("cc", "^1.2", Some("build")),
        ]),
    );
    add_build_script(&mut demo);
    // The library target of `rustls-webpki` is named `webpki`.
    let mut webpki = synthetic_package(
        "rustls-webpki",
        "0.103.4",
        "/registry/rustls-webpki",
        json!([]),
    );
    webpki["targets"][0]["name"] = json!("webpki");
    let metadata = synthetic_metadata(&[demo, webpki], &["demo"], &[]);
    let main = r#"extern crate log;

use tokio_stream::StreamExt as _;

#[tokio::main]
async fn main() {
    let url = "http://example.invalid//a"; let mut seed = [0u8; 4]; getrandom::getrandom(&mut seed);
    let value: json::Value = json::from_str("{}").unwrap();
    let cert = webpki::EndEntityCert::try_from(&[][..]);
}

#[derive(serde::Serialize)]
struct Wire {
    #[serde(with = "hex")]
    bytes: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use sha2::Digest as _;
}
"#;
    let sources = BTreeMap::from([(
        "demo 0.1.0".to_string(),
        sources_of(&[
            ("src/main.rs", main),
            ("tests/codec.rs", "use base64::Engine as _;\n"),
            (
                "build.rs",
                "fn main() { cc::Build::new().compile(\"shim\"); }\n",
            ),
        ]),
    )]);

    assert_eq!(
        check_unused_or_misplaced_dependencies(&metadata, &sources),
        Vec::<String>::new()
    );
    // Path roots only: no later segments, methods, turbofish calls, or keywords.
    let names = referenced_crate_names(&lex_rust(
        r##"use ::serde::Serialize; let raw = r#"tokio_util::io"#; let c = '"'; let l: &'static str = "x";
            let v = items.iter().collect::<Vec<_>>(); crate::config::load(); let n = Option::<u8>::None;
            pub(crate) use getrandom; extern crate alloc as heap;"##,
    ));
    assert_eq!(
        names,
        BTreeSet::from(["serde", "getrandom", "alloc"].map(String::from))
    );
}

// Guardrail 2: versions inherited from `[workspace.dependencies]`.

/// One `key = value` assignment of a TOML document under its full key path: the table header
/// followed by the dotted key, with inline tables expanded. Strings are unquoted; arrays and
/// other values keep their raw text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TomlEntry {
    path: Vec<String>,
    value: String,
    line: usize,
}

/// Parses the TOML that Cargo manifests use: `[table]` and `[[array]]` headers, bare, quoted,
/// and dotted keys, basic, literal, and multi-line strings, arrays, and inline tables (also
/// spread over several lines). Not a validating parser.
fn parse_toml(document: &str) -> Result<Vec<TomlEntry>, String> {
    let mut parser = TomlParser {
        chars: document.chars().collect(),
        at: 0,
        line: 1,
        entries: Vec::new(),
    };
    parser.parse_document()?;
    Ok(parser.entries)
}

struct TomlParser {
    chars: Vec<char>,
    at: usize,
    line: usize,
    entries: Vec<TomlEntry>,
}

impl TomlParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn looking_at(&self, text: &str) -> bool {
        text.chars()
            .enumerate()
            .all(|(offset, c)| self.chars.get(self.at + offset) == Some(&c))
    }

    fn error(&self, message: &str) -> String {
        format!("line {}: {message}", self.line)
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        if self.peek() == Some(expected) {
            self.bump();
            Ok(())
        } else {
            Err(self.error(&format!("expected `{expected}`")))
        }
    }

    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.bump();
        }
    }

    fn skip_comment(&mut self) {
        if self.peek() == Some('#') {
            while !matches!(self.peek(), None | Some('\n')) {
                self.bump();
            }
        }
    }

    /// Skips whitespace, line breaks, and comments.
    fn skip_blank(&mut self) {
        loop {
            self.skip_comment();
            if matches!(self.peek(), Some(' ' | '\t' | '\r' | '\n')) {
                self.bump();
            } else {
                return;
            }
        }
    }

    fn parse_document(&mut self) -> Result<(), String> {
        let mut table = Vec::new();
        loop {
            self.skip_blank();
            match self.peek() {
                None => return Ok(()),
                Some('[') => {
                    self.bump();
                    let array_of_tables = self.peek() == Some('[');
                    if array_of_tables {
                        self.bump();
                    }
                    table = self.parse_key()?;
                    self.expect(']')?;
                    if array_of_tables {
                        self.expect(']')?;
                    }
                }
                Some(_) => {
                    let mut path = table.clone();
                    path.extend(self.parse_key()?);
                    self.expect('=')?;
                    self.skip_spaces();
                    self.parse_value(Some(path))?;
                }
            }
            self.skip_spaces();
            self.skip_comment();
            if !matches!(self.peek(), None | Some('\n' | '\r')) {
                return Err(self.error("expected a line break after a value or table header"));
            }
        }
    }

    fn parse_key(&mut self) -> Result<Vec<String>, String> {
        let mut parts = Vec::new();
        loop {
            self.skip_spaces();
            let part = match self.peek() {
                Some('"' | '\'') => self.parse_string()?,
                Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '-' => {
                    let mut part = String::new();
                    while let Some(c) = self
                        .peek()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                    {
                        part.push(c);
                        self.bump();
                    }
                    part
                }
                _ => return Err(self.error("expected a key")),
            };
            parts.push(part);
            self.skip_spaces();
            if self.peek() != Some('.') {
                return Ok(parts);
            }
            self.bump();
        }
    }

    /// Parses one value and records it under `path`; array elements pass `None`.
    fn parse_value(&mut self, path: Option<Vec<String>>) -> Result<(), String> {
        let line = self.line;
        let start = self.at;
        let value = match self.peek() {
            Some('"' | '\'') => self.parse_string()?,
            Some('[') => {
                self.bump();
                loop {
                    self.skip_blank();
                    if self.peek() == Some(']') {
                        self.bump();
                        break;
                    }
                    self.parse_value(None)?;
                    self.skip_blank();
                    match self.peek() {
                        Some(',') => {
                            self.bump();
                        }
                        Some(']') => {}
                        _ => return Err(self.error("expected `,` or `]` in an array")),
                    }
                }
                self.chars[start..self.at].iter().collect()
            }
            Some('{') => {
                self.bump();
                loop {
                    self.skip_blank();
                    if self.peek() == Some('}') {
                        self.bump();
                        return Ok(());
                    }
                    let key = self.parse_key()?;
                    self.expect('=')?;
                    self.skip_spaces();
                    self.parse_value(path.clone().map(|mut member_path| {
                        member_path.extend(key);
                        member_path
                    }))?;
                    self.skip_blank();
                    match self.peek() {
                        Some(',') => {
                            self.bump();
                        }
                        Some('}') => {}
                        _ => return Err(self.error("expected `,` or `}` in an inline table")),
                    }
                }
            }
            _ => {
                while !matches!(
                    self.peek(),
                    None | Some(',' | ']' | '}' | '#' | '\n' | '\r')
                ) {
                    self.bump();
                }
                let value: String = self.chars[start..self.at].iter().collect();
                if value.trim().is_empty() {
                    return Err(self.error("expected a value"));
                }
                value.trim_end().to_string()
            }
        };
        if let Some(path) = path {
            self.entries.push(TomlEntry { path, value, line });
        }
        Ok(())
    }

    /// Parses a basic (`"`), literal (`'`), or multi-line (`"""`, `'''`) string.
    fn parse_string(&mut self) -> Result<String, String> {
        let quote = self.peek().ok_or_else(|| self.error("expected a string"))?;
        let delimiter = quote.to_string().repeat(3);
        let multi_line = self.looking_at(&delimiter);
        let delimiter_len = if multi_line { 3 } else { 1 };
        for _ in 0..delimiter_len {
            self.bump();
        }
        if multi_line && self.looking_at("\r\n") {
            self.bump();
        }
        if multi_line && self.looking_at("\n") {
            self.bump();
        }
        let mut value = String::new();
        loop {
            let closing = if multi_line {
                self.looking_at(&delimiter)
            } else {
                self.peek() == Some(quote)
            };
            if closing {
                for _ in 0..delimiter_len {
                    self.bump();
                }
                return Ok(value);
            }
            match self.bump() {
                None => return Err(self.error("unterminated string")),
                Some('\n') if !multi_line => return Err(self.error("unterminated string")),
                Some('\\') if quote == '"' => match self.bump() {
                    Some('n') => value.push('\n'),
                    Some('t') => value.push('\t'),
                    Some('r') => value.push('\r'),
                    Some(escaped @ ('"' | '\\')) => value.push(escaped),
                    Some(c) if multi_line && c.is_whitespace() => {
                        while matches!(self.peek(), Some(' ' | '\t' | '\r' | '\n')) {
                            self.bump();
                        }
                    }
                    Some(other) => {
                        value.push('\\');
                        value.push(other);
                    }
                    None => return Err(self.error("unterminated string")),
                },
                Some(c) => value.push(c),
            }
        }
    }
}

const DEPENDENCY_TABLES: [&str; 5] = [
    "dependencies",
    "dev-dependencies",
    "build-dependencies",
    "dev_dependencies",
    "build_dependencies",
];
/// Keys with which a dependency entry chooses its own version or source.
const OWN_SOURCE_KEYS: [&str; 8] = [
    "version",
    "path",
    "git",
    "branch",
    "tag",
    "rev",
    "registry",
    "registry-index",
];

/// One dependency entry of a manifest, merged from all of its keys.
#[derive(Debug)]
struct ManifestDependency {
    /// Display form of the table, such as `[dependencies]` or `[target.'cfg(unix)'.dependencies]`.
    table: String,
    key: String,
    /// The entry's keys (`version`, `path`, `workspace`, `package`, `features`, ..); the short
    /// form `name = "1.0"` is recorded as `version`.
    fields: BTreeMap<String, String>,
    line: usize,
}

impl ManifestDependency {
    fn package(&self) -> &str {
        self.fields
            .get("package")
            .map_or(self.key.as_str(), String::as_str)
    }

    fn inherits_from_workspace(&self) -> bool {
        self.fields
            .get("workspace")
            .is_some_and(|value| value == "true")
    }
}

/// The dependency entries of a parsed manifest: those of `[dependencies]`-style tables and their
/// `[target.'..'.dependencies]` forms, or only those of `[workspace.dependencies]` when
/// `workspace_table` is set.
fn manifest_dependencies(entries: &[TomlEntry], workspace_table: bool) -> Vec<ManifestDependency> {
    let mut dependencies: Vec<ManifestDependency> = Vec::new();
    for entry in entries {
        let (table, rest) = match entry.path.as_slice() {
            [workspace, dependencies, rest @ ..]
                if workspace_table
                    && workspace == "workspace"
                    && dependencies == "dependencies" =>
            {
                ("[workspace.dependencies]".to_string(), rest)
            }
            [table, rest @ ..]
                if !workspace_table && DEPENDENCY_TABLES.contains(&table.as_str()) =>
            {
                (format!("[{table}]"), rest)
            }
            [target, platform, table, rest @ ..]
                if !workspace_table
                    && target == "target"
                    && DEPENDENCY_TABLES.contains(&table.as_str()) =>
            {
                (format!("[target.'{platform}'.{table}]"), rest)
            }
            _ => continue,
        };
        let Some((key, field)) = rest.split_first() else {
            continue;
        };
        let field = field.first().map_or("version", String::as_str).to_string();
        if let Some(existing) = dependencies
            .iter_mut()
            .find(|dependency| dependency.table == table && dependency.key == *key)
        {
            existing.fields.insert(field, entry.value.clone());
        } else {
            dependencies.push(ManifestDependency {
                table,
                key: key.clone(),
                fields: BTreeMap::from([(field, entry.value.clone())]),
                line: entry.line,
            });
        }
    }
    dependencies
}

/// Guardrail 2: a member never declares its own version or source for a crate that the root
/// `[workspace.dependencies]` declares (it inherits it with `workspace = true` and may add only
/// features), every crate that more than one member declares is declared there, and every
/// `[workspace.dependencies]` entry is inherited by at least one member, through any dependency
/// table (decided by the Chief of Staff on 2026-11-10; checked only when every member manifest
/// parses, since a manifest that does not parse may be the one that inherits). `members` holds
/// each member's manifest path relative to the repository root and its raw text, because
/// `cargo metadata` resolves `workspace = true` away and never shows unused workspace entries.
fn check_versions_inherited_from_workspace(
    root_manifest: &str,
    members: &[(String, String)],
) -> Vec<String> {
    let citation = workspace_inheritance_citation();
    let root_entries = match parse_toml(root_manifest) {
        Ok(entries) => entries,
        Err(err) => return vec![format!("cannot parse the root `Cargo.toml`: {err}")],
    };
    let workspace_dependencies = manifest_dependencies(&root_entries, true);
    let workspace_names: BTreeSet<&str> = workspace_dependencies
        .iter()
        .flat_map(|dependency| [dependency.key.as_str(), dependency.package()])
        .collect();
    let mut violations = Vec::new();
    // Package name -> member manifest -> the tables that declare it.
    let mut declarations: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    // Keys that some member inherits with `workspace = true`.
    let mut inherited_keys: BTreeSet<String> = BTreeSet::new();
    let mut every_member_parsed = true;
    for (manifest, text) in members {
        let entries = match parse_toml(text) {
            Ok(entries) => entries,
            Err(err) => {
                violations.push(format!("cannot parse `{manifest}`: {err}"));
                every_member_parsed = false;
                continue;
            }
        };
        for dependency in manifest_dependencies(&entries, false) {
            if dependency.inherits_from_workspace() {
                inherited_keys.insert(dependency.key.clone());
            }
            let package = dependency.package();
            declarations
                .entry(package.to_string())
                .or_default()
                .entry(manifest.clone())
                .or_default()
                .insert(dependency.table.clone());
            if !workspace_names.contains(package)
                && !workspace_names.contains(dependency.key.as_str())
            {
                continue;
            }
            let own_keys: Vec<String> = OWN_SOURCE_KEYS
                .iter()
                .filter(|key| dependency.fields.contains_key(**key))
                .map(|key| format!("`{key}`"))
                .collect();
            let problem = if !own_keys.is_empty() {
                format!("declares its own {}", own_keys.join(" and "))
            } else if !dependency.inherits_from_workspace() {
                "does not inherit it with `workspace = true`".to_string()
            } else {
                continue;
            };
            let key = &dependency.key;
            violations.push(format!(
                "{manifest}:{} {} `{key}`: {problem}, but the root `Cargo.toml` \
                 `[workspace.dependencies]` declares `{package}`; write `{key} = {{ workspace = \
                 true }}` and add only `features` or `optional` there, never a version or source \
                 ({citation})",
                dependency.line, dependency.table
            ));
        }
    }
    for (package, manifests) in &declarations {
        if manifests.len() < 2 || workspace_names.contains(package.as_str()) {
            continue;
        }
        let declared_in = manifests
            .iter()
            .map(|(manifest, tables)| {
                let tables: Vec<&str> = tables.iter().map(String::as_str).collect();
                format!("`{manifest}` {}", tables.join(", "))
            })
            .collect::<Vec<_>>()
            .join("; ");
        violations.push(format!(
            "`{package}` is declared by {} members ({declared_in}) but not in the root \
             `Cargo.toml` `[workspace.dependencies]`; declare its version or path once there and \
             inherit it in each member with `{package} = {{ workspace = true }}` ({citation})",
            manifests.len()
        ));
    }
    let unused_entries = workspace_dependencies
        .iter()
        .filter(|dependency| every_member_parsed && !inherited_keys.contains(&dependency.key));
    for dependency in unused_entries {
        let key = &dependency.key;
        violations.push(format!(
            "Cargo.toml:{} [workspace.dependencies] `{key}`: no member inherits it (no member \
             manifest declares `{key} = {{ workspace = true }}` in any dependency table), so no \
             build uses this entry; remove it, or inherit it with `{key} = {{ workspace = true }}` \
             in each member that uses `{}` ({citation})",
            dependency.line,
            dependency.package()
        ));
    }
    violations
}

#[test]
fn dependency_versions_inherited_from_workspace() {
    let metadata = workspace_metadata();
    let root = workspace_root(metadata);
    let members: Vec<(String, String)> = members_or_panic(metadata)
        .iter()
        .map(|member| {
            (
                relative_path(&member.manifest_path, &root),
                read_text(&member.manifest_path),
            )
        })
        .collect();
    let violations =
        check_versions_inherited_from_workspace(&read_text(&root.join("Cargo.toml")), &members);
    assert!(
        violations.is_empty(),
        "{}",
        guardrail_report(
            "dependency_versions_inherited_from_workspace",
            &workspace_inheritance_citation(),
            &violations
        )
    );
}

#[test]
fn bite_workspace_inheritance_rejects_member_versions_and_undeclared_shared_crates() {
    let root = r#"[workspace]
members = ["crates/a", "crates/b", "crates/c"]
resolver = "3"

[workspace.dependencies]
serde = { version = "1.0", features = ["derive"] }
rs-matter-controller = { path = "../matter-rs/crates/rs-matter-controller" }
"#;
    let member_a = r#"[package]
name = "a"
description = "C# style # is not a comment inside a string"

[dependencies]
serde = "1.0"
tokio = { version = "1.50", features = ["rt"] }
rs-matter-controller = { workspace = true, path = "../../../matter-rs/crates/rs-matter-controller" }
"#;
    let member_b = r#"[package]
name = "b"

[target.'cfg(unix)'.dependencies]
tokio = { version = "1.50", features = [
    "net", # arrays and (in TOML 1.1) inline tables may span lines
] }

[dev-dependencies]
serde.version = "1"
serde.features = ["derive"]
"#;
    let member_c = "[dependencies]\nserde = { version = \"1.0\"\n";
    let members = [
        ("crates/a/Cargo.toml".to_string(), member_a.to_string()),
        ("crates/b/Cargo.toml".to_string(), member_b.to_string()),
        ("crates/c/Cargo.toml".to_string(), member_c.to_string()),
    ];

    let violations = check_versions_inherited_from_workspace(root, &members);

    assert_eq!(violations.len(), 5, "{violations:#?}");
    let rule_violations: Vec<String> = violations
        .iter()
        .filter(|violation| !violation.starts_with("cannot parse"))
        .cloned()
        .collect();
    assert_eq!(rule_violations.len(), 4, "{violations:#?}");
    assert_every_violation_cites(&rule_violations, &workspace_inheritance_citation());
    let rules = [SPEC_PATH, ADR_0005_PATH];
    assert_violation(
        &violations,
        &format!(
            "crates/a/Cargo.toml:{} [dependencies] `serde`: declares its own `version`",
            line_of(member_a, "serde = \"1.0\"")
        ),
        &[
            "the root `Cargo.toml` `[workspace.dependencies]` declares `serde`",
            "write `serde = { workspace = true }`",
            rules[0],
            rules[1],
        ],
    );
    assert_violation(
        &violations,
        &format!(
            "crates/a/Cargo.toml:{} [dependencies] `rs-matter-controller`: declares its own \
             `path`",
            line_of(member_a, "rs-matter-controller")
        ),
        &["never a version or source", rules[0]],
    );
    assert_violation(
        &violations,
        &format!(
            "crates/b/Cargo.toml:{} [dev-dependencies] `serde`: declares its own `version`",
            line_of(member_b, "serde.version")
        ),
        &[rules[0], rules[1]],
    );
    assert_violation(
        &violations,
        "`tokio` is declared by 2 members (`crates/a/Cargo.toml` [dependencies]; \
         `crates/b/Cargo.toml` [target.'cfg(unix)'.dependencies])",
        &[
            "but not in the root `Cargo.toml` `[workspace.dependencies]`",
            "inherit it in each member with `tokio = { workspace = true }`",
            rules[0],
            rules[1],
        ],
    );
    assert_violation(
        &violations,
        "cannot parse `crates/c/Cargo.toml`",
        &["expected `,` or `}` in an inline table"],
    );
}

#[test]
fn bite_workspace_inheritance_accepts_inherited_entries_with_features() {
    let root = r#"[workspace]
members = [
    "crates/a",
    "crates/b",
]

[workspace.dependencies]
rs-matter-controller = { path = "../matter-rs/crates/rs-matter-controller" }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
tokio = { version = "1.50", features = ["rt"] }
"#;
    let member_a = r#"[package]
name = "a"
version.workspace = true

[[bin]]
name = "a-cli"
path = "src/main.rs"

[dependencies]
rs-matter-controller.workspace = true
serde = { workspace = true }
tokio = { workspace = true, features = ["net"] }
getrandom = "0.2" # only this member uses it, so it may keep its own version

[dependencies.serde_json]
workspace = true
"#;
    let member_b = r#"[package]
name = 'b'
description = """
A multi-line description with "quotes", a # hash, and a [table] lookalike.
"""

[dependencies]
"tokio" = { workspace = true, optional = true }

[dev-dependencies]
serde = { workspace = true, features = ["rc"] }
"#;
    let members = [
        ("crates/a/Cargo.toml".to_string(), member_a.to_string()),
        ("crates/b/Cargo.toml".to_string(), member_b.to_string()),
    ];

    assert_eq!(
        check_versions_inherited_from_workspace(root, &members),
        Vec::<String>::new()
    );
    let entries = parse_toml(member_b).unwrap();
    assert!(
        entries.contains(&TomlEntry {
            path: ["dependencies", "tokio", "optional"]
                .map(String::from)
                .to_vec(),
            value: "true".to_string(),
            line: line_of(member_b, "\"tokio\""),
        })
    );
    assert!(
        entries.contains(&TomlEntry {
            path: ["package", "description"].map(String::from).to_vec(),
            value: "A multi-line description with \"quotes\", a # hash, and a [table] lookalike.\n"
                .to_string(),
            line: 3,
        })
    );
}

#[test]
fn bite_workspace_inheritance_rejects_workspace_dependencies_no_member_inherits() {
    let root = r#"[workspace]
members = ["crates/a", "crates/b"]

[workspace.dependencies]
serde = { version = "1.0", features = ["derive"] }
tokio = "1.50"
base64 = "0.22"
rand_core = { version = "0.6", features = ["getrandom"] }
"#;
    let member_a = r#"[package]
name = "a"

[dependencies]
serde = { workspace = true }
"#;
    let member_b = r#"[package]
name = "b"

[target.'cfg(unix)'.dependencies]
tokio.workspace = true

[dev-dependencies]
base64 = "0.22"
"#;
    let members = [
        ("crates/a/Cargo.toml".to_string(), member_a.to_string()),
        ("crates/b/Cargo.toml".to_string(), member_b.to_string()),
    ];

    let violations = check_versions_inherited_from_workspace(root, &members);

    assert_eq!(violations.len(), 3, "{violations:#?}");
    assert_every_violation_cites(&violations, &workspace_inheritance_citation());
    for key in ["base64", "rand_core"] {
        assert_violation(
            &violations,
            &format!(
                "Cargo.toml:{} [workspace.dependencies] `{key}`: no member inherits it",
                line_of(root, &format!("{key} = "))
            ),
            &[
                "so no build uses this entry",
                &format!("remove it, or inherit it with `{key} = {{ workspace = true }}`"),
                SPEC_PATH,
                ADR_0005_PATH,
            ],
        );
    }
    // A member that declares its own version does not inherit the entry; it is reported too.
    assert_violation(
        &violations,
        &format!(
            "crates/b/Cargo.toml:{} [dev-dependencies] `base64`: declares its own `version`",
            line_of(member_b, "base64 = ")
        ),
        &[SPEC_PATH],
    );

    // While a member manifest does not parse, it may be the one that inherits an entry, so
    // only the parse error is reported.
    let with_unparseable_member = [
        members[0].clone(),
        (
            "crates/c/Cargo.toml".to_string(),
            "[dependencies]\nbase64 = { workspace = true\n".to_string(),
        ),
    ];
    let violations = check_versions_inherited_from_workspace(root, &with_unparseable_member);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_violation(&violations, "cannot parse `crates/c/Cargo.toml`", &[]);
}

#[test]
fn bite_workspace_inheritance_accepts_entries_inherited_through_any_dependency_table() {
    let root = r#"[workspace]
members = ["crates/a", "crates/b"]

[workspace.dependencies]
cc = "1.2"
nix = { version = "0.29", features = ["fs"] }
similar-asserts = "1.7"
json = { package = "serde_json", version = "1.0" }
"#;
    let member_a = r#"[package]
name = "a"

[build-dependencies]
cc = { workspace = true }

[target.'cfg(unix)'.dependencies.nix]
workspace = true
features = ["signal"]
"#;
    let member_b = r#"[package]
name = "b"

[dependencies]
json.workspace = true

[dev-dependencies]
similar-asserts = { workspace = true }
"#;
    let members = [
        ("crates/a/Cargo.toml".to_string(), member_a.to_string()),
        ("crates/b/Cargo.toml".to_string(), member_b.to_string()),
    ];

    assert_eq!(
        check_versions_inherited_from_workspace(root, &members),
        Vec::<String>::new()
    );
}

// Guardrail 3: shared crates in lockstep with upstream `rs-matter-controller`.

/// The semver-compatible release line that a version requirement selects, following Cargo's
/// caret rule: the major version from 1.0 on, `0.minor` below 1.0, and `0.0.patch` below 0.1
/// (`^0.22` and `0.22.1` give `0.22`, `=0.14.7` gives `0.14`, `^1.11` gives `1`). `None` for
/// requirements that span several lines or that this guardrail does not interpret (`*`, `>=`,
/// `<`, or several comparators).
fn semver_release_line(requirement: &str) -> Option<String> {
    let requirement = requirement.trim();
    if requirement.contains(',') {
        return None;
    }
    let (tilde, version) = match requirement.strip_prefix('~') {
        Some(version) => (true, version),
        None => (
            false,
            requirement.strip_prefix(['^', '=']).unwrap_or(requirement),
        ),
    };
    let release = version.trim().split(['-', '+']).next().unwrap_or_default();
    let mut components = Vec::new();
    for component in release.split('.') {
        if matches!(component, "*" | "x" | "X") {
            break;
        }
        components.push(component.parse::<u64>().ok()?);
    }
    match components.as_slice() {
        [major, ..] if *major > 0 => Some(major.to_string()),
        [0, minor, ..] if *minor > 0 => Some(format!("0.{minor}")),
        [0, 0, patch] if !tilde => Some(format!("0.0.{patch}")),
        _ => None,
    }
}

/// Guardrail 3: every crate that a workspace member and the upstream `rs-matter-controller`
/// package both declare directly selects the same semver-compatible release line on both sides.
/// Upstream's dev-dependencies are left out: they never enter this workspace's graph. Fails
/// loudly when `cargo metadata` does not resolve exactly one upstream package.
fn check_shared_crates_in_lockstep(metadata: &Value) -> Vec<String> {
    let citation = upstream_lockstep_citation();
    let members = match workspace_members(metadata) {
        Ok(members) => members,
        Err(err) => return vec![err],
    };
    let root = workspace_root(metadata);
    let candidates: Vec<&Value> = metadata_packages(metadata)
        .iter()
        .filter(|package| package["name"] == UPSTREAM_PACKAGE)
        .collect();
    let upstream = match candidates.as_slice() {
        [upstream] => *upstream,
        [] => {
            return vec![format!(
                "cannot resolve the upstream `{UPSTREAM_PACKAGE}` package: `cargo metadata` lists \
                 no package of that name, so the shared-crate lockstep cannot be verified; keep \
                 the upstream path dependency declared in the root `[workspace.dependencies]` \
                 and used by the members that need it ({citation})"
            )];
        }
        several => {
            let ids: Vec<&str> = several
                .iter()
                .map(|package| package["id"].as_str().unwrap_or("?"))
                .collect();
            return vec![format!(
                "cannot resolve the upstream `{UPSTREAM_PACKAGE}` package: `cargo metadata` lists \
                 {} packages of that name ({}), so the shared-crate lockstep is ambiguous; \
                 depend on exactly one `{UPSTREAM_PACKAGE}` ({citation})",
                ids.len(),
                ids.join(", ")
            )];
        }
    };
    let upstream_manifest = upstream["manifest_path"].as_str().unwrap_or("<unknown>");
    let mut upstream_requirements: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for dependency in upstream["dependencies"].as_array().into_iter().flatten() {
        if DependencyKind::of(dependency) == DependencyKind::Dev {
            continue;
        }
        if let (Some(name), Some(requirement)) =
            (dependency["name"].as_str(), dependency["req"].as_str())
        {
            upstream_requirements
                .entry(name)
                .or_default()
                .insert(requirement);
        }
    }
    let member_names: BTreeSet<&str> = members.iter().map(|member| member.name).collect();
    // (crate, our requirement, upstream requirement) -> where this workspace declares it.
    let mut mismatches: BTreeMap<(&str, &str, &str), Vec<String>> = BTreeMap::new();
    for member in &members {
        let manifest = relative_path(&member.manifest_path, &root);
        for dependency in member.package["dependencies"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let (Some(name), Some(ours)) =
                (dependency["name"].as_str(), dependency["req"].as_str())
            else {
                continue;
            };
            if name == UPSTREAM_PACKAGE || member_names.contains(name) {
                continue;
            }
            for &theirs in upstream_requirements.get(name).into_iter().flatten() {
                let same_line = ours == theirs
                    || matches!(
                        (semver_release_line(ours), semver_release_line(theirs)),
                        (Some(our_line), Some(upstream_line)) if our_line == upstream_line
                    );
                if !same_line {
                    mismatches
                        .entry((name, ours, theirs))
                        .or_default()
                        .push(format!("`{manifest}` {}", dependency_table(dependency)));
                }
            }
        }
    }
    mismatches
        .into_iter()
        .map(|((name, ours, theirs), declared_in)| {
            let declared_in = declared_in.join(", ");
            match (semver_release_line(ours), semver_release_line(theirs)) {
                (Some(our_line), Some(upstream_line)) => format!(
                    "`{name}`: this workspace is on release line `{our_line}` (`{ours}` in \
                     {declared_in}) but upstream `{UPSTREAM_PACKAGE}` is on `{upstream_line}` \
                     (`{theirs}` in `{upstream_manifest}`); a crate shared with upstream stays on \
                     upstream's semver-compatible release line, and upstream moves first \
                     ({citation}). If upstream moved, follow it in the root \
                     `[workspace.dependencies]`; if this workspace moved first, revert the bump \
                     until upstream declares `{our_line}`"
                ),
                (our_line, _) => {
                    let (side, requirement) = if our_line.is_none() {
                        ("this workspace", ours)
                    } else {
                        ("upstream", theirs)
                    };
                    format!(
                        "`{name}`: cannot derive a semver-compatible release line from \
                         `{requirement}` ({side}; this workspace declares `{ours}` in \
                         {declared_in}, upstream `{UPSTREAM_PACKAGE}` declares `{theirs}` in \
                         `{upstream_manifest}`), so the lockstep cannot be verified; declare a \
                         caret requirement such as `\"1.2\"` ({citation})"
                    )
                }
            }
        })
        .collect()
}

#[test]
fn dependency_shared_crates_in_lockstep_with_rs_matter_controller() {
    let violations = check_shared_crates_in_lockstep(workspace_metadata());
    assert!(
        violations.is_empty(),
        "{}",
        guardrail_report(
            "dependency_shared_crates_in_lockstep_with_rs_matter_controller",
            &upstream_lockstep_citation(),
            &violations
        )
    );
}

#[test]
fn bite_upstream_lockstep_rejects_downstream_only_and_unfollowed_bumps() {
    let upstream = synthetic_package(
        UPSTREAM_PACKAGE,
        "0.1.0",
        "/upstream/crates/rs-matter-controller",
        json!([
            synthetic_dependency("sha2", "^0.10", None),
            synthetic_dependency("base64", "^0.23", None),
            synthetic_dependency("tokio", "^1.50", None),
            synthetic_dependency("rand_core", "^0.6", None),
            synthetic_dependency("tracing-subscriber", "^0.4", Some("dev")),
        ]),
    );
    let ws_client = synthetic_package(
        "rs-matter-ws-client",
        "0.1.0",
        "/work/crates/rs-matter-ws-client",
        json!([synthetic_dependency("base64", "^0.22", None)]),
    );
    let ws_controller = synthetic_package(
        "rs-matter-ws-controller",
        "0.1.0",
        "/work/crates/rs-matter-ws-controller",
        json!([
            synthetic_dependency(UPSTREAM_PACKAGE, "*", None),
            synthetic_dependency("rs-matter-ws-client", "*", None),
            // A downstream-only bump, an unfollowed upstream bump, a matching line, and a
            // requirement no release line can be derived from.
            synthetic_dependency("sha2", "^0.11", None),
            synthetic_dependency("base64", "^0.22", None),
            synthetic_dependency("tokio", "^1.11", None),
            synthetic_dependency("rand_core", ">=0.6, <0.7", None),
        ]),
    );
    let server = synthetic_package(
        "matter-rs-server",
        "0.1.0",
        "/work/crates/matter-rs-server",
        json!([
            // Upstream declares `tracing-subscriber` only for its own tests.
            synthetic_dependency("tracing-subscriber", "^0.3", None),
            synthetic_dependency("base64", "^0.22", Some("dev")),
        ]),
    );
    let metadata = synthetic_metadata(
        &[upstream, ws_client, ws_controller, server],
        &[
            "rs-matter-ws-client",
            "rs-matter-ws-controller",
            "matter-rs-server",
        ],
        &[],
    );

    let violations = check_shared_crates_in_lockstep(&metadata);

    assert_eq!(violations.len(), 3, "{violations:#?}");
    assert_every_violation_cites(&violations, &upstream_lockstep_citation());
    assert_violation(
        &violations,
        "`sha2`:",
        &[
            "this workspace is on release line `0.11`",
            "`^0.11` in `crates/rs-matter-ws-controller/Cargo.toml` [dependencies]",
            "upstream `rs-matter-controller` is on `0.10`",
            "`^0.10` in `/upstream/crates/rs-matter-controller/Cargo.toml`",
            "upstream moves first",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );
    assert_violation(
        &violations,
        "`base64`:",
        &[
            "this workspace is on release line `0.22`",
            "`crates/matter-rs-server/Cargo.toml` [dev-dependencies], \
             `crates/rs-matter-ws-client/Cargo.toml` [dependencies], \
             `crates/rs-matter-ws-controller/Cargo.toml` [dependencies]",
            "upstream `rs-matter-controller` is on `0.23`",
            "follow it in the root `[workspace.dependencies]`",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );
    assert_violation(
        &violations,
        "`rand_core`:",
        &[
            "cannot derive a semver-compatible release line from `>=0.6, <0.7` (this workspace",
            "upstream `rs-matter-controller` declares `^0.6`",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );
}

#[test]
fn bite_upstream_lockstep_rejects_unresolvable_upstream_package() {
    let server = synthetic_package(
        "matter-rs-server",
        "0.1.0",
        "/work/crates/matter-rs-server",
        json!([synthetic_dependency("sha2", "^0.10", None)]),
    );
    let without_upstream =
        synthetic_metadata(std::slice::from_ref(&server), &["matter-rs-server"], &[]);
    let violations = check_shared_crates_in_lockstep(&without_upstream);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites(&violations, &upstream_lockstep_citation());
    assert_violation(
        &violations,
        "cannot resolve the upstream `rs-matter-controller` package",
        &[
            "lists no package of that name",
            "lockstep cannot be verified",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );

    let upstream = |version: &str| {
        synthetic_package(
            UPSTREAM_PACKAGE,
            version,
            &format!("/upstream-{version}/crates/rs-matter-controller"),
            json!([]),
        )
    };
    let ambiguous = synthetic_metadata(
        &[server, upstream("0.1.0"), upstream("0.2.0")],
        &["matter-rs-server"],
        &[],
    );
    let ambiguous_violations = check_shared_crates_in_lockstep(&ambiguous);
    assert_every_violation_cites(&ambiguous_violations, &upstream_lockstep_citation());
    assert_violation(
        &ambiguous_violations,
        "lists 2 packages of that name (rs-matter-controller 0.1.0, rs-matter-controller 0.2.0)",
        &["ambiguous", SPEC_PATH, ADR_0005_PATH],
    );
}

#[test]
fn bite_upstream_lockstep_accepts_same_release_lines() {
    for (requirement, line) in [
        ("^0.22", Some("0.22")),
        ("0.22.1", Some("0.22")),
        ("=0.14.7", Some("0.14")),
        ("^1.11", Some("1")),
        ("~1.2.3", Some("1")),
        ("1.*", Some("1")),
        ("^0.0.3", Some("0.0.3")),
        ("^2.0.0-rc.1", Some("2")),
        ("*", None),
        (">=1.2, <2", None),
        ("<0.5", None),
        ("^0", None),
        ("~0.0.3", None),
    ] {
        assert_eq!(
            semver_release_line(requirement).as_deref(),
            line,
            "release line of `{requirement}`"
        );
    }
    let upstream = synthetic_package(
        UPSTREAM_PACKAGE,
        "0.1.0",
        "/upstream/crates/rs-matter-controller",
        json!([
            synthetic_dependency("sha2", "^0.10", None),
            synthetic_dependency("base64", "^0.22", None),
            synthetic_dependency("tokio", "^1.50", None),
            synthetic_dependency("tracing-subscriber", "^0.4", Some("dev")),
        ]),
    );
    let server = synthetic_package(
        "matter-rs-server",
        "0.1.0",
        "/work/crates/matter-rs-server",
        json!([
            synthetic_dependency(UPSTREAM_PACKAGE, "*", None),
            synthetic_dependency("sha2", "^0.10.9", None),
            synthetic_dependency("base64", "^0.22", Some("dev")),
            synthetic_dependency("tokio", "^1.11", None),
            synthetic_dependency("tracing-subscriber", "^0.3", None),
        ]),
    );
    let metadata = synthetic_metadata(&[upstream, server], &["matter-rs-server"], &[]);
    assert_eq!(
        check_shared_crates_in_lockstep(&metadata),
        Vec::<String>::new()
    );
}

// Guardrail 4: a single TLS crypto provider.

/// A TLS crypto provider package reachable from the workspace members, with the shortest
/// dependency path to it (`a 0.1.0 -> b 1.0.0 -(dev)-> ring 0.17.14`).
#[derive(Debug)]
struct ProviderPath {
    name: String,
    version: String,
    path: String,
}

/// Walks the `cargo metadata` resolve from the workspace members over every dependency kind and
/// returns each TLS crypto provider it reaches. The resolve can include crates that are never
/// compiled (weak features), so the path makes every hit explainable.
fn tls_crypto_provider_paths(metadata: &Value) -> Result<Vec<ProviderPath>, String> {
    let members = workspace_members(metadata)?;
    let packages: BTreeMap<&str, (&str, &str)> = metadata_packages(metadata)
        .iter()
        .filter_map(|package| {
            Some((
                package["id"].as_str()?,
                (
                    package["name"].as_str()?,
                    package["version"].as_str().unwrap_or("?"),
                ),
            ))
        })
        .collect();
    let nodes = metadata["resolve"]["nodes"].as_array().ok_or(
        "`cargo metadata` JSON has no `resolve.nodes` graph (it was run with `--no-deps`), so \
         the TLS crypto providers cannot be found",
    )?;
    let mut edges: BTreeMap<&str, Vec<(&str, String)>> = BTreeMap::new();
    for node in nodes {
        let Some(id) = node["id"].as_str() else {
            continue;
        };
        let deps = node["deps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|dep| {
                let kinds: BTreeSet<&str> = dep["dep_kinds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|kind| kind["kind"].as_str().unwrap_or("normal"))
                    .collect();
                let kinds = if kinds.is_empty() || kinds.contains("normal") {
                    "normal".to_string()
                } else {
                    kinds.into_iter().collect::<Vec<_>>().join("+")
                };
                Some((dep["pkg"].as_str()?, kinds))
            })
            .collect();
        edges.insert(id, deps);
    }
    let label = |id: &str| {
        packages.get(id).map_or_else(
            || id.to_string(),
            |(name, version)| format!("{name} {version}"),
        )
    };
    // Breadth-first, so each provider gets its shortest path from a member.
    let mut parents: BTreeMap<&str, Option<(&str, &str)>> = BTreeMap::new();
    let mut queue = VecDeque::new();
    for member in &members {
        parents.insert(member.id, None);
        queue.push_back(member.id);
    }
    while let Some(id) = queue.pop_front() {
        for (dep, kinds) in edges.get(id).into_iter().flatten() {
            if !parents.contains_key(dep) {
                parents.insert(dep, Some((id, kinds.as_str())));
                queue.push_back(dep);
            }
        }
    }
    let mut found = Vec::new();
    for &id in parents.keys() {
        let Some(&(name, version)) = packages.get(id) else {
            continue;
        };
        if !TLS_CRYPTO_PROVIDERS.contains(&name) {
            continue;
        }
        let mut path = label(id);
        let mut cursor = id;
        while let Some(Some((parent, kinds))) = parents.get(cursor) {
            let arrow = if *kinds == "normal" {
                "->".to_string()
            } else {
                format!("-({kinds})->")
            };
            path = format!("{} {arrow} {path}", label(parent));
            cursor = parent;
        }
        found.push(ProviderPath {
            name: name.to_string(),
            version: version.to_string(),
            path,
        });
    }
    Ok(found)
}

/// Guardrail 4: the resolved graph reachable from the workspace members holds at most one of the
/// TLS crypto providers `ring` and `aws-lc-rs`, and a provider that is present is
/// `expected_provider` (`ring` before Phase 2, `aws-lc-rs` after it).
fn check_single_tls_crypto_provider(metadata: &Value, expected_provider: &str) -> Vec<String> {
    let citation = tls_crypto_provider_citation();
    let phases = "`ring` is expected before Phase 2 and `aws-lc-rs` after it";
    let found = match tls_crypto_provider_paths(metadata) {
        Ok(found) => found,
        Err(err) => return vec![format!("{err} ({citation})")],
    };
    let names: BTreeSet<&str> = found
        .iter()
        .map(|provider| provider.name.as_str())
        .collect();
    let report = found
        .iter()
        .map(|provider| {
            format!(
                "  {} {}: {}",
                provider.name, provider.version, provider.path
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    if names.len() > 1 {
        let listed: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
        return vec![format!(
            "the resolved dependency graph holds {} TLS crypto providers ({}), but at most one of \
             `ring` and `aws-lc-rs` may be compiled into the Matter Server; {phases} ({citation}). \
             Dependency paths from the workspace members (the resolve can include crates that are \
             never compiled, so check each path):\n{report}\nSelect one provider in the TLS \
             features of every `reqwest` and `rustls` user, including upstream \
             `{UPSTREAM_PACKAGE}`.",
            names.len(),
            listed.join(" and ")
        )];
    }
    match names.first() {
        Some(&name) if name != expected_provider => vec![format!(
            "the resolved dependency graph uses TLS crypto provider `{name}`, but this phase \
             expects `{expected_provider}`; {phases} ({citation}). If the Phase 2 bump has landed, \
             set `EXPECTED_TLS_CRYPTO_PROVIDER` in `{THIS_FILE}` to `{name}`; otherwise find the \
             dependency that switched providers:\n{report}"
        )],
        _ => Vec::new(),
    }
}

#[test]
fn dependency_single_tls_crypto_provider() {
    let metadata = workspace_metadata();
    let violations = check_single_tls_crypto_provider(metadata, EXPECTED_TLS_CRYPTO_PROVIDER);
    assert!(
        violations.is_empty(),
        "{}",
        guardrail_report(
            "dependency_single_tls_crypto_provider",
            &tls_crypto_provider_citation(),
            &violations
        )
    );
    for provider in tls_crypto_provider_paths(metadata).unwrap_or_default() {
        println!(
            "TLS crypto provider {} {}: {}",
            provider.name, provider.version, provider.path
        );
    }
}

fn tls_graph_packages() -> Vec<Value> {
    [
        ("matter-rs-server", "0.1.0"),
        (UPSTREAM_PACKAGE, "0.1.0"),
        ("reqwest", "0.12.28"),
        ("rustls", "0.23.46"),
        ("ring", "0.17.14"),
        ("test-support", "0.1.0"),
        ("aws-lc-rs", "1.15.0"),
    ]
    .iter()
    .map(|(name, version)| {
        synthetic_package(name, version, &format!("/registry/{name}"), json!([]))
    })
    .collect()
}

#[test]
fn bite_tls_crypto_provider_rejects_ring_and_aws_lc_rs_together() {
    let metadata = synthetic_metadata(
        &tls_graph_packages(),
        &["matter-rs-server"],
        &[
            ("matter-rs-server", UPSTREAM_PACKAGE, None),
            (UPSTREAM_PACKAGE, "reqwest", None),
            ("reqwest", "rustls", None),
            ("rustls", "ring", None),
            ("matter-rs-server", "test-support", Some("dev")),
            ("test-support", "aws-lc-rs", None),
        ],
    );

    let violations = check_single_tls_crypto_provider(&metadata, "ring");

    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites(&violations, &tls_crypto_provider_citation());
    assert_violation(
        &violations,
        "holds 2 TLS crypto providers (`aws-lc-rs` and `ring`)",
        &[
            "at most one of `ring` and `aws-lc-rs`",
            "`ring` is expected before Phase 2 and `aws-lc-rs` after it",
            "ring 0.17.14: matter-rs-server 0.1.0 -> rs-matter-controller 0.1.0 -> reqwest \
             0.12.28 -> rustls 0.23.46 -> ring 0.17.14",
            "aws-lc-rs 1.15.0: matter-rs-server 0.1.0 -(dev)-> test-support 0.1.0 -> aws-lc-rs \
             1.15.0",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );

    // Without a resolve graph (`cargo metadata --no-deps`) the guardrail fails loudly.
    let mut without_resolve = metadata;
    without_resolve["resolve"] = Value::Null;
    let without_resolve_violations = check_single_tls_crypto_provider(&without_resolve, "ring");
    assert_every_violation_cites(&without_resolve_violations, &tls_crypto_provider_citation());
    assert_violation(
        &without_resolve_violations,
        "no `resolve.nodes` graph",
        &["`--no-deps`", SPEC_PATH],
    );
}

#[test]
fn bite_tls_crypto_provider_rejects_provider_other_than_expected() {
    let metadata = synthetic_metadata(
        &tls_graph_packages(),
        &["matter-rs-server"],
        &[
            ("matter-rs-server", "reqwest", None),
            ("reqwest", "aws-lc-rs", None),
        ],
    );

    let violations = check_single_tls_crypto_provider(&metadata, "ring");

    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites(&violations, &tls_crypto_provider_citation());
    assert_violation(
        &violations,
        "uses TLS crypto provider `aws-lc-rs`, but this phase expects `ring`",
        &[
            "`ring` is expected before Phase 2 and `aws-lc-rs` after it",
            "set `EXPECTED_TLS_CRYPTO_PROVIDER` in \
             `crates/rs-matter-ws-client/tests/dependency_guardrails.rs` to `aws-lc-rs`",
            "aws-lc-rs 1.15.0: matter-rs-server 0.1.0 -> reqwest 0.12.28 -> aws-lc-rs 1.15.0",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );
    // Once Phase 2 flips the expectation, the same graph passes.
    assert_eq!(
        check_single_tls_crypto_provider(&metadata, "aws-lc-rs"),
        Vec::<String>::new()
    );
}

#[test]
fn bite_tls_crypto_provider_accepts_expected_provider_and_ignores_unreachable_packages() {
    // `aws-lc-rs` sits in the resolve, but only a package that no member reaches depends on it.
    let metadata = synthetic_metadata(
        &tls_graph_packages(),
        &["matter-rs-server"],
        &[
            ("matter-rs-server", "reqwest", None),
            ("reqwest", "rustls", Some("build")),
            ("rustls", "ring", None),
            ("test-support", "aws-lc-rs", None),
        ],
    );

    assert_eq!(
        check_single_tls_crypto_provider(&metadata, "ring"),
        Vec::<String>::new()
    );
    let found = tls_crypto_provider_paths(&metadata).unwrap();
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].path,
        "matter-rs-server 0.1.0 -> reqwest 0.12.28 -(build)-> rustls 0.23.46 -> ring 0.17.14"
    );
    // A graph without any provider passes as well.
    let bare = synthetic_metadata(&tls_graph_packages(), &["matter-rs-server"], &[]);
    assert_eq!(
        check_single_tls_crypto_provider(&bare, "ring"),
        Vec::<String>::new()
    );
}

// Guardrail 5: outbound HTTP clients are built only by the factory.

/// What a name or path means for this guardrail: an item of `reqwest`, or something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReqwestItem {
    Crate,
    Blocking,
    Client,
    ClientBuilder,
    Get,
    Unrelated,
}

impl ReqwestItem {
    /// The item that `segment` names inside this one (`reqwest::Client`, `blocking::get`, ..).
    fn member(self, segment: &str) -> Option<Self> {
        match (self, segment) {
            (Self::Crate, "blocking") => Some(Self::Blocking),
            (Self::Crate | Self::Blocking, "Client") => Some(Self::Client),
            (Self::Crate | Self::Blocking, "ClientBuilder") => Some(Self::ClientBuilder),
            (Self::Crate | Self::Blocking, "get") => Some(Self::Get),
            _ => None,
        }
    }
}

/// A name visible from token `scope.0` through `scope.1`. Inner scopes win; in the same scope a
/// higher `rank` wins (explicit imports and definitions over glob imports over the extern
/// prelude).
#[derive(Clone, Debug)]
struct NameBinding {
    name: String,
    item: ReqwestItem,
    scope: (usize, usize),
    rank: u8,
}

/// Inserts `binding`, or updates the item of the binding with the same name, scope, and rank.
/// Returns whether anything changed.
fn upsert_binding(bindings: &mut Vec<NameBinding>, binding: NameBinding) -> bool {
    match bindings.iter_mut().find(|existing| {
        existing.name == binding.name
            && existing.scope == binding.scope
            && existing.rank == binding.rank
    }) {
        Some(existing) if existing.item == binding.item => false,
        Some(existing) => {
            existing.item = binding.item;
            true
        }
        None => {
            bindings.push(binding);
            true
        }
    }
}

fn resolve_name(bindings: &[NameBinding], name: &str, at: usize) -> Option<ReqwestItem> {
    bindings
        .iter()
        .filter(|binding| binding.name == name && binding.scope.0 <= at && at <= binding.scope.1)
        .max_by_key(|binding| (binding.scope.0, binding.rank))
        .map(|binding| binding.item)
}

/// What `segments` (a path at token `at`) names inside `reqwest`, and how many segments that
/// took; `None` for paths outside `reqwest`.
fn resolve_reqwest_path(
    bindings: &[NameBinding],
    segments: &[String],
    at: usize,
) -> Option<(ReqwestItem, usize)> {
    let mut item = resolve_name(bindings, segments.first()?, at)?;
    if item == ReqwestItem::Unrelated {
        return None;
    }
    let mut consumed = 1;
    for segment in &segments[1..] {
        let Some(next) = item.member(segment) else {
            break;
        };
        item = next;
        consumed += 1;
    }
    Some((item, consumed))
}

/// For each token, the token range of its innermost enclosing `{ .. }` block, or the whole file.
fn enclosing_scopes(tokens: &[Token]) -> Vec<(usize, usize)> {
    let file = (0, tokens.len());
    let mut stack = vec![file];
    let mut scopes = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        if token.is_punct("}") && stack.len() > 1 {
            stack.pop();
        }
        scopes.push(*stack.last().unwrap_or(&file));
        if token.is_punct("{") {
            stack.push((index, skip_balanced(tokens, index).saturating_sub(1)));
        }
    }
    scopes
}

/// One name that a `use` declaration or `extern crate` brings into scope: the full path (ending
/// in `*` for glob imports), the local name, and the index of the `use` or `extern` token.
struct UseImport {
    path: Vec<String>,
    local: Option<String>,
    at: usize,
}

fn parse_use_tree(
    tokens: &[Token],
    cursor: &mut usize,
    mut prefix: Vec<String>,
    at: usize,
    out: &mut Vec<UseImport>,
) {
    if tokens.get(*cursor).is_some_and(|t| t.is_punct("::")) {
        *cursor += 1;
    }
    loop {
        let Some(token) = tokens.get(*cursor) else {
            return;
        };
        if token.is_punct("{") {
            *cursor += 1;
            while tokens.get(*cursor).is_some_and(|t| !t.is_punct("}")) {
                let before = *cursor;
                parse_use_tree(tokens, cursor, prefix.clone(), at, out);
                if tokens.get(*cursor).is_some_and(|t| t.is_punct(",")) {
                    *cursor += 1;
                }
                if *cursor == before {
                    // Malformed input: always make progress.
                    *cursor += 1;
                }
            }
            *cursor += 1;
            return;
        }
        if token.is_punct("*") {
            *cursor += 1;
            prefix.push("*".to_string());
            out.push(UseImport {
                path: prefix,
                local: None,
                at,
            });
            return;
        }
        if token.kind != TokenKind::Ident {
            return;
        }
        *cursor += 1;
        let names_prefix = token.text == "self" && !prefix.is_empty();
        if !names_prefix {
            prefix.push(token.text.clone());
            if tokens.get(*cursor).is_some_and(|t| t.is_punct("::")) {
                *cursor += 1;
                continue;
            }
        }
        let mut local = prefix.last().cloned();
        if tokens.get(*cursor).is_some_and(|t| t.is_ident("as")) {
            local = tokens.get(*cursor + 1).map(|t| t.text.clone());
            *cursor += 2;
        }
        out.push(UseImport {
            path: prefix,
            local,
            at,
        });
        return;
    }
}

/// Every name that `use` declarations (grouped ones flattened) and `extern crate` items in
/// `tokens` bring into scope.
fn use_imports(tokens: &[Token]) -> Vec<UseImport> {
    let mut imports = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.is_ident("use") {
            let mut cursor = index + 1;
            parse_use_tree(tokens, &mut cursor, Vec::new(), index, &mut imports);
        } else if token.is_ident("extern")
            && tokens.get(index + 1).is_some_and(|t| t.is_ident("crate"))
            && let Some(name) = tokens.get(index + 2).filter(|t| t.kind == TokenKind::Ident)
        {
            let alias = tokens
                .get(index + 3)
                .filter(|t| t.is_ident("as"))
                .and_then(|_| tokens.get(index + 4));
            imports.push(UseImport {
                path: vec![name.text.clone()],
                local: Some(alias.unwrap_or(name).text.clone()),
                at: index,
            });
        }
    }
    imports
}

/// Every place in `tokens` that constructs a `reqwest` client or names its builder, as `(line,
/// description)`: `Client::new`, `Client::builder`, `Client::default`, any use of
/// `ClientBuilder` (also under `reqwest::blocking`), and the `reqwest::get` convenience function,
/// written fully qualified or through imports, aliases, globs, and `type` aliases. Names resolve
/// by block scope, so an unrelated `Client` type is never mistaken for `reqwest::Client`.
fn reqwest_client_constructions(tokens: &[Token]) -> Vec<(usize, String)> {
    let scopes = enclosing_scopes(tokens);
    let mut bindings = vec![NameBinding {
        name: "reqwest".to_string(),
        item: ReqwestItem::Crate,
        scope: (0, tokens.len()),
        rank: 0,
    }];
    let mut type_aliases = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let defines_item = token.kind == TokenKind::Ident
            && matches!(
                token.text.as_str(),
                "struct" | "enum" | "union" | "trait" | "mod" | "fn" | "type"
            );
        let Some(name) = tokens
            .get(index + 1)
            .filter(|t| defines_item && t.kind == TokenKind::Ident)
        else {
            continue;
        };
        upsert_binding(
            &mut bindings,
            NameBinding {
                name: name.text.clone(),
                item: ReqwestItem::Unrelated,
                scope: scopes[index],
                rank: 2,
            },
        );
        if token.is_ident("type")
            && tokens.get(index + 2).is_some_and(|t| t.is_punct("="))
            && let Some((path, _)) = path_at(tokens, index + 3)
        {
            type_aliases.push((name.text.clone(), path, index));
        }
    }
    let imports = use_imports(tokens);
    // Aliases can build on each other (`use reqwest as rq; use rq::Client;`), so iterate.
    for _ in 0..8 {
        let mut changed = false;
        for import in &imports {
            let scope = scopes[import.at];
            let Some((last, parent)) = import.path.split_last() else {
                continue;
            };
            if last == "*" {
                let Some((module, consumed)) = resolve_reqwest_path(&bindings, parent, import.at)
                else {
                    continue;
                };
                if consumed < parent.len() {
                    continue;
                }
                for name in ["blocking", "Client", "ClientBuilder", "get"] {
                    if let Some(item) = module.member(name) {
                        changed |= upsert_binding(
                            &mut bindings,
                            NameBinding {
                                name: name.to_string(),
                                item,
                                scope,
                                rank: 1,
                            },
                        );
                    }
                }
                continue;
            }
            let Some(local) = &import.local else {
                continue;
            };
            let item = match resolve_reqwest_path(&bindings, &import.path, import.at) {
                Some((item, consumed)) if consumed == import.path.len() => item,
                _ => ReqwestItem::Unrelated,
            };
            changed |= upsert_binding(
                &mut bindings,
                NameBinding {
                    name: local.clone(),
                    item,
                    scope,
                    rank: 2,
                },
            );
        }
        for (name, path, at) in &type_aliases {
            let item = match resolve_reqwest_path(&bindings, path, *at) {
                Some((item, consumed)) if consumed == path.len() => item,
                _ => ReqwestItem::Unrelated,
            };
            changed |= upsert_binding(
                &mut bindings,
                NameBinding {
                    name: name.clone(),
                    item,
                    scope: scopes[*at],
                    rank: 2,
                },
            );
        }
        if !changed {
            break;
        }
    }
    let mut constructions = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let path = (tokens[index].kind == TokenKind::Ident && starts_path(tokens, index))
            .then(|| path_at(tokens, index))
            .flatten();
        let Some((segments, end)) = path else {
            index += 1;
            continue;
        };
        if let Some((item, consumed)) = resolve_reqwest_path(&bindings, &segments, index) {
            let written = segments.join("::");
            let next_segment = segments.get(consumed).map(String::as_str);
            let construction = match item {
                ReqwestItem::ClientBuilder => {
                    Some(format!("names `reqwest`'s `ClientBuilder` (`{written}`)"))
                }
                ReqwestItem::Client
                    if matches!(next_segment, Some("new" | "builder" | "default")) =>
                {
                    Some(format!("constructs a `reqwest` client (`{written}`)"))
                }
                ReqwestItem::Get => Some(format!(
                    "calls `reqwest`'s `get` convenience function, which builds a client per call \
                     (`{written}`)"
                )),
                _ => None,
            };
            if let Some(construction) = construction {
                constructions.push((tokens[index].line, construction));
            }
        }
        index = end;
    }
    constructions
}

/// Guardrail 5: production sources never construct a `reqwest` client outside the HTTP client
/// factory module. `sources` maps the repository-relative path of each production `.rs` file to
/// its text; `#[cfg(test)]` items are test code, not production code, and are skipped.
fn check_http_clients_built_only_by_factory(sources: &BTreeMap<String, String>) -> Vec<String> {
    let citation = http_client_factory_citation();
    let mut violations = Vec::new();
    for (path, text) in sources {
        if path == HTTP_CLIENT_FACTORY_PATH {
            continue;
        }
        let (production, _) = split_cfg_test(&lex_rust(text));
        for (line, construction) in reqwest_client_constructions(&production) {
            violations.push(format!(
                "{path}:{line}: {construction} outside the HTTP client factory; build every \
                 outbound HTTP client through `{HTTP_CLIENT_FACTORY_PATH}`, the only place that \
                 constructs a `reqwest` client: it returns a typed error instead of panicking and \
                 owns the TLS policy ({citation})"
            ));
        }
    }
    violations
}

#[test]
fn dependency_outbound_http_clients_built_only_by_factory() {
    let metadata = workspace_metadata();
    let root = workspace_root(metadata);
    let sources: BTreeMap<String, String> = members_or_panic(metadata)
        .iter()
        .flat_map(|member| rust_sources(&member.dir().join("src"), &root))
        .collect();
    assert!(
        sources.contains_key("crates/rs-matter-ws-controller/src/lib.rs"),
        "the production sources of `rs-matter-ws-controller` were not found"
    );
    let violations = check_http_clients_built_only_by_factory(&sources);
    assert!(
        violations.is_empty(),
        "{}",
        guardrail_report(
            "dependency_outbound_http_clients_built_only_by_factory",
            &http_client_factory_citation(),
            &violations
        )
    );
}

const SYNTHETIC_FACTORY: &str = r#"//! A synthetic HTTP client factory, the only place that may build clients.
use reqwest::ClientBuilder;

pub fn build_outbound_http_client() -> Result<reqwest::Client, reqwest::Error> {
    finish(reqwest::Client::builder())
}

fn finish(builder: ClientBuilder) -> Result<reqwest::Client, reqwest::Error> {
    builder.build()
}
"#;

#[test]
fn bite_http_client_factory_rejects_direct_reqwest_construction() {
    let qualified = r#"pub fn build() -> Option<reqwest::Client> {
    reqwest::Client::builder().build().ok()
}

pub fn plain() -> reqwest::Client {
    return ::reqwest::Client::new();
}

pub fn blocking() -> reqwest::blocking::Client {
    reqwest::blocking::Client::default()
}

pub fn configured() -> reqwest::ClientBuilder {
    reqwest::ClientBuilder::new()
}

pub async fn fetch(url: &str) -> reqwest::Result<reqwest::Response> {
    reqwest::get(url).await
}
"#;
    let imported = r#"use reqwest::Client;
use reqwest::{ClientBuilder, header::HeaderMap};
use reqwest as rq;
use reqwest::blocking::{self as sync_http, Client as BlockingHttp};

type Http = reqwest::Client;

fn a() -> Client {
    Client::new()
}

fn b(headers: HeaderMap) -> Client {
    Client::builder().default_headers(headers).build().unwrap()
}

fn c() -> rq::Client {
    rq::Client::default()
}

fn d() -> BlockingHttp {
    BlockingHttp::builder().build().unwrap()
}

fn e() -> Http {
    Http::new()
}

fn f() -> sync_http::Client {
    sync_http::Client::new()
}
"#;
    let glob = r#"mod outbound {
    use reqwest::*;

    pub fn build() -> Result<Client> {
        Client::builder().build()
    }
}
"#;
    let sources = BTreeMap::from(
        [
            ("crates/demo/src/qualified.rs", qualified),
            ("crates/demo/src/imported.rs", imported),
            ("crates/demo/src/glob.rs", glob),
            ("crates/demo/src/copied_factory.rs", SYNTHETIC_FACTORY),
        ]
        .map(|(path, text)| (path.to_string(), text.to_string())),
    );

    let violations = check_http_clients_built_only_by_factory(&sources);

    let expected = [
        (
            "qualified.rs",
            qualified,
            "reqwest::Client::builder()",
            "constructs a `reqwest` client (`reqwest::Client::builder`)",
        ),
        (
            "qualified.rs",
            qualified,
            "::reqwest::Client::new()",
            "constructs a `reqwest` client (`reqwest::Client::new`)",
        ),
        (
            "qualified.rs",
            qualified,
            "Client::default()",
            "constructs a `reqwest` client (`reqwest::blocking::Client::default`)",
        ),
        (
            "qualified.rs",
            qualified,
            "pub fn configured()",
            "names `reqwest`'s `ClientBuilder` (`reqwest::ClientBuilder`)",
        ),
        (
            "qualified.rs",
            qualified,
            "reqwest::ClientBuilder::new()",
            "names `reqwest`'s `ClientBuilder` (`reqwest::ClientBuilder::new`)",
        ),
        (
            "qualified.rs",
            qualified,
            "reqwest::get(url)",
            "calls `reqwest`'s `get` convenience function",
        ),
        (
            "imported.rs",
            imported,
            "use reqwest::{ClientBuilder",
            "names `reqwest`'s `ClientBuilder` (`ClientBuilder`)",
        ),
        (
            "imported.rs",
            imported,
            "Client::new()",
            "constructs a `reqwest` client (`Client::new`)",
        ),
        (
            "imported.rs",
            imported,
            "Client::builder()",
            "constructs a `reqwest` client (`Client::builder`)",
        ),
        (
            "imported.rs",
            imported,
            "rq::Client::default()",
            "constructs a `reqwest` client (`rq::Client::default`)",
        ),
        (
            "imported.rs",
            imported,
            "BlockingHttp::builder()",
            "constructs a `reqwest` client (`BlockingHttp::builder`)",
        ),
        (
            "imported.rs",
            imported,
            "Http::new()",
            "constructs a `reqwest` client (`Http::new`)",
        ),
        (
            "imported.rs",
            imported,
            "sync_http::Client::new()",
            "constructs a `reqwest` client (`sync_http::Client::new`)",
        ),
        (
            "glob.rs",
            glob,
            "Client::builder()",
            "constructs a `reqwest` client (`Client::builder`)",
        ),
        (
            "copied_factory.rs",
            SYNTHETIC_FACTORY,
            "use reqwest::ClientBuilder;",
            "names `reqwest`'s `ClientBuilder` (`reqwest::ClientBuilder`)",
        ),
        (
            "copied_factory.rs",
            SYNTHETIC_FACTORY,
            "finish(reqwest::Client::builder())",
            "constructs a `reqwest` client (`reqwest::Client::builder`)",
        ),
        (
            "copied_factory.rs",
            SYNTHETIC_FACTORY,
            "fn finish(builder: ClientBuilder)",
            "names `reqwest`'s `ClientBuilder` (`ClientBuilder`)",
        ),
    ];
    assert_eq!(violations.len(), expected.len(), "{violations:#?}");
    assert_every_violation_cites(&violations, &http_client_factory_citation());
    for (file, text, needle, description) in expected {
        let line = line_of(text, needle);
        assert_violation(
            &violations,
            &format!("crates/demo/src/{file}:{line}: {description}"),
            &[
                "outside the HTTP client factory",
                HTTP_CLIENT_FACTORY_PATH,
                SPEC_PATH,
                ADR_0005_PATH,
            ],
        );
    }
}

#[test]
fn bite_http_client_factory_accepts_factory_module_and_unrelated_client_types() {
    let unrelated = r##"use rs_matter_controller::dcl::DclClient;
use rs_matter_ws_client::MatterWsClient;

pub struct Client;

impl Client {
    pub fn new() -> Self {
        Client
    }

    pub fn builder() -> Self {
        Self::new()
    }
}

mod outbound {
    use reqwest::Client;

    pub async fn fetch(http: &Client, url: &str) -> reqwest::Result<String> {
        http.get(url).send().await?.text().await
    }
}

mod local {
    pub struct Client;

    impl Client {
        pub fn new() -> Self {
            Client
        }
    }

    pub fn build() -> Client {
        Client::new()
    }
}

pub fn unrelated_client_types() {
    let first = Client::new();
    let second = Client::builder();
    let ws = MatterWsClient::new("ws://localhost:5580/ws");
    let dcl = DclClient::new(Default::default());
    let hyper_builder = hyper::Client::builder();
    // reqwest::Client::new() in a comment builds nothing.
    let quoted = "reqwest::Client::builder()";
    let raw = r#"use reqwest::ClientBuilder;"#;
}

#[cfg(test)]
mod tests {
    #[test]
    fn mock_border_router_test_builds_its_own_client() {
        let direct = reqwest::Client::new();
    }
}
"##;
    let sources = BTreeMap::from([
        (
            HTTP_CLIENT_FACTORY_PATH.to_string(),
            SYNTHETIC_FACTORY.to_string(),
        ),
        (
            "crates/demo/src/unrelated.rs".to_string(),
            unrelated.to_string(),
        ),
    ]);

    assert_eq!(
        check_http_clients_built_only_by_factory(&sources),
        Vec::<String>::new()
    );
}

// Guardrail 6: compatibility fixtures pinned and never changed with the lockfile.

/// Lowercase hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes).iter() {
        hex.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]));
    }
    hex
}

/// One fixture set directory `fixtures/compat/<name>/`: the text of its `SHA256SUMS` (if any)
/// and the SHA-256 of every file in it, keyed by path relative to the set directory.
struct FixtureSet {
    name: String,
    sha256sums: Option<String>,
    digests: BTreeMap<String, String>,
}

/// What the guardrail sees of `fixtures/compat/`: the plain files directly inside it and its
/// fixture set directories.
struct CompatFixtures {
    root_files: Vec<String>,
    sets: Vec<FixtureSet>,
}

/// Splits a `sha256sum` line (`<digest>  <path>`, or `<digest> *<path>` in binary mode) into its
/// lowercase digest and its path without a leading `./`. `None` for malformed lines, escaped
/// names, and paths that are absolute or leave the set directory.
fn parse_sha256sums_line(line: &str) -> Option<(String, String)> {
    let digest = line.get(..64)?;
    if !digest.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let rest = line.get(64..)?;
    let path = rest
        .strip_prefix("  ")
        .or_else(|| rest.strip_prefix(" *"))?;
    let path = path.strip_prefix("./").unwrap_or(path);
    let escapes_set = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..");
    (!escapes_set).then(|| (digest.to_ascii_lowercase(), path.to_string()))
}

/// Guardrail 6, first half: `fixtures/compat/` exists and holds at least one fixture set, every
/// plain file directly inside it is `README.md`, and each set's `SHA256SUMS` lists every file of
/// the set except `SHA256SUMS` and `README.md`, once, with a matching digest and no missing or
/// extra entries.
fn check_compat_fixtures_pinned(fixtures: Option<&CompatFixtures>) -> Vec<String> {
    let citation = compat_fixtures_citation();
    let Some(fixtures) = fixtures else {
        return vec![format!(
            "`{COMPAT_FIXTURES_DIR}/` does not exist; commit the known-answer fixture sets there \
             (`golden-storage/` and `ota/`), each pinned by a `SHA256SUMS` file ({citation})"
        )];
    };
    let mut violations = Vec::new();
    if fixtures.sets.is_empty() {
        violations.push(format!(
            "`{COMPAT_FIXTURES_DIR}/` holds no fixture set directories; commit each known-answer \
             fixture set as `{COMPAT_FIXTURES_DIR}/<set>/` with a `SHA256SUMS` file ({citation})"
        ));
    }
    for file in fixtures
        .root_files
        .iter()
        .filter(|file| *file != "README.md")
    {
        violations.push(format!(
            "`{COMPAT_FIXTURES_DIR}/{file}` is outside every fixture set; move it into a set \
             directory `{COMPAT_FIXTURES_DIR}/<set>/` and list it in that set's `SHA256SUMS` \
             ({citation})"
        ));
    }
    for set in &fixtures.sets {
        let dir = format!("{COMPAT_FIXTURES_DIR}/{}", set.name);
        let Some(sha256sums) = &set.sha256sums else {
            violations.push(format!(
                "`{dir}/SHA256SUMS` is missing; pin every file of the set when the set is created, \
                 in a change that changes no dependency version, by running \
                 `sha256sum <files> > SHA256SUMS` inside `{dir}/` ({citation})"
            ));
            continue;
        };
        let mut listed: BTreeMap<String, usize> = BTreeMap::new();
        for (index, line) in sha256sums.lines().enumerate() {
            let location = format!("`{dir}/SHA256SUMS:{}`", index + 1);
            let Some((digest, path)) = parse_sha256sums_line(line) else {
                violations.push(format!(
                    "{location}: `{line}` is not a `sha256sum` line (`<64 hex digits>  <path \
                     relative to {dir}/>`) ({citation})"
                ));
                continue;
            };
            if let Some(first) = listed.get(&path) {
                violations.push(format!(
                    "{location}: `{path}` is listed again (first on line {first}); list each file \
                     once ({citation})"
                ));
                continue;
            }
            listed.insert(path.clone(), index + 1);
            if UNPINNED_SET_FILES.contains(&path.as_str()) {
                violations.push(format!(
                    "{location}: extra entry `{path}`; `SHA256SUMS` lists every file of the set \
                     except `SHA256SUMS` and `README.md` ({citation})"
                ));
                continue;
            }
            match set.digests.get(&path) {
                None => violations.push(format!(
                    "{location}: lists `{path}`, but `{dir}/{path}` does not exist; fixtures are \
                     never deleted, renamed, or regenerated, so restore the committed file \
                     ({citation})"
                )),
                Some(actual) if *actual != digest => violations.push(format!(
                    "`{dir}/{path}` has SHA-256 `{actual}`, but {location} pins `{digest}`; \
                     committed fixtures are the compatibility contract and are never \
                     regenerated or edited, so restore the committed bytes, and treat a drift \
                     that a dependency change causes as a blocker, never as a reason to refresh \
                     the fixture ({citation})"
                )),
                Some(_) => {}
            }
        }
        for path in set.digests.keys() {
            if !UNPINNED_SET_FILES.contains(&path.as_str()) && !listed.contains_key(path) {
                violations.push(format!(
                    "`{dir}/{path}` is not listed in `{dir}/SHA256SUMS`; pin every fixture file \
                     by digest (append the `sha256sum {path}` output, run inside `{dir}/`) in a \
                     change that changes no dependency version ({citation})"
                ));
            }
        }
    }
    violations
}

/// A commit and the paths under `Cargo.lock` and `fixtures/compat/` that it changes.
#[derive(Debug)]
struct CommitChange {
    sha: String,
    subject: String,
    paths: Vec<String>,
}

/// Parses `git log --format=%x1e%H%x1f%s --name-only` output.
fn parse_git_log_name_only(output: &str) -> Vec<CommitChange> {
    output
        .split('\u{1e}')
        .filter_map(|record| {
            let mut lines = record.lines();
            let (sha, subject) = lines.next()?.split_once('\u{1f}')?;
            Some(CommitChange {
                sha: sha.trim().to_string(),
                subject: subject.to_string(),
                paths: lines
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect(),
            })
        })
        .collect()
}

/// Guardrail 6, second half: no commit changes both `Cargo.lock` and anything under
/// `fixtures/compat/`.
fn check_lockfile_and_fixtures_never_change_together(commits: &[CommitChange]) -> Vec<String> {
    let citation = compat_fixtures_citation();
    let fixture_prefix = format!("{COMPAT_FIXTURES_DIR}/");
    commits
        .iter()
        .filter(|commit| commit.paths.iter().any(|path| path == "Cargo.lock"))
        .filter_map(|commit| {
            let fixtures: Vec<String> = commit
                .paths
                .iter()
                .filter(|path| path.starts_with(&fixture_prefix))
                .map(|path| format!("`{path}`"))
                .collect();
            (!fixtures.is_empty()).then(|| {
                format!(
                    "commit {} (`{}`) changes both `Cargo.lock` and fixtures under \
                     `{fixture_prefix}` ({}); fixtures are never regenerated or edited in a change \
                     that changes a dependency version ({citation}). Split the fixture change and \
                     the lockfile change into separate commits before this history is shared, \
                     and verify the fixtures against the build from before the dependency change",
                    commit.sha.get(..12).unwrap_or(&commit.sha),
                    commit.subject,
                    fixtures.join(", ")
                )
            })
        })
        .collect()
}

/// Reads `fixtures/compat/` under `root`; `None` when it does not exist.
fn load_compat_fixtures(root: &Path) -> Option<CompatFixtures> {
    let dir = root.join(COMPAT_FIXTURES_DIR);
    if !dir.is_dir() {
        return None;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("read `{}`: {err}", dir.display()))
        .map(|entry| entry.expect("fixture dir entry").path())
        .collect();
    entries.sort();
    let mut fixtures = CompatFixtures {
        root_files: Vec::new(),
        sets: Vec::new(),
    };
    for entry in entries {
        let name = relative_path(&entry, &dir);
        if !entry.is_dir() {
            fixtures.root_files.push(name);
            continue;
        }
        let mut files = Vec::new();
        collect_files(&entry, &mut files);
        let digests = files
            .iter()
            .map(|file| {
                let bytes =
                    fs::read(file).unwrap_or_else(|err| panic!("read `{}`: {err}", file.display()));
                (relative_path(file, &entry), sha256_hex(&bytes))
            })
            .collect();
        let sha256sums_path = entry.join("SHA256SUMS");
        let sha256sums = sha256sums_path.is_file().then(|| {
            let bytes = fs::read(&sha256sums_path)
                .unwrap_or_else(|err| panic!("read `{}`: {err}", sha256sums_path.display()));
            String::from_utf8_lossy(&bytes).into_owned()
        });
        fixtures.sets.push(FixtureSet {
            name,
            sha256sums,
            digests,
        });
    }
    Some(fixtures)
}

/// Commits reachable from `HEAD` that change `Cargo.lock` or anything under `fixtures/compat/`.
fn lockfile_and_fixture_commits(root: &Path) -> Vec<CommitChange> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotePath=false", "log", "--full-history"])
        .args(["--no-renames", "--name-only", "--format=%x1e%H%x1f%s"])
        .args(["--", "Cargo.lock", COMPAT_FIXTURES_DIR])
        .output()
        .expect("run git log");
    assert!(
        output.status.success(),
        "`git log -- Cargo.lock {COMPAT_FIXTURES_DIR}` failed; guardrail \
         `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` needs the \
         repository's git history:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    parse_git_log_name_only(&String::from_utf8_lossy(&output.stdout))
}

#[test]
fn dependency_compat_fixtures_pinned_and_never_changed_with_lockfile() {
    let root = repo_root();
    let mut violations = check_compat_fixtures_pinned(load_compat_fixtures(&root).as_ref());
    violations.extend(check_lockfile_and_fixtures_never_change_together(
        &lockfile_and_fixture_commits(&root),
    ));
    assert!(
        violations.is_empty(),
        "{}",
        guardrail_report(
            "dependency_compat_fixtures_pinned_and_never_changed_with_lockfile",
            &compat_fixtures_citation(),
            &violations
        )
    );
}

#[test]
fn bite_compat_fixtures_rejects_unpinned_missing_and_changed_files() {
    let chip = sha256_hex(b"{\"sdk-config\": {}}");
    let config = sha256_hex(b"{\"fabric_label\": \"compat\"}");
    let edited = sha256_hex(b"{\"fabric_label\": \"edited\"}");
    let readme = sha256_hex(b"# Golden storage\n");
    let sha256sums = format!(
        "{chip}  chip.json\n{edited}  config.json\n{chip}  gone.json\nnot a sha256sum line\n\
         {chip}  chip.json\n{readme}  README.md\n"
    );
    let fixtures = CompatFixtures {
        root_files: vec!["README.md".to_string(), "stray.bin".to_string()],
        sets: vec![
            FixtureSet {
                name: "golden-storage".to_string(),
                sha256sums: Some(sha256sums.clone()),
                digests: BTreeMap::from([
                    ("chip.json".to_string(), chip),
                    ("config.json".to_string(), config.clone()),
                    ("extra.bin".to_string(), sha256_hex(b"extra")),
                    ("README.md".to_string(), readme),
                    ("SHA256SUMS".to_string(), sha256_hex(sha256sums.as_bytes())),
                ]),
            },
            FixtureSet {
                name: "ota".to_string(),
                sha256sums: None,
                digests: BTreeMap::from([("image.ota".to_string(), sha256_hex(b"ota"))]),
            },
        ],
    };

    let violations = check_compat_fixtures_pinned(Some(&fixtures));

    assert_eq!(violations.len(), 8, "{violations:#?}");
    assert_every_violation_cites(&violations, &compat_fixtures_citation());
    let sums = "`fixtures/compat/golden-storage/SHA256SUMS";
    assert_violation(
        &violations,
        "`fixtures/compat/stray.bin` is outside every fixture set",
        &["list it in that set's `SHA256SUMS`"],
    );
    assert_violation(
        &violations,
        &format!("`fixtures/compat/golden-storage/config.json` has SHA-256 `{config}`"),
        &[
            &format!("{sums}:2` pins `{edited}`"),
            "never regenerated or edited",
            "never as a reason to refresh the fixture",
        ],
    );
    assert_violation(
        &violations,
        &format!("{sums}:3`: lists `gone.json`"),
        &["`fixtures/compat/golden-storage/gone.json` does not exist"],
    );
    assert_violation(
        &violations,
        &format!("{sums}:4`: `not a sha256sum line` is not a `sha256sum` line"),
        &[],
    );
    assert_violation(
        &violations,
        &format!("{sums}:5`: `chip.json` is listed again (first on line 1)"),
        &[],
    );
    assert_violation(
        &violations,
        &format!("{sums}:6`: extra entry `README.md`"),
        &["except `SHA256SUMS` and `README.md`"],
    );
    assert_violation(
        &violations,
        "`fixtures/compat/golden-storage/extra.bin` is not listed in \
         `fixtures/compat/golden-storage/SHA256SUMS`",
        &["in a change that changes no dependency version"],
    );
    assert_violation(
        &violations,
        "`fixtures/compat/ota/SHA256SUMS` is missing",
        &["`sha256sum <files> > SHA256SUMS`"],
    );
}

#[test]
fn bite_compat_fixtures_rejects_missing_or_empty_fixture_root() {
    let missing = check_compat_fixtures_pinned(None);
    assert_eq!(missing.len(), 1, "{missing:#?}");
    assert_every_violation_cites(&missing, &compat_fixtures_citation());
    assert_violation(
        &missing,
        "`fixtures/compat/` does not exist",
        &[
            "`golden-storage/`",
            "`ota/`",
            "`SHA256SUMS`",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );
    let empty = CompatFixtures {
        root_files: vec!["README.md".to_string()],
        sets: Vec::new(),
    };
    let violations = check_compat_fixtures_pinned(Some(&empty));
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites(&violations, &compat_fixtures_citation());
    assert_violation(
        &violations,
        "`fixtures/compat/` holds no fixture set directories",
        &[SPEC_PATH, ADR_0005_PATH],
    );
}

#[test]
fn bite_compat_fixtures_rejects_commit_changing_lockfile_and_fixtures() {
    let log = "\u{1e}1111111111111111111111111111111111111111\u{1f}build(deps): bump sha2 and \
               refresh fixtures\n\nCargo.lock\nfixtures/compat/ota/image.ota\n\
               fixtures/compat/ota/SHA256SUMS\n\
               \u{1e}2222222222222222222222222222222222222222\u{1f}test(compat): add golden \
               storage fixtures\n\nfixtures/compat/golden-storage/chip.json\n\
               \u{1e}3333333333333333333333333333333333333333\u{1f}build(deps): drop unused \
               declarations\n\nCargo.lock\n";
    let commits = parse_git_log_name_only(log);
    assert_eq!(commits.len(), 3, "{commits:#?}");

    let violations = check_lockfile_and_fixtures_never_change_together(&commits);

    assert_eq!(violations.len(), 1, "{violations:#?}");
    // The commit half cites the same rules as the fixture half, `fixtures/compat/README.md`
    // included.
    assert_every_violation_cites(&violations, &compat_fixtures_citation());
    assert_violation(
        &violations,
        "commit 111111111111 (`build(deps): bump sha2 and refresh fixtures`) changes both \
         `Cargo.lock` and fixtures under `fixtures/compat/`",
        &[
            "`fixtures/compat/ota/image.ota`, `fixtures/compat/ota/SHA256SUMS`",
            "never regenerated or edited in a change that changes a dependency version",
            "Split the fixture change and the lockfile change into separate commits",
            SPEC_PATH,
            ADR_0005_PATH,
        ],
    );
}

#[test]
fn bite_compat_fixtures_accepts_pinned_sets_and_separate_commits() {
    // FIPS 180-2 known answer, so the digests that the live test computes can be trusted.
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let image = sha256_hex(b"synthetic ota image");
    let expected_digest = sha256_hex(b"expected digest");
    let vector = sha256_hex(b"{}");
    // Text and binary mode, a leading `./`, and uppercase hex are all `sha256sum -c` input.
    let sha256sums = format!(
        "{image}  image.ota\n{} *./expected-digest.txt\n{vector}  nested/vector.json\n",
        expected_digest.to_ascii_uppercase()
    );
    let fixtures = CompatFixtures {
        root_files: vec!["README.md".to_string()],
        sets: vec![FixtureSet {
            name: "ota".to_string(),
            sha256sums: Some(sha256sums.clone()),
            digests: BTreeMap::from([
                ("image.ota".to_string(), image),
                ("expected-digest.txt".to_string(), expected_digest),
                ("nested/vector.json".to_string(), vector),
                ("README.md".to_string(), sha256_hex(b"provenance")),
                ("SHA256SUMS".to_string(), sha256_hex(sha256sums.as_bytes())),
            ]),
        }],
    };
    assert_eq!(
        check_compat_fixtures_pinned(Some(&fixtures)),
        Vec::<String>::new()
    );

    let commits = parse_git_log_name_only(
        "\u{1e}aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\u{1f}build(deps): drop unused \
         declarations\n\nCargo.lock\n\
         \u{1e}bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\u{1f}test(compat): add the OTA fixture \
         set\n\nfixtures/compat/ota/image.ota\nfixtures/compat/ota/SHA256SUMS\n",
    );
    assert_eq!(commits.len(), 2, "{commits:#?}");
    assert_eq!(
        check_lockfile_and_fixtures_never_change_together(&commits),
        Vec::<String>::new()
    );
}

// Guardrail 7: upstream `rs-matter-controller` is built from a clean checkout of upstream `main`.

const UPSTREAM_CHECKOUT_TICKET_PATH: &str =
    ".scratch/matter-rs-server/issues/38-upstream-checkout-clean-main-guardrail.md";
const PARALLEL_WORK_PATH: &str = "docs/agents/parallel-work.md";
const PINNED_UPSTREAM_SCRIPT_PATH: &str = "scripts/run-with-pinned-upstream.sh";
/// The upstream branch that every upstream commit this workspace builds must be reachable from.
const UPSTREAM_MAIN_REF: &str = "refs/heads/main";
/// Optionally names the upstream commit (7 to 40 hex digits) that the checkout's HEAD must be,
/// such as the commit a brief names. `scripts/run-with-pinned-upstream.sh` sets it to the pin.
const EXPECTED_UPSTREAM_COMMIT_ENV: &str = "MATTER_RS_UPSTREAM_COMMIT";
/// File names that make an upstream path a build input wherever it lies: the manifests.
const UPSTREAM_MANIFEST_FILE_NAMES: [&str; 2] = ["Cargo.toml", "Cargo.lock"];
/// Variables that point `git` at a repository other than the one around its working directory.
/// A test run started from a git hook of this repository inherits them.
const GIT_REPOSITORY_ENV: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

fn upstream_checkout_citation() -> String {
    format!("{UPSTREAM_CHECKOUT_TICKET_PATH}; {PARALLEL_WORK_PATH} rules 7, 10, and 11")
}

/// Whether the upstream HEAD is reachable from upstream `main`
/// (`git merge-base --is-ancestor <HEAD> <main>`).
#[derive(Debug)]
enum MainAncestry {
    /// HEAD is `main`'s commit or one of its ancestors.
    Reachable,
    /// HEAD is not reachable from `main`; holds `main`'s commit.
    NotReachable { main: String },
    /// Git could not tell, for example because the checkout has no `main` branch.
    Unknown(String),
}

/// What the guardrail learns about the upstream checkout that `cargo metadata` resolves for
/// `rs-matter-controller`, all of it read without writing to that checkout. Paths are absolute
/// with symlinks resolved, so they compare with `toplevel`.
#[derive(Debug)]
struct UpstreamCheckout {
    /// The upstream `rs-matter-controller` package directory.
    controller_dir: PathBuf,
    /// `git rev-parse --show-toplevel` in `controller_dir`, or git's error when that directory is
    /// not inside a git checkout.
    toplevel: Result<PathBuf, String>,
    /// Whether that checkout tracks `controller_dir/Cargo.toml` (`git ls-files --error-unmatch`),
    /// so that a plain copy of upstream inside another repository cannot pass as a checkout.
    controller_manifest_tracked: Result<bool, String>,
    /// The directory of every package in `cargo metadata`.
    package_dirs: Vec<PathBuf>,
    /// `git status --porcelain=v2 --branch -z --untracked-files=all` in `toplevel`, or git's
    /// error.
    status: Result<String, String>,
    /// Whether the HEAD that `status` reports is reachable from upstream `main`.
    head_on_main: MainAncestry,
    /// The value of `MATTER_RS_UPSTREAM_COMMIT`, when it is set.
    expected_head: Option<String>,
}

/// One path that `git status --porcelain=v2` reports as changed, relative to the top level.
#[derive(Debug, PartialEq, Eq)]
struct GitStatusEntry {
    path: String,
    /// Where a rename or copy started.
    original_path: Option<String>,
    /// What changed, in words (`staged modified`, `unstaged deleted`, `untracked`).
    change: String,
}

/// `git status --porcelain=v2 --branch -z` output, parsed.
#[derive(Debug, PartialEq, Eq)]
struct GitStatus {
    /// HEAD's commit (`# branch.oid`), or `None` before the first commit.
    head: Option<String>,
    /// The checked-out branch (`# branch.head`), or `None` for a detached HEAD.
    branch: Option<String>,
    entries: Vec<GitStatusEntry>,
}

/// Describes the `XY` code of a porcelain v2 entry in words: `X` is the staged (index) side, `Y`
/// the unstaged (work tree) side, and `.` means unchanged.
fn describe_status_code(xy: &str) -> String {
    let mut codes = xy.chars();
    let sides = [("staged", codes.next()), ("unstaged", codes.next())];
    let parts: Vec<String> = sides
        .into_iter()
        .filter_map(|(side, code)| {
            let word = match code? {
                '.' => return None,
                'M' => "modified",
                'T' => "type changed",
                'A' => "added",
                'D' => "deleted",
                'R' => "renamed",
                'C' => "copied",
                other => return Some(format!("{side} `{other}`")),
            };
            Some(format!("{side} {word}"))
        })
        .collect();
    if parts.is_empty() {
        format!("changed (`{xy}`)")
    } else {
        parts.join(", ")
    }
}

/// Parses `git status --porcelain=v2 --branch -z` output. Fails on a record it does not know and
/// on output without the `# branch.oid` and `# branch.head` headers, so output in another format
/// can never pass as a clean tree.
fn parse_porcelain_v2_status(output: &str) -> Result<GitStatus, String> {
    let mut head = None;
    let mut branch = None;
    let mut entries = Vec::new();
    let mut records = output.split('\0').filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("# ") {
            if let Some(oid) = header.strip_prefix("branch.oid ") {
                head = Some((oid != "(initial)").then(|| oid.to_string()));
            } else if let Some(name) = header.strip_prefix("branch.head ") {
                branch = Some((name != "(detached)").then(|| name.to_string()));
            }
            continue;
        }
        let malformed = || format!("unrecognized `git status --porcelain=v2` record `{record}`");
        let (kind, rest) = record.split_once(' ').ok_or_else(malformed)?;
        // Changed entries hold a fixed number of space-separated fields before the path, which
        // may itself contain spaces.
        let field_count = match kind {
            "1" => 8,
            "2" => 9,
            "u" => 10,
            "?" if !rest.is_empty() => {
                entries.push(GitStatusEntry {
                    path: rest.to_string(),
                    original_path: None,
                    change: "untracked".to_string(),
                });
                continue;
            }
            "!" => continue,
            _ => return Err(malformed()),
        };
        let fields: Vec<&str> = rest.splitn(field_count, ' ').collect();
        let (Some(&xy), Some(&path)) = (fields.first(), fields.get(field_count - 1)) else {
            return Err(malformed());
        };
        if path.is_empty() {
            return Err(malformed());
        }
        let path = path.to_string();
        let entry = match kind {
            "2" => {
                let original = records.next().ok_or_else(|| {
                    format!("rename or copy record `{record}` lacks its original path")
                })?;
                GitStatusEntry {
                    path,
                    original_path: Some(original.to_string()),
                    change: format!("{} from `{original}`", describe_status_code(xy)),
                }
            }
            "u" => GitStatusEntry {
                path,
                original_path: None,
                change: format!("unmerged (`{xy}`)"),
            },
            _ => GitStatusEntry {
                path,
                original_path: None,
                change: describe_status_code(xy),
            },
        };
        entries.push(entry);
    }
    match (head, branch) {
        (Some(head), Some(branch)) => Ok(GitStatus {
            head,
            branch,
            entries,
        }),
        _ => Err(
            "the output lacks the `# branch.oid` or `# branch.head` header of `--branch`"
                .to_string(),
        ),
    }
}

/// The directories of `package_dirs` inside `toplevel`, relative to it with a trailing `/`
/// (`crates/rs-matter-controller/`), or `""` for a package at the top level. Compares whole path
/// components, so `/p/matter-rs-server` is not inside `/p/matter-rs`.
fn relative_package_dirs(toplevel: &Path, package_dirs: &[PathBuf]) -> Vec<String> {
    package_dirs
        .iter()
        .filter_map(|dir| dir.strip_prefix(toplevel).ok())
        .map(|relative| {
            let relative = relative.to_string_lossy().replace('\\', "/");
            if relative.is_empty() {
                relative
            } else {
                format!("{relative}/")
            }
        })
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect()
}

/// Whether `path`, relative to the upstream top level, is a build input of this workspace: inside
/// one of `package_dirs`, or an upstream manifest (`Cargo.toml` or `Cargo.lock`) anywhere.
fn is_upstream_build_input(path: &str, package_dirs: &[String]) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    UPSTREAM_MANIFEST_FILE_NAMES.contains(&file_name)
        || package_dirs
            .iter()
            .any(|dir| path.starts_with(dir.as_str()))
}

/// The directory of the one upstream `rs-matter-controller` package that `cargo metadata` lists.
fn upstream_controller_dir(metadata: &Value) -> Result<PathBuf, String> {
    let citation = upstream_checkout_citation();
    let manifests: Vec<&str> = metadata_packages(metadata)
        .iter()
        .filter(|package| package["name"] == UPSTREAM_PACKAGE)
        .map(|package| package["manifest_path"].as_str().unwrap_or_default())
        .collect();
    match manifests.as_slice() {
        [manifest] => Path::new(manifest)
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .ok_or_else(|| {
                format!(
                    "`cargo metadata` reports no package directory for the upstream \
                     `{UPSTREAM_PACKAGE}` package (manifest path `{manifest}`), so its checkout \
                     cannot be found ({citation})"
                )
            }),
        [] => Err(format!(
            "cannot resolve the upstream `{UPSTREAM_PACKAGE}` package: `cargo metadata` lists no \
             package of that name, so nothing shows which upstream checkout this workspace builds \
             ({citation})"
        )),
        several => Err(format!(
            "cannot resolve the upstream `{UPSTREAM_PACKAGE}` package: `cargo metadata` lists {} \
             packages of that name (`{}`), so the upstream checkout is ambiguous; depend on \
             exactly one ({citation})",
            several.len(),
            several.join("`, `")
        )),
    }
}

/// Guardrail 7: the upstream checkout that `cargo metadata` resolves for `rs-matter-controller` is
/// a git checkout that tracks the package, holds no uncommitted change (staged, unstaged, or
/// untracked) to this workspace's build inputs, and has a HEAD that is reachable from upstream
/// `main` (and is the commit that `MATTER_RS_UPSTREAM_COMMIT` names, when it is set). The build
/// inputs are the directory of every package that `cargo metadata` resolves from inside the
/// checkout and every `Cargo.toml` and `Cargo.lock` in it; changes elsewhere, such as upstream's
/// `.scratch/` notes, pass, because no build reads them. Fails closed whenever git cannot
/// describe the checkout.
fn check_upstream_checkout_clean_main(checkout: &UpstreamCheckout) -> Vec<String> {
    let citation = upstream_checkout_citation();
    let controller_dir = checkout.controller_dir.display();
    let unverifiable = |reason: String| {
        vec![format!(
            "{reason}, so nothing shows which upstream commit this workspace builds; build \
             `{UPSTREAM_PACKAGE}` from a clean git checkout of upstream `main` (a clone, never a \
             plain copy), or run against a pinned clone with `{PINNED_UPSTREAM_SCRIPT_PATH}` \
             ({citation})"
        )]
    };
    let toplevel = match &checkout.toplevel {
        Ok(toplevel) => toplevel,
        Err(error) => {
            return unverifiable(format!(
                "the upstream `{UPSTREAM_PACKAGE}` package directory `{controller_dir}` that \
                 `cargo metadata` resolves is not inside a git checkout (`git rev-parse \
                 --show-toplevel`: {error})"
            ));
        }
    };
    let top = toplevel.display();
    if !checkout.controller_dir.starts_with(toplevel) {
        return unverifiable(format!(
            "`{controller_dir}` lies outside the git checkout `{top}` that git reports for it"
        ));
    }
    match &checkout.controller_manifest_tracked {
        Ok(true) => {}
        Ok(false) => {
            return unverifiable(format!(
                "the git checkout `{top}` around `{controller_dir}` does not track its \
                 `Cargo.toml`, so that directory is no upstream checkout (it may be a copy inside \
                 another repository)"
            ));
        }
        Err(error) => {
            return unverifiable(format!(
                "cannot tell whether the git checkout `{top}` tracks \
                 `{controller_dir}/Cargo.toml` (`git ls-files --error-unmatch`: {error})"
            ));
        }
    }
    let status = match checkout
        .status
        .as_deref()
        .map_err(String::clone)
        .and_then(parse_porcelain_v2_status)
    {
        Ok(status) => status,
        Err(error) => {
            return unverifiable(format!(
                "cannot read the state of the upstream checkout `{top}` (`git status \
                 --porcelain=v2 --branch -z --untracked-files=all`: {error})"
            ));
        }
    };
    let package_dirs = relative_package_dirs(toplevel, &checkout.package_dirs);
    let (inputs, others): (Vec<&GitStatusEntry>, Vec<&GitStatusEntry>) =
        status.entries.iter().partition(|entry| {
            is_upstream_build_input(&entry.path, &package_dirs)
                || entry
                    .original_path
                    .as_deref()
                    .is_some_and(|original| is_upstream_build_input(original, &package_dirs))
        });
    let mut reasons = Vec::new();
    match (&status.head, &checkout.head_on_main) {
        (None, _) => reasons.push("it has no commit".to_string()),
        (Some(_), MainAncestry::Reachable) => {}
        (Some(_), MainAncestry::NotReachable { main }) => {
            reasons.push(format!(
                "HEAD is not reachable from upstream `main` (`{main}`)"
            ));
        }
        (Some(_), MainAncestry::Unknown(error)) => reasons.push(format!(
            "cannot tell whether HEAD is reachable from upstream `main` ({error})"
        )),
    }
    if let Some(expected) = &checkout.expected_head {
        let is_commit_hash =
            (7..=40).contains(&expected.len()) && expected.chars().all(|c| c.is_ascii_hexdigit());
        if !is_commit_hash {
            reasons.push(format!(
                "`{EXPECTED_UPSTREAM_COMMIT_ENV}` is `{expected}`, not a commit hash of 7 to 40 \
                 hex digits"
            ));
        } else if !status
            .head
            .as_deref()
            .is_some_and(|head| head.starts_with(&expected.to_ascii_lowercase()))
        {
            reasons.push(format!(
                "HEAD is not the upstream commit `{expected}` that \
                 `{EXPECTED_UPSTREAM_COMMIT_ENV}` names"
            ));
        }
    }
    match inputs.len() {
        0 => {}
        1 => reasons.push("1 build input of this workspace has uncommitted changes".to_string()),
        count => reasons.push(format!(
            "{count} build inputs of this workspace have uncommitted changes"
        )),
    }
    if reasons.is_empty() {
        return Vec::new();
    }
    let branch = status.branch.as_deref().map_or_else(
        || "none (detached HEAD)".to_string(),
        |branch| format!("`{branch}`"),
    );
    let head = status
        .head
        .as_deref()
        .map_or_else(|| "none".to_string(), |head| format!("`{head}`"));
    let scope: Vec<String> = package_dirs
        .iter()
        .map(|dir| {
            if dir.is_empty() {
                "the whole checkout".to_string()
            } else {
                format!("`{dir}`")
            }
        })
        .chain(std::iter::once(
            "every `Cargo.toml` and `Cargo.lock`".to_string(),
        ))
        .collect();
    let dirty = if inputs.is_empty() {
        "none".to_string()
    } else {
        inputs
            .iter()
            .map(|entry| format!("`{}` ({})", entry.path, entry.change))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let elsewhere = match others.len() {
        0 => String::new(),
        1 => "; 1 more changed path lies outside them".to_string(),
        count => format!("; {count} more changed paths lie outside them"),
    };
    vec![format!(
        "the upstream checkout `{top}` that `cargo metadata` resolves for `{UPSTREAM_PACKAGE}` \
         is not the clean upstream `main` commit this run must build: {}. Branch: {branch}. \
         HEAD: {head}. Dirty build inputs ({}): {dirty}{elsewhere}. Every build and test of this \
         workspace compiles that working tree, so their results verify no upstream commit: wait \
         until it is clean `main` again and re-run, or run against a pinned clone with \
         `{PINNED_UPSTREAM_SCRIPT_PATH}`, and record the upstream branch and HEAD next to each \
         result; never change the upstream repository ({citation})",
        reasons.join("; "),
        scope.join(", ")
    )]
}

/// Runs read-only `git` in `dir`. `--no-optional-locks` keeps commands such as `git status` from
/// rewriting the upstream index (and from contending for its `index.lock` with an upstream
/// session), and dropping `GIT_REPOSITORY_ENV` keeps a run from a git hook of this repository
/// reading the checkout around `dir`. Returns the exit code (`None` after a signal), stdout, and
/// stderr.
fn run_upstream_git(dir: &Path, args: &[&str]) -> Result<(Option<i32>, String, String), String> {
    let mut command = Command::new("git");
    for variable in GIT_REPOSITORY_ENV {
        command.env_remove(variable);
    }
    let output = command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|err| format!("cannot run `git`: {err}"))?;
    Ok((
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

/// `run_upstream_git` for a command that must succeed: its stdout, or what went wrong.
fn upstream_git_stdout(dir: &Path, args: &[&str]) -> Result<String, String> {
    match run_upstream_git(dir, args)? {
        (Some(0), stdout, _) => Ok(stdout),
        (code, _, stderr) => Err(format!(
            "`git {}` in `{}` exited with {}: {stderr}",
            args.join(" "),
            dir.display(),
            code.map_or_else(|| "a signal".to_string(), |code| format!("status {code}"))
        )),
    }
}

/// Whether `head` is reachable from upstream `main` in the checkout at `toplevel`.
fn main_ancestry(toplevel: &Path, head: &str) -> MainAncestry {
    let main_commit = format!("{UPSTREAM_MAIN_REF}^{{commit}}");
    let main = match upstream_git_stdout(
        toplevel,
        &["rev-parse", "--verify", "--quiet", &main_commit],
    ) {
        Ok(main) => main.trim().to_string(),
        Err(error) => {
            return MainAncestry::Unknown(format!("the checkout has no branch `main`: {error}"));
        }
    };
    match run_upstream_git(toplevel, &["merge-base", "--is-ancestor", head, &main]) {
        Ok((Some(0), ..)) => MainAncestry::Reachable,
        Ok((Some(1), ..)) => MainAncestry::NotReachable { main },
        Ok((code, _, stderr)) => MainAncestry::Unknown(format!(
            "`git merge-base --is-ancestor {head} {main}` exited with {code:?}: {stderr}"
        )),
        Err(error) => MainAncestry::Unknown(error),
    }
}

/// Reads the upstream checkout around `controller_dir` with read-only `git` commands.
fn probe_upstream_checkout(metadata: &Value, controller_dir: &Path) -> UpstreamCheckout {
    let resolve = |dir: &Path| fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let controller_dir = resolve(controller_dir);
    let package_dirs = metadata_packages(metadata)
        .iter()
        .filter_map(|package| package["manifest_path"].as_str())
        .filter_map(|manifest| Path::new(manifest).parent())
        .map(resolve)
        .collect();
    let toplevel = upstream_git_stdout(&controller_dir, &["rev-parse", "--show-toplevel"])
        .map(|stdout| resolve(Path::new(stdout.strip_suffix('\n').unwrap_or(&stdout))));
    let controller_manifest_tracked = match run_upstream_git(
        &controller_dir,
        &["ls-files", "--error-unmatch", "--", "Cargo.toml"],
    ) {
        Ok((Some(0), ..)) => Ok(true),
        Ok((Some(1), ..)) => Ok(false),
        Ok((code, _, stderr)) => Err(format!("exited with {code:?}: {stderr}")),
        Err(error) => Err(error),
    };
    let status = match &toplevel {
        Ok(toplevel) => upstream_git_stdout(
            toplevel,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--untracked-files=all",
            ],
        ),
        Err(error) => Err(error.clone()),
    };
    let head = status
        .as_deref()
        .ok()
        .and_then(|output| parse_porcelain_v2_status(output).ok())
        .and_then(|status| status.head);
    let head_on_main = match (&toplevel, head) {
        (Ok(toplevel), Some(head)) => main_ancestry(toplevel, &head),
        _ => MainAncestry::Unknown("the checkout reports no HEAD commit".to_string()),
    };
    UpstreamCheckout {
        controller_dir,
        toplevel,
        controller_manifest_tracked,
        package_dirs,
        status,
        head_on_main,
        expected_head: std::env::var_os(EXPECTED_UPSTREAM_COMMIT_ENV)
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.is_empty()),
    }
}

#[test]
fn dependency_rs_matter_controller_built_from_clean_upstream_main() {
    let metadata = workspace_metadata();
    let violations = match upstream_controller_dir(metadata) {
        Ok(controller_dir) => {
            check_upstream_checkout_clean_main(&probe_upstream_checkout(metadata, &controller_dir))
        }
        Err(violation) => vec![violation],
    };
    assert!(
        violations.is_empty(),
        "Dependency guardrail `dependency_rs_matter_controller_built_from_clean_upstream_main` \
         failed ({}):\n{}",
        upstream_checkout_citation(),
        violations.join("\n")
    );
}

// Upstream commits that `git -C /home/gp/Projects/matter-rs reflog` names on 2026-11-10.
const UPSTREAM_MAIN_D7D3AE3: &str = "d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1";
const UPSTREAM_MAIN_1D2B70D: &str = "1d2b70df26e746bf07daf3c460e16917f8fd5566";
const UPSTREAM_MAIN_DA137B7: &str = "da137b7b0f3c862a40c821e631857c658a2290a1";
const UPSTREAM_WAVE2_WIP_CEA22F2: &str = "cea22f22cc5656bcc343af1a8eb6a6414b3cfd1d";
const UPSTREAM_WAVE2_INTEGRATION_04793CC: &str = "04793cc9c62e09881e50a50e9ccacc9881fa4b54";
const SYNTHETIC_BLOB: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

/// A porcelain v2 record of an ordinary change (`1 <XY> N... <modes> <blobs> <path>`).
fn ordinary_record(xy: &str, head_blob: &str, index_blob: &str, path: &str) -> String {
    format!("1 {xy} N... 100644 100644 100644 {head_blob} {index_blob} {path}")
}

fn changed_record(xy: &str, path: &str) -> String {
    ordinary_record(xy, SYNTHETIC_BLOB, SYNTHETIC_BLOB, path)
}

/// `git status --porcelain=v2 --branch -z` output: the two `--branch` headers, then `records`.
fn synthetic_porcelain_status(head: &str, branch: &str, records: &[String]) -> String {
    [
        format!("# branch.oid {head}"),
        format!("# branch.head {branch}"),
    ]
    .iter()
    .chain(records)
    .map(|record| format!("{record}\0"))
    .collect()
}

/// The upstream checkout `/home/gp/Projects/matter-rs` with `rs-matter-controller` in
/// `crates/rs-matter-controller/`, beside this workspace at `/home/gp/Projects/matter-rs-server`.
fn synthetic_upstream_checkout(status: String, head_on_main: MainAncestry) -> UpstreamCheckout {
    UpstreamCheckout {
        controller_dir: PathBuf::from("/home/gp/Projects/matter-rs/crates/rs-matter-controller"),
        toplevel: Ok(PathBuf::from("/home/gp/Projects/matter-rs")),
        controller_manifest_tracked: Ok(true),
        package_dirs: [
            "/home/gp/Projects/matter-rs/crates/rs-matter-controller",
            "/home/gp/Projects/matter-rs-server/crates/matter-rs-server",
            "/home/gp/Projects/matter-rs-server/crates/rs-matter-ws-client",
            "/home/gp/Projects/matter-rs-server/crates/rs-matter-ws-controller",
            "/home/gp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tokio-1.54.1",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect(),
        status: Ok(status),
        head_on_main,
        expected_head: None,
    }
}

fn not_reachable_from(main: &str) -> MainAncestry {
    MainAncestry::NotReachable {
        main: main.to_string(),
    }
}

/// Asserts that every violation carries the guardrail's citation, which names this ticket and the
/// parallel-work rules.
fn assert_every_violation_cites_upstream_rules(violations: &[String]) {
    let citation = upstream_checkout_citation();
    assert!(
        citation.contains(UPSTREAM_CHECKOUT_TICKET_PATH) && citation.contains(PARALLEL_WORK_PATH),
        "the citation must name the ticket and the parallel-work rules: {citation}"
    );
    assert!(!violations.is_empty(), "no violations to check");
    for violation in violations {
        assert!(
            violation.contains(&citation),
            "missing the shared citation `{citation}` in: {violation}"
        );
    }
}

/// The advice that ends every violation about a checkout that git can describe.
const UPSTREAM_CHECKOUT_ADVICE: &str = "Every build and test of this workspace compiles that \
     working tree, so their results verify no upstream commit: wait until it is clean `main` \
     again and re-run, or run against a pinned clone with `scripts/run-with-pinned-upstream.sh`, \
     and record the upstream branch and HEAD next to each result; never change the upstream \
     repository";

#[test]
fn bite_upstream_checkout_rejects_recorded_mid_wave_upstream_state() {
    // Upstream at 18:24 +0100 on 2026-11-10, recorded with `git status --porcelain=v2 --branch
    // -z --untracked-files=all`: `main` at 1d2b70d with 11 changed paths, 9 of them build inputs.
    let records = [
        (
            ".M",
            "2542e06f3a81e03cb083cc2205ad25b82d8a8e28",
            "CODING_STANDARDS.md",
        ),
        (
            "M.",
            "af12ac5b215580af5e3de8647b81c81af0b206e4",
            "crates/rs-matter-controller/src/btp.rs",
        ),
        (
            "M.",
            "d68c866831310128f155a19722b8468adba81172",
            "crates/rs-matter-controller/src/discovery.rs",
        ),
        (
            "M.",
            "43a0991bde4a3abd663820ce4341a8a7b01370e3",
            "crates/rs-matter-controller/src/ota.rs",
        ),
        (
            "M.",
            "a17b7792f6ad688473439951a003f716fe8e8cff",
            "crates/rs-matter-controller/src/subscription.rs",
        ),
        (
            "M.",
            "1dd4233c801ec08040a32d0aab39da08169e4383",
            "crates/rs-matter-controller/src/virtual_net.rs",
        ),
        (
            "M.",
            "3b05a665aee33b7d3cb5432c66bc30ca1e4306ab",
            "crates/rs-matter-controller/tests/actor_discovery_and_btp.rs",
        ),
        (
            "M.",
            "29a2215fd7dff990fcc503f26296229348dc8fcb",
            "crates/rs-matter-controller/tests/ota_and_admin.rs",
        ),
        (
            ".M",
            "24cb380e7cd121ba9f2de2f622c02ef22e4f5b84",
            "crates/rs-matter-controller/tests/repo_guardrails.rs",
        ),
        (
            "M.",
            "7d48442566c9f3542a550f5552a36d0b3dd0df45",
            "crates/rs-matter-controller/tests/subscription_and_clusters.rs",
        ),
        (
            ".M",
            "3890476435d8b0a38469e1c28895f3aff2b05685",
            "docs/adr/0004-dual-cluster-client-ota-bdx-and-fabric-topology.md",
        ),
    ]
    .map(|(xy, head_blob, path)| ordinary_record(xy, head_blob, SYNTHETIC_BLOB, path));
    let checkout = synthetic_upstream_checkout(
        synthetic_porcelain_status(UPSTREAM_MAIN_1D2B70D, "main", &records),
        MainAncestry::Reachable,
    );

    let violations = check_upstream_checkout_clean_main(&checkout);

    assert_eq!(
        violations,
        vec![format!(
            "the upstream checkout `/home/gp/Projects/matter-rs` that `cargo metadata` resolves \
             for `rs-matter-controller` is not the clean upstream `main` commit this run must \
             build: 9 build inputs of this workspace have uncommitted changes. Branch: `main`. \
             HEAD: `1d2b70df26e746bf07daf3c460e16917f8fd5566`. Dirty build inputs \
             (`crates/rs-matter-controller/`, every `Cargo.toml` and `Cargo.lock`): \
             `crates/rs-matter-controller/src/btp.rs` (staged modified), \
             `crates/rs-matter-controller/src/discovery.rs` (staged modified), \
             `crates/rs-matter-controller/src/ota.rs` (staged modified), \
             `crates/rs-matter-controller/src/subscription.rs` (staged modified), \
             `crates/rs-matter-controller/src/virtual_net.rs` (staged modified), \
             `crates/rs-matter-controller/tests/actor_discovery_and_btp.rs` (staged modified), \
             `crates/rs-matter-controller/tests/ota_and_admin.rs` (staged modified), \
             `crates/rs-matter-controller/tests/repo_guardrails.rs` (unstaged modified), \
             `crates/rs-matter-controller/tests/subscription_and_clusters.rs` (staged \
             modified); 2 more changed paths lie outside them. {UPSTREAM_CHECKOUT_ADVICE} ({})",
            upstream_checkout_citation()
        )]
    );
    assert_every_violation_cites_upstream_rules(&violations);
}

#[test]
fn bite_upstream_checkout_rejects_every_kind_of_change_to_build_inputs() {
    let records = [
        changed_record("M.", "crates/rs-matter-controller/src/lib.rs"),
        changed_record(".D", "crates/rs-matter-controller/src/btp.rs"),
        changed_record("AM", "crates/rs-matter-controller/src/new module.rs"),
        changed_record(".T", "crates/rs-matter-controller/src/ota.rs"),
        format!(
            "2 R. N... 100644 100644 100644 {SYNTHETIC_BLOB} {SYNTHETIC_BLOB} R100 \
             crates/rs-matter-legacy/src/lib.rs\0crates/rs-matter-controller/src/legacy.rs"
        ),
        format!(
            "u UU N... 100644 100644 100644 100644 {SYNTHETIC_BLOB} {SYNTHETIC_BLOB} \
             {SYNTHETIC_BLOB} crates/rs-matter-controller/src/discovery.rs"
        ),
        "? crates/rs-matter-controller/build.rs".to_string(),
        changed_record(".M", "Cargo.toml"),
        changed_record("M.", "Cargo.lock"),
        "? tools/codegen/Cargo.toml".to_string(),
        // Outside the build inputs: no build of this workspace reads them.
        changed_record(".M", "CODING_STANDARDS.md"),
        "? .scratch/wiki/new-page.md".to_string(),
        changed_record(".M", "crates/rs-matter-controller-extra/src/lib.rs"),
        format!(
            "2 R. N... 100644 100644 100644 {SYNTHETIC_BLOB} {SYNTHETIC_BLOB} R100 \
             docs/new.md\0docs/old.md"
        ),
        "! crates/rs-matter-controller/target/".to_string(),
    ];
    let checkout = synthetic_upstream_checkout(
        synthetic_porcelain_status(UPSTREAM_MAIN_D7D3AE3, "main", &records),
        MainAncestry::Reachable,
    );

    let violations = check_upstream_checkout_clean_main(&checkout);

    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites_upstream_rules(&violations);
    assert_violation(
        &violations,
        "is not the clean upstream `main` commit this run must build: 10 build inputs of this \
         workspace have uncommitted changes. Branch: `main`. HEAD: \
         `d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1`. Dirty build inputs \
         (`crates/rs-matter-controller/`, every `Cargo.toml` and `Cargo.lock`): ",
        &[
            "`crates/rs-matter-controller/src/lib.rs` (staged modified), ",
            "`crates/rs-matter-controller/src/btp.rs` (unstaged deleted), ",
            "`crates/rs-matter-controller/src/new module.rs` (staged added, unstaged modified), ",
            "`crates/rs-matter-controller/src/ota.rs` (unstaged type changed), ",
            "`crates/rs-matter-legacy/src/lib.rs` (staged renamed from \
             `crates/rs-matter-controller/src/legacy.rs`), ",
            "`crates/rs-matter-controller/src/discovery.rs` (unmerged (`UU`)), ",
            "`crates/rs-matter-controller/build.rs` (untracked), ",
            "`Cargo.toml` (unstaged modified), ",
            "`Cargo.lock` (staged modified), ",
            "`tools/codegen/Cargo.toml` (untracked); 4 more changed paths lie outside them. ",
            UPSTREAM_CHECKOUT_ADVICE,
        ],
    );
    for outside in [
        "CODING_STANDARDS.md",
        ".scratch/wiki/new-page.md",
        "rs-matter-controller-extra",
        "docs/new.md",
        "target/",
        "matter-rs-server/crates",
        "tokio",
    ] {
        assert!(
            !violations[0].contains(outside),
            "`{outside}` is no build input: {}",
            violations[0]
        );
    }
}

#[test]
fn bite_upstream_checkout_rejects_head_off_main_or_not_the_expected_commit() {
    // 18:11 +0100 on 2026-11-10: upstream on its octopus merge of three fix branches.
    let integration = synthetic_upstream_checkout(
        synthetic_porcelain_status(
            UPSTREAM_WAVE2_INTEGRATION_04793CC,
            "cos/2026-11-10-wave2-integration",
            &[],
        ),
        not_reachable_from(UPSTREAM_MAIN_D7D3AE3),
    );
    let violations = check_upstream_checkout_clean_main(&integration);
    assert_eq!(
        violations,
        vec![format!(
            "the upstream checkout `/home/gp/Projects/matter-rs` that `cargo metadata` resolves \
             for `rs-matter-controller` is not the clean upstream `main` commit this run must \
             build: HEAD is not reachable from upstream `main` \
             (`d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1`). Branch: \
             `cos/2026-11-10-wave2-integration`. HEAD: \
             `04793cc9c62e09881e50a50e9ccacc9881fa4b54`. Dirty build inputs \
             (`crates/rs-matter-controller/`, every `Cargo.toml` and `Cargo.lock`): none. \
             {UPSTREAM_CHECKOUT_ADVICE} ({})",
            upstream_checkout_citation()
        )]
    );

    // A detached work-in-progress commit with an uncommitted edit on top.
    let detached = synthetic_upstream_checkout(
        synthetic_porcelain_status(
            UPSTREAM_WAVE2_WIP_CEA22F2,
            "(detached)",
            &[
                changed_record(".M", "crates/rs-matter-controller/src/ota.rs"),
                changed_record(".M", ".scratch/notes.md"),
            ],
        ),
        not_reachable_from(UPSTREAM_MAIN_D7D3AE3),
    );
    let violations = check_upstream_checkout_clean_main(&detached);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites_upstream_rules(&violations);
    assert_violation(
        &violations,
        "is not the clean upstream `main` commit this run must build: HEAD is not reachable \
         from upstream `main` (`d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1`); 1 build input of \
         this workspace has \
         uncommitted changes. Branch: none (detached HEAD). HEAD: \
         `cea22f22cc5656bcc343af1a8eb6a6414b3cfd1d`. Dirty build inputs \
         (`crates/rs-matter-controller/`, every `Cargo.toml` and `Cargo.lock`): \
         `crates/rs-matter-controller/src/ota.rs` (unstaged modified); 1 more changed path lies \
         outside them. ",
        &[UPSTREAM_CHECKOUT_ADVICE],
    );

    // Git cannot tell, and a checkout without any commit: both fail closed.
    let no_main = synthetic_upstream_checkout(
        synthetic_porcelain_status(UPSTREAM_MAIN_D7D3AE3, "trunk", &[]),
        MainAncestry::Unknown(
            "the checkout has no branch `main`: `git rev-parse --verify --quiet \
             refs/heads/main^{commit}` exited with status 1: "
                .to_string(),
        ),
    );
    let violations = check_upstream_checkout_clean_main(&no_main);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites_upstream_rules(&violations);
    assert_violation(
        &violations,
        "is not the clean upstream `main` commit this run must build: cannot tell whether HEAD \
         is reachable from upstream `main` (the checkout has no branch `main`: ",
        &["Branch: `trunk`. HEAD: `d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1`."],
    );
    let initial = synthetic_upstream_checkout(
        synthetic_porcelain_status("(initial)", "main", &[]),
        MainAncestry::Unknown("the checkout reports no HEAD commit".to_string()),
    );
    let violations = check_upstream_checkout_clean_main(&initial);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_violation(
        &violations,
        "is not the clean upstream `main` commit this run must build: it has no commit. Branch: \
         `main`. HEAD: none.",
        &[],
    );

    // 18:47 +0100: clean `main` again, but at da137b7, not at the d7d3ae3 that a brief names.
    let mut moved_on = synthetic_upstream_checkout(
        synthetic_porcelain_status(UPSTREAM_MAIN_DA137B7, "main", &[]),
        MainAncestry::Reachable,
    );
    moved_on.expected_head = Some("d7d3ae3".to_string());
    let violations = check_upstream_checkout_clean_main(&moved_on);
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert_every_violation_cites_upstream_rules(&violations);
    assert_violation(
        &violations,
        "is not the clean upstream `main` commit this run must build: HEAD is not the upstream \
         commit `d7d3ae3` that `MATTER_RS_UPSTREAM_COMMIT` names. Branch: `main`. HEAD: \
         `da137b7b0f3c862a40c821e631857c658a2290a1`. Dirty build inputs \
         (`crates/rs-matter-controller/`, every `Cargo.toml` and `Cargo.lock`): none. ",
        &[],
    );
    for not_a_hash in ["main", "d7d3ae", "d7d3ae3-dirty", "g7d3ae3"] {
        moved_on.expected_head = Some(not_a_hash.to_string());
        let violations = check_upstream_checkout_clean_main(&moved_on);
        assert_eq!(violations.len(), 1, "{not_a_hash}: {violations:#?}");
        assert_violation(
            &violations,
            &format!(
                "is not the clean upstream `main` commit this run must build: \
                 `MATTER_RS_UPSTREAM_COMMIT` is `{not_a_hash}`, not a commit hash of 7 to 40 \
                 hex digits. "
            ),
            &[],
        );
    }
}

#[test]
fn bite_upstream_checkout_fails_closed_without_a_readable_git_checkout_of_upstream() {
    let clean_main = || {
        synthetic_upstream_checkout(
            synthetic_porcelain_status(UPSTREAM_MAIN_D7D3AE3, "main", &[]),
            MainAncestry::Reachable,
        )
    };
    let fail_closed = "so nothing shows which upstream commit this workspace builds; build \
                       `rs-matter-controller` from a clean git checkout of upstream `main` (a \
                       clone, never a plain copy), or run against a pinned clone with \
                       `scripts/run-with-pinned-upstream.sh`";

    let mut not_a_checkout = clean_main();
    not_a_checkout.toplevel = Err("`git rev-parse --show-toplevel` in \
                                   `/home/gp/Projects/matter-rs/crates/rs-matter-controller` \
                                   exited with status 128: fatal: not a git repository (or any \
                                   of the parent directories): .git"
        .to_string());
    let violations = check_upstream_checkout_clean_main(&not_a_checkout);
    assert_eq!(
        violations,
        vec![format!(
            "the upstream `rs-matter-controller` package directory \
             `/home/gp/Projects/matter-rs/crates/rs-matter-controller` that `cargo metadata` \
             resolves is not inside a git checkout (`git rev-parse --show-toplevel`: `git \
             rev-parse --show-toplevel` in \
             `/home/gp/Projects/matter-rs/crates/rs-matter-controller` exited with status 128: \
             fatal: not a git repository (or any of the parent directories): .git), {fail_closed} \
             ({})",
            upstream_checkout_citation()
        )]
    );

    // A plain copy of upstream in this repository's ignored `target/`: git finds this
    // repository, which is clean `main`, but does not track the copy.
    let mut plain_copy = clean_main();
    plain_copy.controller_dir = PathBuf::from(
        "/home/gp/Projects/matter-rs-server/target/pin/matter-rs/crates/rs-matter-controller",
    );
    plain_copy.toplevel = Ok(PathBuf::from("/home/gp/Projects/matter-rs-server"));
    plain_copy.controller_manifest_tracked = Ok(false);
    let mut untold = clean_main();
    untold.controller_manifest_tracked = Err("exited with Some(129): usage".to_string());
    let mut outside = clean_main();
    outside.toplevel = Ok(PathBuf::from("/srv/matter-rs"));
    let mut status_failed = clean_main();
    status_failed.status = Err("`git status` exited with status 128: fatal: bad object".into());
    for (checkout, selector) in [
        (
            plain_copy,
            "the git checkout `/home/gp/Projects/matter-rs-server` around \
             `/home/gp/Projects/matter-rs-server/target/pin/matter-rs/crates/rs-matter-controller` \
             does not track its `Cargo.toml`, so that directory is no upstream checkout",
        ),
        (
            untold,
            "cannot tell whether the git checkout `/home/gp/Projects/matter-rs` tracks \
             `/home/gp/Projects/matter-rs/crates/rs-matter-controller/Cargo.toml` (`git ls-files \
             --error-unmatch`: exited with Some(129): usage)",
        ),
        (
            outside,
            "`/home/gp/Projects/matter-rs/crates/rs-matter-controller` lies outside the git \
             checkout `/srv/matter-rs` that git reports for it",
        ),
        (
            status_failed,
            "cannot read the state of the upstream checkout `/home/gp/Projects/matter-rs` (`git \
             status --porcelain=v2 --branch -z --untracked-files=all`: `git status` exited with \
             status 128: fatal: bad object)",
        ),
    ] {
        let violations = check_upstream_checkout_clean_main(&checkout);
        assert_eq!(violations.len(), 1, "{violations:#?}");
        assert_every_violation_cites_upstream_rules(&violations);
        assert_violation(&violations, selector, &[fail_closed]);
    }

    // Output that is not porcelain v2 with `--branch` never passes as a clean tree.
    let headers = format!("# branch.oid {UPSTREAM_MAIN_D7D3AE3}\0# branch.head main\0");
    for (output, error) in [
        (
            String::new(),
            "the output lacks the `# branch.oid` or `# branch.head` header of `--branch`"
                .to_string(),
        ),
        (
            " M crates/rs-matter-controller/src/ota.rs\0".to_string(),
            "unrecognized `git status --porcelain=v2` record ` M \
             crates/rs-matter-controller/src/ota.rs`"
                .to_string(),
        ),
        (
            format!("{headers}1 M. N... 100644\0"),
            "unrecognized `git status --porcelain=v2` record `1 M. N... 100644`".to_string(),
        ),
        (
            format!("{headers}{} \0", changed_record(".M", "").trim_end()),
            format!(
                "unrecognized `git status --porcelain=v2` record `{} `",
                changed_record(".M", "").trim_end()
            ),
        ),
        (
            format!("{headers}? \0"),
            "unrecognized `git status --porcelain=v2` record `? `".to_string(),
        ),
        (
            format!(
                "{headers}2 R. N... 100644 100644 100644 {SYNTHETIC_BLOB} {SYNTHETIC_BLOB} R100 \
                 crates/rs-matter-controller/src/new.rs\0"
            ),
            "lacks its original path".to_string(),
        ),
    ] {
        let mut checkout = clean_main();
        checkout.status = Ok(output.clone());
        let violations = check_upstream_checkout_clean_main(&checkout);
        assert_eq!(violations.len(), 1, "{output:?}: {violations:#?}");
        assert_every_violation_cites_upstream_rules(&violations);
        assert_violation(
            &violations,
            "cannot read the state of the upstream checkout `/home/gp/Projects/matter-rs`",
            &[&error, fail_closed],
        );
    }

    // `cargo metadata` must resolve exactly one upstream package.
    let server = synthetic_package(
        "matter-rs-server",
        "0.1.0",
        "/work/crates/matter-rs-server",
        json!([]),
    );
    let upstream = |dir: &str| synthetic_package(UPSTREAM_PACKAGE, "0.1.0", dir, json!([]));
    let without_upstream =
        synthetic_metadata(std::slice::from_ref(&server), &["matter-rs-server"], &[]);
    let missing = upstream_controller_dir(&without_upstream).expect_err("no upstream package");
    assert!(
        missing.contains("`cargo metadata` lists no package of that name")
            && missing.contains(&upstream_checkout_citation()),
        "{missing}"
    );
    let mut ambiguous = synthetic_metadata(
        &[
            server.clone(),
            upstream("/upstream-a/crates/rs-matter-controller"),
        ],
        &["matter-rs-server"],
        &[],
    );
    ambiguous["packages"]
        .as_array_mut()
        .expect("packages")
        .push(upstream("/upstream-b/crates/rs-matter-controller"));
    let several = upstream_controller_dir(&ambiguous).expect_err("two upstream packages");
    assert!(
        several.contains(
            "lists 2 packages of that name (`/upstream-a/crates/rs-matter-controller/Cargo.toml`, \
             `/upstream-b/crates/rs-matter-controller/Cargo.toml`), so the upstream checkout is \
             ambiguous"
        ) && several.contains(&upstream_checkout_citation()),
        "{several}"
    );
    let resolved = synthetic_metadata(
        &[
            server,
            upstream("/projects/matter-rs/crates/rs-matter-controller"),
        ],
        &["matter-rs-server"],
        &[],
    );
    assert_eq!(
        upstream_controller_dir(&resolved),
        Ok(PathBuf::from(
            "/projects/matter-rs/crates/rs-matter-controller"
        ))
    );
}

#[test]
fn bite_upstream_checkout_accepts_clean_main_and_changes_outside_build_inputs() {
    let output = synthetic_porcelain_status(
        UPSTREAM_MAIN_D7D3AE3,
        "main",
        &[
            changed_record("MM", "crates/rs-matter-controller/src/a b.rs"),
            format!(
                "2 R. N... 100644 100644 100644 {SYNTHETIC_BLOB} {SYNTHETIC_BLOB} R100 \
                 docs/new name.md\0docs/old name.md"
            ),
            format!(
                "u AA N... 000000 100644 100644 100644 {SYNTHETIC_BLOB} {SYNTHETIC_BLOB} \
                 {SYNTHETIC_BLOB} Cargo.lock"
            ),
            "? .scratch/a b.md".to_string(),
            "! target/".to_string(),
        ],
    );
    assert_eq!(
        parse_porcelain_v2_status(&output),
        Ok(GitStatus {
            head: Some(UPSTREAM_MAIN_D7D3AE3.to_string()),
            branch: Some("main".to_string()),
            entries: vec![
                GitStatusEntry {
                    path: "crates/rs-matter-controller/src/a b.rs".to_string(),
                    original_path: None,
                    change: "staged modified, unstaged modified".to_string(),
                },
                GitStatusEntry {
                    path: "docs/new name.md".to_string(),
                    original_path: Some("docs/old name.md".to_string()),
                    change: "staged renamed from `docs/old name.md`".to_string(),
                },
                GitStatusEntry {
                    path: "Cargo.lock".to_string(),
                    original_path: None,
                    change: "unmerged (`AA`)".to_string(),
                },
                GitStatusEntry {
                    path: ".scratch/a b.md".to_string(),
                    original_path: None,
                    change: "untracked".to_string(),
                },
            ],
        })
    );
    assert_eq!(
        parse_porcelain_v2_status("# branch.oid (initial)\0# branch.head (detached)\0"),
        Ok(GitStatus {
            head: None,
            branch: None,
            entries: Vec::new(),
        })
    );

    // Whole path components: the sibling `matter-rs-server` is not inside `matter-rs`.
    let checkout = synthetic_upstream_checkout(String::new(), MainAncestry::Reachable);
    assert_eq!(
        relative_package_dirs(
            Path::new("/home/gp/Projects/matter-rs"),
            &checkout.package_dirs
        ),
        vec!["crates/rs-matter-controller/".to_string()]
    );
    assert_eq!(
        relative_package_dirs(Path::new("/r"), &[PathBuf::from("/r")]),
        vec![String::new()]
    );
    assert!(is_upstream_build_input("README.md", &[String::new()]));

    // Clean `main` with changes outside the build inputs, as upstream was at 18:24 apart from
    // its staged sources; the pinned clone, detached at d7d3ae3 with its own `main` at
    // 1d2b70d; and a fast-forwarded feature branch.
    let mut accepted = vec![
        synthetic_upstream_checkout(
            synthetic_porcelain_status(
                UPSTREAM_MAIN_1D2B70D,
                "main",
                &[
                    changed_record(".M", "CODING_STANDARDS.md"),
                    changed_record(
                        ".M",
                        "docs/adr/0004-dual-cluster-client-ota-bdx-and-fabric-topology.md",
                    ),
                    "? .scratch/wiki/new-page.md".to_string(),
                    "! crates/rs-matter-controller/target/".to_string(),
                ],
            ),
            MainAncestry::Reachable,
        ),
        synthetic_upstream_checkout(
            synthetic_porcelain_status(UPSTREAM_MAIN_D7D3AE3, "(detached)", &[]),
            MainAncestry::Reachable,
        ),
        synthetic_upstream_checkout(
            synthetic_porcelain_status(UPSTREAM_MAIN_D7D3AE3, "(detached)", &[]),
            MainAncestry::Reachable,
        ),
        synthetic_upstream_checkout(
            synthetic_porcelain_status(UPSTREAM_MAIN_1D2B70D, "cos/2026-11-10-cluster-spec", &[]),
            MainAncestry::Reachable,
        ),
    ];
    accepted[1].expected_head = Some("d7d3ae3".to_string());
    accepted[2].expected_head = Some(UPSTREAM_MAIN_D7D3AE3.to_ascii_uppercase());
    for checkout in &accepted {
        assert_eq!(
            check_upstream_checkout_clean_main(checkout),
            Vec::<String>::new(),
            "{checkout:#?}"
        );
    }
}
