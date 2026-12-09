//! PyYAML block-style compatible YAML emitter.

use std::sync::OnceLock;

use regex::Regex;
use yaml_rust2::Yaml;

use super::concept::scalar_repr;

/// Emit a Yaml value in PyYAML `safe_dump(sort_keys=False)` block style.
pub fn emit_yaml(value: &Yaml) -> String {
    let mut out = String::new();
    emit_node(value, 0, &mut out);
    out.strip_suffix('\n').unwrap_or(&out).to_string()
}

fn emit_block_scalar(s: &str, indent: usize, out: &mut String) {
    let chomp = if !s.ends_with('\n') {
        "-"
    } else if s.ends_with("\n\n") || s == "\n" {
        "+"
    } else {
        ""
    };
    let body = s.strip_suffix('\n').unwrap_or(s);
    let needs_indent = body
        .split('\n')
        .find(|l| !l.is_empty())
        .is_some_and(|l| l.starts_with(' '));
    let ind_str = if needs_indent { "2" } else { "" };
    out.push_str(&format!("|{ind_str}{chomp}\n"));
    let pad = " ".repeat(indent + 2);
    for line in body.split('\n') {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&pad);
            out.push_str(line);
            out.push('\n');
        }
    }
}

fn use_block_scalar(s: &str) -> bool {
    s.contains('\n') && !s.contains('\r')
}

fn emit_node(value: &Yaml, indent: usize, out: &mut String) {
    match value {
        Yaml::Hash(h) => {
            if h.is_empty() {
                out.push_str("{}\n");
                return;
            }
            for (k, v) in h {
                let key = emit_inline_scalar(k);
                match v {
                    Yaml::Hash(inner) if !inner.is_empty() => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}:\n"));
                        emit_node(v, indent + 2, out);
                    }
                    Yaml::Array(items)
                        if !items.is_empty()
                            && items
                                .iter()
                                .all(|i| !matches!(i, Yaml::Hash(_) | Yaml::Array(_))) =>
                    {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}:\n"));
                        for item in items {
                            out.push_str(&" ".repeat(indent));
                            if let Yaml::String(s) = item
                                && use_block_scalar(s)
                            {
                                out.push_str("- ");
                                emit_block_scalar(s, indent, out);
                            } else {
                                out.push_str(&format!("- {}\n", emit_inline_scalar(item)));
                            }
                        }
                    }
                    Yaml::Array(items) if !items.is_empty() => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}:\n"));
                        emit_node(v, indent, out);
                    }
                    Yaml::String(s) if use_block_scalar(s) => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}: "));
                        emit_block_scalar(s, indent, out);
                    }
                    other => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("{key}: {}\n", emit_inline_scalar(other)));
                    }
                }
            }
        }
        Yaml::Array(items) => {
            if items.is_empty() {
                out.push_str("[]\n");
                return;
            }
            for item in items {
                match item {
                    Yaml::Hash(h) if !h.is_empty() => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str("- ");
                        let mut inner = String::new();
                        emit_node(item, indent + 2, &mut inner);
                        out.push_str(inner.trim_start());
                    }
                    Yaml::Hash(_) => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str("- {}\n");
                    }
                    Yaml::String(s) if use_block_scalar(s) => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str("- ");
                        emit_block_scalar(s, indent, out);
                    }
                    other => {
                        out.push_str(&" ".repeat(indent));
                        out.push_str(&format!("- {}\n", emit_inline_scalar(other)));
                    }
                }
            }
        }
        other => {
            out.push_str(&emit_inline_scalar(other));
            out.push('\n');
        }
    }
}

fn emit_inline_scalar(v: &Yaml) -> String {
    match v {
        Yaml::String(s) => quote_yaml(s),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(s) => {
            // Keep the value a float on re-parse ("1" would read back as int).
            if s.contains('.') || s.contains(['e', 'E']) {
                s.clone()
            } else {
                format!("{s}.0")
            }
        }
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Null => "null".into(),
        Yaml::Hash(h) if h.is_empty() => "{}".into(),
        Yaml::Array(a) if a.is_empty() => "[]".into(),
        other => scalar_repr(other),
    }
}

fn quote_yaml(s: &str) -> String {
    if plain_safe(s) {
        s.to_string()
    } else if s.contains('\r') || s.contains('\n') {
        let escaped = s
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t");
        format!("\"{escaped}\"")
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

fn plain_safe(s: &str) -> bool {
    static NUMERIC: OnceLock<Regex> = OnceLock::new();
    static TS: OnceLock<Regex> = OnceLock::new();
    if s.is_empty()
        || s.starts_with(' ')
        || s.ends_with(' ')
        || s.contains(": ")
        || s.contains(" #")
        || s.contains('\n')
        || s.contains('\r')
        || s.contains('\t')
        || s.ends_with(':')
    {
        return false;
    }
    if NUMERIC
        .get_or_init(|| {
            Regex::new(r"^[-+]?((\d+\.?\d*|\.\d+)([eE][-+]?\d+)?|0[xXoObB][0-9a-fA-F_]+)$")
                .expect("num regex")
        })
        .is_match(s)
    {
        return false;
    }
    if matches!(
        s.to_ascii_lowercase().as_str(),
        "null"
            | "~"
            | "true"
            | "false"
            | "yes"
            | "no"
            | "on"
            | "off"
            | ".inf"
            | "+.inf"
            | "-.inf"
            | ".nan"
    ) {
        return false;
    }
    if TS
        .get_or_init(|| Regex::new(r"^\d{4}-\d{2}-\d{2}([T ].*)?$").expect("ts regex"))
        .is_match(s)
    {
        return false;
    }
    !s.starts_with([
        '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@',
        '`',
    ])
}
