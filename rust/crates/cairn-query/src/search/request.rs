//! Search request: CLI or MCP arguments validated into one `SearchRequest`.

use serde_json::Value;

use super::{Layer, SearchError};
use crate::tools_km::{TIERS, parse_iso_ts};

pub const DEFAULT_LIMIT: usize = 20;
pub const MAX_LIMIT: usize = 1000;
pub const DEFAULT_THRESHOLD: f64 = 0.3;

/// How each layer is ranked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Hybrid,
    Semantic,
    Keyword,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::Hybrid, Mode::Semantic, Mode::Keyword];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Hybrid => "hybrid",
            Mode::Semantic => "semantic",
            Mode::Keyword => "keyword",
        }
    }

    pub fn parse(value: &str) -> Option<Mode> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == value)
    }

    pub fn uses_keyword(self) -> bool {
        self != Mode::Semantic
    }

    pub fn uses_vectors(self) -> bool {
        self != Mode::Keyword
    }
}

/// Which layers a search covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Code,
    Docs,
    Memory,
    All,
}

impl Scope {
    const ALL: [Scope; 4] = [Scope::Code, Scope::Docs, Scope::Memory, Scope::All];

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Code => "code",
            Scope::Docs => "docs",
            Scope::Memory => "memory",
            Scope::All => "all",
        }
    }

    pub fn parse(value: &str) -> Option<Scope> {
        Self::ALL.into_iter().find(|scope| scope.as_str() == value)
    }

    pub fn includes(self, layer: Layer) -> bool {
        match self {
            Scope::All => true,
            Scope::Code => layer == Layer::Code,
            Scope::Docs => layer == Layer::Docs,
            Scope::Memory => layer == Layer::Memory,
        }
    }
}

/// The surface a request came from; it decides how flags are spelled in messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    #[default]
    Cli,
    Mcp,
}

impl Surface {
    /// `param` is the MCP parameter name (`all_stores`); the CLI spells it `--all-stores`.
    pub fn flag(self, param: &str) -> String {
        match self {
            Surface::Cli => format!("--{}", param.replace('_', "-")),
            Surface::Mcp => param.to_string(),
        }
    }

    /// A flag with its value: `--scope code` on the CLI, `scope=code` over MCP.
    pub fn flag_value(self, param: &str, value: &str) -> String {
        match self {
            Surface::Cli => format!("{} {value}", self.flag(param)),
            Surface::Mcp => format!("{param}={value}"),
        }
    }
}

/// Unvalidated search arguments as a surface received them.
#[derive(Debug, Clone, Default)]
pub struct RawRequest {
    pub surface: Surface,
    pub query: String,
    pub mode: Option<String>,
    pub scope: Option<String>,
    pub all_stores: bool,
    pub limit: Option<i64>,
    pub threshold: Option<f64>,
    pub no_cache: bool,
    pub include_callers: bool,
    pub kind: Option<String>,
    pub tier: Option<String>,
    pub as_of: Option<String>,
    pub include_superseded: bool,
}

/// A validated search.
#[derive(Debug, Clone)]
pub struct SearchRequest {
    pub surface: Surface,
    pub query: String,
    pub mode: Mode,
    pub scope: Scope,
    pub all_stores: bool,
    pub limit: usize,
    pub threshold: f64,
    pub cache: bool,
    pub include_callers: bool,
    pub kind: Option<String>,
    pub tier: Option<String>,
    pub as_of: Option<String>,
    pub include_superseded: bool,
}

