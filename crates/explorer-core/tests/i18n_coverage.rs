// SPDX-License-Identifier: GPL-3.0-or-later
//! Guards the bilingual UI: every user-visible English literal in the UI
//! crates must have a Spanish partner, or be listed in [`INTERNAL`].
//!
//! The check is a line scanner, not a parser (no new crates). A literal
//! counts as English UI text when it starts with a capital letter, has a
//! space and lowercase letters, and is not obviously code, a path or a log
//! line. It passes when it is part of a bilingual pair (a translation call
//! on the line, or a second literal on the same or an adjacent line, which
//! is how the pairs in `setup` and `supervisor` are written). An English
//! literal with no partner fails the test.
//! Test modules (everything after `#[cfg(test)]`) are skipped.

use std::fs;
use std::path::{Path, PathBuf};

/// Crates whose `src/` holds user-facing text. `explorer-core` is included
/// because it renders strings (menus, search sections, tooltips).
const UI_CRATES: &[&str] = &[
    "explorer-core",
    "explorer-taskbar",
    "explorer-launcher",
    "explorer-desktop",
    "explorer-supervisor",
    "explorer-setup",
    "explorer-win",
];

/// Literals that look like UI text but are internal: window classes and
/// titles, registry value names, shell identifiers, product names.
const INTERNAL: &[&str] = &[
    "Program Manager",
    "Segoe UI Variable Text",
    "Segoe Fluent Icons",
    "Segoe MDL2 Assets",
    // Raw Win32 failure and tracing text: logged or returned as internal
    // errors, never shown to the user (see the brief's exclusions).
    "ShellExecuteW({file}) failed with code {}",
    "GetDC(screen) failed",
    "GetDIBits copied {lines} of {h} lines",
    "GlobalLock failed",
    "RegisterClassExW returned 0 (already registered?)",
    "ShellAppRuntime.exe did not take the shell window in time; continuing",
];

/// Substrings that mark a literal as internal or not UI text at all.
const SKIP_SUBSTRINGS: &[&str] = &[
    "explorer.rs",
    "explorer-rs",
    "Microsoft",
    "Windows",
    "Settings\\",
    "\\",
    "::",
    "http",
];

fn crates_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Every `"..."` literal on `line` with its byte range start.
fn literals(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else { break };
        out.push(&after[..end]);
        rest = &after[end + 1..];
    }
    out
}

/// English UI text candidate: capital first letter, several words, lowercase
/// letters. Single words are not checked: identifiers and registry names
/// look the same, so they are reviewed by hand (see docs/START-MENU.md).
fn looks_english(s: &str) -> bool {
    let mut chars = s.chars();
    let first_upper = chars.next().is_some_and(|c| c.is_ascii_uppercase());
    first_upper
        && s.contains(' ')
        && s.chars().any(|c| c.is_ascii_lowercase())
        && s.chars().all(|c| c.is_ascii() || c.is_alphabetic())
        && !SKIP_SUBSTRINGS.iter().any(|k| s.contains(k))
        && !INTERNAL.contains(&s)
}

/// Markers of a translation: the helper calls and the language branches
/// (`if es { "…" } else { "…" }`, `Lang::Es`).
const TR_CALLS: &[&str] = &[
    "tr(",
    "trf(",
    "s(",
    "t(",
    "self.s(",
    "if es",
    "Lang::",
    "match lang",
];

fn is_code_noise(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//")
        || t.starts_with("#[")
        || t.starts_with("///")
        || t.starts_with("//!")
        || [
            "assert",
            "tracing::",
            "info!(",
            "warn!(",
            "error!(",
            "debug!(",
            "trace!(",
        ]
        .iter()
        .any(|k| t.contains(k))
}

/// Returns `file:line: literal` for each English literal without a partner.
///
/// A literal is paired when its line holds a translation call, another
/// literal, or when the line directly before or after holds a literal: the
/// bilingual pairs are written as `"English",` then `"Spanish",` on the
/// next line, and both halves of a pair pass.
fn scan_file(path: &Path) -> Vec<String> {
    let Ok(src) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let lines: Vec<&str> = src
        .lines()
        .take_while(|l| !l.contains("#[cfg(test)]"))
        .collect();
    let has_lit = |idx: usize| lines.get(idx).is_some_and(|l| !literals(l).is_empty());
    for (i, line) in lines.iter().enumerate() {
        if is_code_noise(line) {
            continue;
        }
        let lits = literals(line);
        let paired = TR_CALLS.iter().any(|c| line.contains(c))
            || lits.len() >= 2
            || (1..=5)
                .any(|back| i >= back && TR_CALLS.iter().any(|c| lines[i - back].contains(c)))
            || (i > 0 && has_lit(i - 1))
            || has_lit(i + 1);
        if paired {
            continue;
        }
        for lit in lits {
            if looks_english(lit) {
                out.push(format!("{}:{}: {lit}", path.display(), i + 1));
            }
        }
    }
    out
}

#[test]
fn every_english_ui_literal_has_a_spanish_partner() {
    let root = crates_root();
    let mut missing = Vec::new();
    for c in UI_CRATES {
        let mut files = Vec::new();
        rust_files(&root.join(c).join("src"), &mut files);
        files.sort();
        for f in files {
            missing.extend(scan_file(&f));
        }
    }
    assert!(
        missing.is_empty(),
        "untranslated user-visible literals (add a Spanish partner, use tr(), or list in INTERNAL):\n{}",
        missing.join("\n")
    );
}
