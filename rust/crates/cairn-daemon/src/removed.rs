//! Error texts for MCP names cairn does not offer.

use serde_json::Value;

pub(crate) const WORKFLOW_ONLY: &str =
    "generate_flow only makes workflows now; to read the call chain use trace_flow.";

/// Why a call is refused; a parameter counts only with the value `true`.
pub(crate) fn refused(name: &str, args: &Value) -> Option<String> {
    let (parameter, instead) = match name {
        "get_compass" => {
            return Some("get_compass was removed; use explore, or search with scope docs.".into());
        }
        "get_callers" | "get_callees" => (
            "fuzzy",
            "name matches already show when nothing precise is found",
        ),
        "impact_analysis" | "path" => ("fuzzy", "nothing replaces it"),
        "search" => ("all_stores", "search each workspace with its own server"),
        _ => return None,
    };
    (args.get(parameter) == Some(&Value::Bool(true)))
        .then(|| format!("'{parameter}' was removed; {instead}."))
}