impl RawRequest {
    /// Check every value and flag combination; nothing is clamped or ignored.
    pub fn validate(self) -> Result<SearchRequest, SearchError> {
        let surface = self.surface;
        let usage = |message: String| Err(SearchError::Usage(message));
        if self.query.trim().is_empty() {
            return usage("query must not be empty".to_string());
        }
        let mode = match self.mode.as_deref() {
            None => Mode::Hybrid,
            Some(value) => match Mode::parse(value) {
                Some(mode) => mode,
                None => {
                    return usage(format!(
                        "{} must be one of hybrid, semantic, keyword, got {value}",
                        surface.flag("mode")
                    ));
                }
            },
        };
        let scope = match self.scope.as_deref() {
            None => Scope::All,
            Some(value) => match Scope::parse(value) {
                Some(scope) => scope,
                None => {
                    return usage(format!(
                        "{} must be one of code, docs, memory, all, got {value}",
                        surface.flag("scope")
                    ));
                }
            },
        };
        let limit = match self.limit {
            None => DEFAULT_LIMIT,
            Some(value) if (1..=MAX_LIMIT as i64).contains(&value) => value as usize,
            Some(value) => return usage(limit_message(surface, &value.to_string())),
        };
        let threshold = match self.threshold {
            None => DEFAULT_THRESHOLD,
            Some(value) if value.is_finite() && (0.0..=1.0).contains(&value) => value,
            Some(value) => return usage(threshold_message(surface, &value.to_string())),
        };
        if scope == Scope::Code && mode == Mode::Semantic {
            return usage(format!(
                "{} does not work with {}: code has no semantic search; use {} or {}",
                surface.flag_value("mode", "semantic"),
                surface.flag_value("scope", "code"),
                surface.flag_value("mode", "hybrid"),
                surface.flag_value("mode", "keyword")
            ));
        }
        let kind = non_empty(self.kind);
        let tier = non_empty(self.tier);
        let as_of = non_empty(self.as_of);

        if self.all_stores && scope != Scope::Code {
            return usage(format!(
                "{} searches code only; add {}",
                surface.flag("all_stores"),
                surface.flag_value("scope", "code")
            ));
        }
        let memory_only = [
            ("tier", tier.is_some()),
            ("as_of", as_of.is_some()),
            ("include_superseded", self.include_superseded),
        ];
        let code_only = [
            ("include_callers", self.include_callers),
            ("kind", kind.is_some()),
        ];
        for (flags, required) in [
            (&memory_only[..], Scope::Memory),
            (&code_only[..], Scope::Code),
        ] {
            if scope == required {
                continue;
            }
            if let Some((param, _)) = flags.iter().find(|(_, given)| *given) {
                return usage(format!(
                    "{} applies to {} only",
                    surface.flag(param),
                    surface.flag_value("scope", required.as_str())
                ));
            }
        }
        if let Some(value) = tier.as_deref()
            && !TIERS.contains(&value)
        {
            return usage(format!(
                "{} must be one of {}, got {value}",
                surface.flag("tier"),
                TIERS.join(", ")
            ));
        }
        if let Some(value) = as_of.as_deref()
            && !is_iso_date(value)
        {
            return usage(format!(
                "{} must be an ISO-8601 date, got {value}",
                surface.flag("as_of")
            ));
        }
        Ok(SearchRequest {
            surface,
            query: self.query,
            mode,
            scope,
            all_stores: self.all_stores,
            limit,
            threshold,
            cache: !self.no_cache,
            include_callers: self.include_callers,
            kind,
            tier,
            as_of,
            include_superseded: self.include_superseded,
        })
    }
}

impl SearchRequest {
    /// Parse and validate MCP `search` arguments strictly: a value of the wrong
    /// type or outside its range is an error naming the parameter.
    pub fn from_mcp(args: &Value) -> Result<SearchRequest, SearchError> {
        let surface = Surface::Mcp;
        let query = match present(args, "query") {
            None => return Err(SearchError::Usage("query is required".to_string())),
            Some(Value::String(query)) => query.clone(),
            Some(other) => {
                return Err(SearchError::Usage(format!(
                    "query must be a string, got {other}"
                )));
            }
        };
        let limit = match present(args, "limit") {
            None => None,
            Some(value) => match value.as_i64() {
                Some(limit) => Some(limit),
                None => {
                    return Err(SearchError::Usage(limit_message(surface, &shown(value))));
                }
            },
        };
        let threshold = match present(args, "threshold") {
            None => None,
            Some(value) => match value.as_f64() {
                Some(threshold) => Some(threshold),
                None => {
                    return Err(SearchError::Usage(threshold_message(
                        surface,
                        &shown(value),
                    )));
                }
            },
        };
        RawRequest {
            surface,
            query,
            mode: mcp_string(args, "mode")?,
            scope: mcp_string(args, "scope")?,
            all_stores: mcp_bool(args, "all_stores")?.unwrap_or(false),
            limit,
            threshold,
            no_cache: !mcp_bool(args, "cache")?.unwrap_or(true),
            include_callers: mcp_bool(args, "include_callers")?.unwrap_or(false),
            kind: mcp_string(args, "kind")?,
            tier: mcp_string(args, "tier")?,
            as_of: mcp_string(args, "as_of")?,
            include_superseded: mcp_bool(args, "include_superseded")?.unwrap_or(false),
        }
        .validate()
    }

