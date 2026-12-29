//! Shared helpers: tool errors, UTC time, unique ids, tokenizing, privacy scrub, failure signatures, slugs.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::{Captures, Regex};
use yaml_rust2::Yaml;

/// Tool failure: the error message to surface.
#[derive(Debug, Clone)]
pub struct ToolError(pub String);

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ToolError {}

pub(super) fn err<T>(msg: impl Into<String>) -> Result<T, ToolError> {
    Err(ToolError(msg.into()))
}

/// String-valued YAML node (never auto-typed; `Yaml::from_str` would coerce
/// number/bool-looking titles into scalars).
pub fn ys(s: impl Into<String>) -> Yaml {
    Yaml::String(s.into())
}

// --- time helpers (no chrono dep) -------------------------------------------

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ` (strftime `%Y-%m-%dT%H:%M:%SZ`).
pub fn iso_utc_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch");
    format_iso_utc(now.as_secs() as i64)
}

/// UTC `isoformat()`-style timestamp (microseconds + offset).
pub fn iso_utc_micros() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch");
    let days = now.as_secs() as i64 / 86_400;
    let rem = now.as_secs() as i64 % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{micros:06}+00:00",
        h = rem / 3600,
        mi = (rem % 3600) / 60,
        s = rem % 60,
        micros = now.subsec_micros()
    )
}

/// UTC date as `YYYY-MM-DD` (strftime `%Y-%m-%d`).
pub fn iso_utc_date_now() -> String {
    iso_utc_now()[..10].to_string()
}

/// Format epoch seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn format_iso_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z",
        h = rem / 3600,
        mi = (rem % 3600) / 60,
        s = rem % 60,
    )
}

/// Days-since-epoch to (year, month, day); Howard Hinnant's civil_from_days.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (year, month, day) to days-since-epoch; Hinnant's days_from_civil.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse an ISO-8601 date/datetime to epoch seconds. `naive_as_utc` selects
/// whether naive values are rejected (`parse_memory_timestamp`) or
/// accepted as UTC (`_parse_instant`).
pub fn parse_iso_ts(value: &str, naive_as_utc: bool) -> Option<i64> {
    let v = value.trim();
    let re = ts_re();
    let caps = re.captures(v)?;
    let y: i64 = caps["y"].parse().ok()?;
    let mo: u32 = caps["mo"].parse().ok()?;
    let d: u32 = caps["d"].parse().ok()?;
    let h: i64 = caps
        .name("h")
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let mi: i64 = caps
        .name("mi")
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let s: i64 = caps
        .name("s")
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);
    let mut secs = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s;
    match caps.name("off") {
        Some(off) => {
            let off = off.as_str();
            if off != "Z" && off != "z" {
                let sign: i64 = if off.starts_with('-') { -1 } else { 1 };
                let digits: String = off.chars().filter(|c| c.is_ascii_digit()).collect();
                if digits.len() >= 2 {
                    let oh: i64 = digits[..2].parse().ok()?;
                    let om: i64 = digits.get(2..4).and_then(|x| x.parse().ok()).unwrap_or(0);
                    secs -= sign * (oh * 3600 + om * 60);
                }
            }
        }
        None => {
            if !naive_as_utc {
                return None;
            }
        }
    }
    Some(secs)
}

fn ts_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?<y>\d{4})-(?<mo>\d{2})-(?<d>\d{2})(?:[T ](?<h>\d{2}):(?<mi>\d{2})(?::(?<s>\d{2}))?(?:\.\d+)?\s*(?<off>Z|z|[+-]\d{2}:?\d{2})?)?$",
        )
        .expect("ts regex")
    })
}

/// Fixed-width UTC chronological sort key.
pub(crate) fn instant_key(secs: i64) -> String {
    let mut s = format_iso_utc(secs);
    s.truncate(19);
    s.push_str(".000000");
    s
}

// --- unique suffixes (first 6 hex chars of a uuid4) --------------------------

pub(super) fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut h = (nanos
        ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ ((std::process::id() as u64) << 32)) as u64;
    h ^= h << 13;
    h ^= h >> 7;
    h ^= h << 17;
    format!("{:06x}", h & 0xFFFFFF)
}

pub(super) fn unique_ref_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:032x}{}", unique_suffix())
}

// --- tokenization ----------------------------------

pub const BASE_STOP_WORDS: &[&str] = &[
    "the", "how", "does", "what", "is", "where", "when", "why", "this", "that", "are", "can",
    "work", "for", "with", "from", "into", "about", "which", "their", "there", "will", "would",
    "should", "could", "have", "been", "some", "just", "only", "also", "did", "not", "but", "and",
    "or", "all", "any", "use", "used", "using", "our", "my", "we", "do", "if", "has", "had", "was",
    "were", "get", "got", "make", "made", "way",
];

/// Split on non-alphanumeric boundaries, lowercase, filter stop words.
pub fn simple_tokenize(text: &str, extra_stop: Option<&HashSet<String>>) -> Vec<String> {
    let stop: HashSet<&str> = BASE_STOP_WORDS.iter().copied().collect();
    let mut tokens = Vec::new();
    let mut seen = HashSet::new();
    for tok in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        let tok = tok.trim().to_ascii_lowercase();
        if tok.len() >= 3 && !stop.contains(tok.as_str()) && !seen.contains(&tok) {
            if extra_stop.is_some_and(|extra| extra.contains(&tok)) {
                continue;
            }
            seen.insert(tok.clone());
            tokens.push(tok);
        }
    }
    tokens
}

// --- privacy filter ---------------------------------

/// Strip `<private>` tags, URI credentials, and secret-looking tokens.
pub fn strip_private_data(text: &str) -> String {
    strip_private_data_counted(text).0
}

/// Counts of one redaction run, in pass order.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RedactionCounts {
    pub private_blocks: usize,
    pub secrets: usize,
}

impl RedactionCounts {
    pub fn total(&self) -> usize {
        self.private_blocks + self.secrets
    }
}

/// `strip_private_data` plus how many markers of each kind it wrote.
pub fn strip_private_data_counted(text: &str) -> (String, RedactionCounts) {
    let mut counts = RedactionCounts::default();
    let mut redaction = Redaction::new(text);
    redaction.apply(&PRIVATE_TAG, |_| {
        counts.private_blocks += 1;
        "[REDACTED]".to_string()
    });
    redaction.apply(&URI_CRED, |caps| {
        counts.secrets += 1;
        let mut replacement = String::new();
        caps.expand("${1}://[REDACTED_SECRET]@", &mut replacement);
        replacement
    });
    for pattern in &SECRETS {
        redaction.apply(pattern, |_| {
            counts.secrets += 1;
            "[REDACTED_SECRET]".to_string()
        });
    }
    (redaction.text, counts)
}

/// A regex that is compiled only for a text it could match: compiling all of them is slow.
struct Pattern {
    /// Every match holds one literal of each group, in lower case.
    needs: &'static [&'static [&'static str]],
    source: &'static str,
    compiled: OnceLock<Regex>,
}

impl Pattern {
    const fn new(needs: &'static [&'static [&'static str]], source: &'static str) -> Self {
        Self {
            needs,
            source,
            compiled: OnceLock::new(),
        }
    }

    fn regex_for(&self, folded: &str) -> Option<&Regex> {
        let possible = self
            .needs
            .iter()
            .all(|group| group.iter().any(|literal| folded.contains(literal)));
        possible.then(|| {
            self.compiled
                .get_or_init(|| Regex::new(self.source).expect("privacy regex"))
        })
    }
}

struct Redaction {
    text: String,
    folded: String,
}

impl Redaction {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            folded: fold_case(text),
        }
    }

    fn apply(&mut self, pattern: &Pattern, mut replace: impl FnMut(&Captures) -> String) {
        let Some(regex) = pattern.regex_for(&self.folded) else {
            return;
        };
        let replaced = match regex.replace_all(&self.text, |caps: &Captures| replace(caps)) {
            Cow::Owned(replaced) => replaced,
            Cow::Borrowed(_) => return,
        };
        *self = Self {
            folded: fold_case(&replaced),
            text: replaced,
        };
    }
}

/// Lower case as `(?i)` sees ASCII letters: the long s and the Kelvin sign match too.
fn fold_case(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{17f}' => 's',
            '\u{212a}' => 'k',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

static PRIVATE_TAG: Pattern = Pattern::new(
    &[&["<private>"]],
    r"(?is)<private>[\s\S]*?(?:</private>|\z)",
);

static URI_CRED: Pattern = Pattern::new(
    &[&["://"], &["@"]],
    r"(?i)\b(postgres(?:ql)?|mysql|mariadb|rediss?|mongodb(?:\+srv)?|amqps?|https?|ftps?)://[^/@\s:]*:[^/@\s]+@",
);

const ASSIGNS: &[&str] = &["=", ":"];

static SECRETS: [Pattern; 18] = [
    Pattern::new(
        &[
            &["key", "secret", "token", "password", "credential", "auth"],
            ASSIGNS,
        ],
        r#"(?i)(?:api[_-]?key|secret|token|password|credential|auth)\\?["']?[\s]*[=:]\s*\\?["']?[A-Za-z0-9_\-/.+]{20,}\\?["']?"#,
    ),
    Pattern::new(
        &[
            &["key", "secret", "token", "password", "passwd", "pwd"],
            ASSIGNS,
        ],
        r#"(?i)(?:\b[A-Za-z0-9_-]*[_-][A-Za-z0-9_-]*(?:key|secret|token|password|passwd|pwd)\b|(?-i:\b[A-Z0-9]*(?:KEY|SECRET|TOKEN|PASSWORD|PASSWD|PWD)\b))(?:\\?["'][\s]*[=:]|[\s]*=)\s*\\?["']?[A-Za-z0-9_\-/.+=]{20,}\\?["']?"#,
    ),
    Pattern::new(
        &[&["password", "passwd", "pwd"], ASSIGNS],
        r#"(?i)\b(?:password|passwd|pwd)\\?["']?[\s]*(?:=\s*(?:\\?"[^"\r\n]{3,}\\?"|\\?'[^'\r\n]{3,}\\?'|[^\s"'\\,;]{3,})|:\s*(?:\\?"[^"\r\n]{1,}\\?"|\\?'[^'\r\n]{1,}\\?'))"#,
    ),
    Pattern::new(
        &[&["authorization"], ASSIGNS],
        r#"(?i)(?:\b(?:proxy-)?authorization\\?["']?[\s]*[=:]\s*\\?["']?(?:basic|bearer|digest)\s+[A-Za-z0-9._\-+/=]{4,}\\?["']?)"#,
    ),
    Pattern::new(
        &[&["-----begin"], &["private key-----"]],
        r"(?i)-----BEGIN[A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END[A-Z ]*PRIVATE KEY-----|\z)",
    ),
    Pattern::new(&[&["bearer"]], r"(?i)Bearer\s+[A-Za-z0-9._\-+/=]{20,}"),
    Pattern::new(&[&["sk-proj-"]], r"(?i)sk-proj-[A-Za-z0-9\-_]{20,}"),
    Pattern::new(
        &[&["sk-", "pk-", "rk-", "ak-"]],
        r"(?i)(?:sk|pk|rk|ak)-[A-Za-z0-9][A-Za-z0-9\-_]{19,}",
    ),
    Pattern::new(&[&["sk-ant-"]], r"(?i)sk-ant-[A-Za-z0-9\-_]{20,}"),
    Pattern::new(
        &[&["ghp_", "ghu_", "ghs_"]],
        r"(?i)gh[pus]_[A-Za-z0-9]{36,}",
    ),
    Pattern::new(&[&["github_pat_"]], r"(?i)github_pat_[A-Za-z0-9_]{22,}"),
    Pattern::new(&[&["xoxb-"]], r"(?i)xoxb-[A-Za-z0-9\-]+"),
    Pattern::new(&[&["akia"]], r"(?i)AKIA[0-9A-Z]{16}"),
    Pattern::new(&[&["aiza"]], r"(?i)AIza[A-Za-z0-9\-_]{35}"),
    Pattern::new(
        &[&["eyj"], &["."]],
        r"(?i)eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
    ),
    Pattern::new(&[&["npm_"]], r"(?i)npm_[A-Za-z0-9]{36}"),
    Pattern::new(&[&["glpat-"]], r"(?i)glpat-[A-Za-z0-9\-_]{20,}"),
    Pattern::new(&[&["dop_v1_"]], r"(?i)dop_v1_[A-Za-z0-9]{64}"),
];

// --- failure signature ----------------------------

/// Stable 16-hex key for the normalized shape of one tool failure.
pub fn failure_signature(tool_name: &str, error: &str) -> String {
    use sha2::{Digest, Sha256};

    struct Shape {
        ws: Regex,
        uuid: Regex,
        path: Regex,
        hex: Regex,
        digits: Regex,
    }
    static SHAPE: OnceLock<Shape> = OnceLock::new();
    let s = SHAPE.get_or_init(|| Shape {
        ws: Regex::new(r"\s+").expect("ws regex"),
        uuid: Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
            .expect("uuid regex"),
        path: Regex::new(r"(?:/[A-Za-z0-9._-]+)+").expect("path regex"),
        hex: Regex::new(r"\b[0-9a-f]{8,}\b").expect("hex regex"),
        digits: Regex::new(r"\d+").expect("digits regex"),
    });
    let text = s.ws.replace_all(error, " ").trim().to_lowercase();
    let text = s.uuid.replace_all(&text, " ");
    let text = s.path.replace_all(&text, " ");
    let text = s.hex.replace_all(&text, " ");
    let text = s.digits.replace_all(&text, "0");
    let text: String = text.chars().take(200).collect();
    let digest = Sha256::digest(format!("{tool_name}\n{text}").as_bytes());
    digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..16]
        .to_string()
}

// --- slugify ---------------------------------------------

/// URL-safe slug: lowercase, non-alnum runs to hyphens, trimmed, max 60 chars.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = true; // swallows leading runs
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    trimmed.chars().take(60).collect()
}

/// Bundle file names `list_concepts` never returns.
const RESERVED_FILE_NAMES: &[&str] = &["index", "log"];

/// First 8 hex chars of the SHA-256 of `text`.
pub(super) fn short_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The id segment for `text`: its slug, or a stable hash of `text` when the
/// slug is empty or a reserved bundle file name.
pub fn slug_segment(text: &str) -> String {
    let slug = slugify(text);
    if slug.is_empty() {
        format!("doc-{}", short_hash(text))
    } else if RESERVED_FILE_NAMES.contains(&slug.as_str()) {
        format!("{slug}-{}", short_hash(text))
    } else {
        slug
    }
}

/// `str.title()`: uppercase each alphabetic run's first char, lowercase the rest.
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_alpha = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if prev_alpha {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
        } else {
            out.push(c);
        }
        prev_alpha = c.is_alphabetic();
    }
    out
}