    pub fn memory_filter(&self) -> crate::tools_km::MemoryFilter<'_> {
        crate::tools_km::MemoryFilter {
            tier: self.tier.as_deref(),
            include_superseded: self.include_superseded,
            as_of: self.as_of.as_deref(),
        }
    }
}

fn limit_message(surface: Surface, got: &str) -> String {
    format!(
        "{} must be an integer from 1 to {MAX_LIMIT}, got {got}",
        surface.flag("limit")
    )
}

fn threshold_message(surface: Surface, got: &str) -> String {
    format!(
        "{} must be a finite number from 0.0 to 1.0, got {got}",
        surface.flag("threshold")
    )
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

/// A JSON argument that is present and not null.
fn present<'a>(args: &'a Value, param: &str) -> Option<&'a Value> {
    args.get(param).filter(|value| !value.is_null())
}

/// A JSON value as a message shows it: strings bare, everything else as JSON.
fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn mcp_string(args: &Value, param: &str) -> Result<Option<String>, SearchError> {
    match present(args, param) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(other) => Err(SearchError::Usage(format!(
            "{param} must be a string, got {other}"
        ))),
    }
}

fn mcp_bool(args: &Value, param: &str) -> Result<Option<bool>, SearchError> {
    match present(args, param) {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(other) => Err(SearchError::Usage(format!(
            "{param} must be true or false, got {other}"
        ))),
    }
}

/// An ISO-8601 date or date-time naming a real calendar instant; the shared
/// timestamp parser alone accepts out-of-range fields such as month 13.
fn is_iso_date(value: &str) -> bool {
    let value = value.trim();
    if parse_iso_ts(value, true).is_none() {
        return false;
    }
    let field = |range: std::ops::Range<usize>| -> Option<u32> { value.get(range)?.parse().ok() };
    let (Some(year), Some(month), Some(day)) = (field(0..4), field(5..7), field(8..10)) else {
        return false;
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if !(1..=month_days).contains(&day) {
        return false;
    }
    if value.len() <= 10 {
        return true;
    }
    let within = |range: std::ops::Range<usize>, max: u32| field(range).is_none_or(|v| v <= max);
    within(11..13, 23) && within(14..16, 59) && within(17..19, 59)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(query: &str) -> RawRequest {
        RawRequest {
            query: query.to_string(),
            ..RawRequest::default()
        }
    }

    fn usage_of(result: Result<SearchRequest, SearchError>) -> String {
        match result {
            Err(SearchError::Usage(message)) => message,
            Err(SearchError::Failed(message)) => panic!("expected a usage error, got {message}"),
            Ok(request) => panic!("expected a usage error, got {request:?}"),
        }
    }

    #[test]
    fn defaults_are_hybrid_all_twenty_and_point_three() {
        let request = raw("ledger").validate().expect("valid");
        assert_eq!(request.mode, Mode::Hybrid);
        assert_eq!(request.scope, Scope::All);
        assert_eq!(request.limit, 20);
        assert_eq!(request.threshold, 0.3);
        assert!(request.cache);
    }

    #[test]
    fn invalid_combinations_name_the_flag_in_the_surface_spelling() {
        let scoped = |scope: &str, edit: fn(&mut RawRequest)| {
            let mut request = raw("ledger");
            request.scope = (!scope.is_empty()).then(|| scope.to_string());
            edit(&mut request);
            request
        };
        let cases: Vec<(RawRequest, &str, &str)> = vec![
            (
                raw("   "),
                "query must not be empty",
                "query must not be empty",
            ),
            (
                scoped("", |r| r.all_stores = true),
                "--all-stores searches code only; add --scope code",
                "all_stores searches code only; add scope=code",
            ),
            (
                scoped("", |r| r.tier = Some("tribal".into())),
                "--tier applies to --scope memory only",
                "tier applies to scope=memory only",
            ),
            (
                scoped("code", |r| r.as_of = Some("2026-06-01".into())),
                "--as-of applies to --scope memory only",
                "as_of applies to scope=memory only",
            ),
            (
                scoped("docs", |r| r.include_superseded = true),
                "--include-superseded applies to --scope memory only",
                "include_superseded applies to scope=memory only",
            ),
            (
                scoped("", |r| r.include_callers = true),
                "--include-callers applies to --scope code only",
                "include_callers applies to scope=code only",
            ),
            (
                scoped("docs", |r| r.kind = Some("function".into())),
                "--kind applies to --scope code only",
                "kind applies to scope=code only",
            ),
            (
                scoped("memory", |r| r.tier = Some("gold".into())),
                "--tier must be one of raw, drafts, tribal, archived, pending, got gold",
                "tier must be one of raw, drafts, tribal, archived, pending, got gold",
            ),
            (
                scoped("memory", |r| r.as_of = Some("2026-13-45".into())),
                "--as-of must be an ISO-8601 date, got 2026-13-45",
                "as_of must be an ISO-8601 date, got 2026-13-45",
            ),
            (
                scoped("memory", |r| r.as_of = Some("yesterday".into())),
                "--as-of must be an ISO-8601 date, got yesterday",
                "as_of must be an ISO-8601 date, got yesterday",
            ),
            (
                scoped("code", |r| r.mode = Some("semantic".into())),
                "--mode semantic does not work with --scope code: code has no semantic search; use --mode hybrid or --mode keyword",
                "mode=semantic does not work with scope=code: code has no semantic search; use mode=hybrid or mode=keyword",
            ),
            (
                scoped("code", |r| {
                    r.mode = Some("semantic".into());
                    r.all_stores = true;
                    r.kind = Some("function".into());
                    r.include_callers = true;
                }),
                "--mode semantic does not work with --scope code: code has no semantic search; use --mode hybrid or --mode keyword",
                "mode=semantic does not work with scope=code: code has no semantic search; use mode=hybrid or mode=keyword",
            ),
            (
                scoped("", |r| r.limit = Some(1001)),
                "--limit must be an integer from 1 to 1000, got 1001",
                "limit must be an integer from 1 to 1000, got 1001",
            ),
            (
                scoped("", |r| r.threshold = Some(f64::NAN)),
                "--threshold must be a finite number from 0.0 to 1.0, got NaN",
                "threshold must be a finite number from 0.0 to 1.0, got NaN",
            ),
        ];
        for (request, cli, mcp) in cases {
            let mut over_mcp = request.clone();
            over_mcp.surface = Surface::Mcp;
            assert_eq!(usage_of(request.validate()), cli);
            assert_eq!(usage_of(over_mcp.validate()), mcp);
        }
    }

    #[test]
    fn memory_dates_accept_dates_and_date_times() {
        for value in ["2026-06-01", "2026-06-01T12:30:00Z", "2024-02-29"] {
            let mut request = raw("ledger");
            request.scope = Some("memory".into());
            request.as_of = Some(value.into());
            assert!(request.validate().is_ok(), "{value} must be accepted");
        }
        assert!(!is_iso_date("2026-02-29"));
        assert!(!is_iso_date("2026-06-01T24:00:00"));
    }

    #[test]
    fn mcp_arguments_of_the_wrong_type_or_range_are_refused() {
        let cases = [
            (
                serde_json::json!({"query": "q", "limit": 0}),
                "limit must be an integer from 1 to 1000, got 0",
            ),
            (
                serde_json::json!({"query": "q", "limit": "20"}),
                "limit must be an integer from 1 to 1000, got 20",
            ),
            (
                serde_json::json!({"query": "q", "threshold": -1}),
                "threshold must be a finite number from 0.0 to 1.0, got -1",
            ),
            (
                serde_json::json!({"query": "q", "mode": "fuzzy"}),
                "mode must be one of hybrid, semantic, keyword, got fuzzy",
            ),
            (
                serde_json::json!({"query": "q", "scope": "web"}),
                "scope must be one of code, docs, memory, all, got web",
            ),
            (serde_json::json!({"query": ""}), "query must not be empty"),
            (serde_json::json!({}), "query is required"),
            (
                serde_json::json!({"query": "q", "cache": "no"}),
                "cache must be true or false, got \"no\"",
            ),
        ];
        for (args, message) in cases {
            assert_eq!(usage_of(SearchRequest::from_mcp(&args)), message, "{args}");
        }
        let request = SearchRequest::from_mcp(&serde_json::json!({
            "query": "q", "scope": "code", "cache": false, "limit": 5, "threshold": 1
        }))
        .expect("valid");
        assert!(!request.cache);
        assert_eq!((request.limit, request.threshold), (5, 1.0));
    }
}
