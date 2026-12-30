//! What `cairn context` shows for a file.

mod common;

use common::{DocFixture, Run};

const SOURCES: &[(&str, &str)] = &[
    (
        "shop/card.py",
        "def take_payment(order):\n    return order\n",
    ),
    (
        "shop/ledger.py",
        "def post_ledger(line):\n    return line\n",
    ),
    (
        "shop/parcel.py",
        "def weigh_parcel(parcel):\n    return parcel\n",
    ),
    ("shop/stock.py", "def reserve_stock(sku):\n    return sku\n"),
    ("shop/gateway.py", "def ping_gateway():\n    return 1\n"),
    ("shop/label.py", "def print_label():\n    return 1\n"),
    ("shop/blank.py", ""),
];

const NOTHING: &str = "(no linked knowledge or memory found)";

fn entry(fx: &DocFixture, id: &str, fields: &str, body: &str) {
    let title = id.rsplit('/').next().expect("name");
    let kind = match id.split('/').collect::<Vec<_>>()[..] {
        ["wiki", "documents", _] => "type: Document\n".to_string(),
        ["wiki", ..] => "type: Wiki-Article\n".to_string(),
        ["compass", ..] => "type: Compass\n".to_string(),
        ["memory", tier, _] => format!(
            "type: Tribal-decision\nmemory_type: decision\nmemory_tier: {tier}\nmemory_status: {tier}\nmemory_score: 0.7\n"
        ),
        _ => "type: Knowledge-spec\n".to_string(),
    };
    let text = format!(
        "---\n{kind}title: {title}\ntimestamp: 2026-01-02T00:00:00Z\n{fields}---\n\n{body}\n"
    );
    std::fs::create_dir_all(fx.page_file(id).parent().expect("folder")).expect("entry folder");
    std::fs::write(fx.page_file(id), text).expect("entry");
}

fn cairn(fx: &DocFixture, env: &[(&str, &str)], args: &[&str]) -> Run {
    let mut all = vec![
        ("CAIRN_KNOWLEDGE", fx.knowledge.as_str()),
        ("CAIRN_DB", &fx.db),
    ];
    all.extend_from_slice(env);
    fx.run(&all, args)
}

fn context(fx: &DocFixture, env: &[(&str, &str)], file: &str) -> Run {
    let run = cairn(fx, env, &["context", file]);
    for leftover in ["Leftover", "# Compass", "# Wiki"] {
        assert!(!run.stdout.contains(leftover), "{file}: {}", run.report());
    }
    run
}

fn header(file: &str) -> String {
    format!("Context for {file}:\n  inferred module: {file}\n")
}

/// The part "Knowledge" of `impact`, without the hint to an option `context` lacks.
fn impact_part(fx: &DocFixture, env: &[(&str, &str)], symbol: &str) -> String {
    let run = cairn(fx, env, &["impact", symbol]);
    let part = run.stdout.find("Knowledge (").map(|at| &run.stdout[at..]);
    part.unwrap_or_default().replace("; --json lists all", "")
}

fn answered(fx: &DocFixture, file: &str, expected: &str) {
    let run = context(fx, &[], file);
    assert_eq!(run.code, Some(0), "{file}: {}", run.report());
    assert_eq!(run.stdout, format!("{}{expected}", header(file)), "{file}");
}

#[test]
fn context_shows_linked_knowledge_then_a_memory() {
    let fx = DocFixture::new("context-links");
    std::fs::create_dir_all(fx.ws.join("repo/.git")).expect("repository marker");
    for (path, text) in SOURCES {
        fx.write_ws(&format!("repo/{path}"), text.as_bytes());
    }
    entry(&fx, "knowledge/spec/refunds", "", "See `take_payment`.");
    entry(
        &fx,
        "knowledge/decision/one-terminal",
        "",
        "About `shop/card.py`.",
    );
    entry(
        &fx,
        "memory/tribal/linked-card",
        "description: Already listed.\n",
        "`take_payment`: card card card card.",
    );
    entry(
        &fx,
        "memory/tribal/terminal-retries",
        "description: The card terminal retries twice.\n",
        "Ask support.",
    );
    entry(
        &fx,
        "memory/tribal/parcel-limit",
        "memory_is_latest: false\ndescription: Replaced since.\n",
        "A parcel weighs at most 20 kg.",
    );
    entry(
        &fx,
        "memory/tribal/label-size",
        "memory_is_latest: false\ndescription: Replaced, but among the first hits.\n",
        "Ask the printer.",
    );
    for number in 1..=3 {
        let id = format!("knowledge/spec/rates-{number}");
        entry(&fx, &id, "", "One parcel, a second parcel, a third parcel.");
    }
    for number in 1..=7 {
        let id = format!("knowledge/spec/ledger-{number}");
        entry(&fx, &id, "", "See `post_ledger`.");
    }
    entry(
        &fx,
        "memory/tribal/heavy-boxes",
        "",
        "`weigh_parcel`: a parcel over the limit is split.",
    );
    entry(
        &fx,
        "memory/tribal/night-count",
        "description: The stock is counted at night.\n",
        "Ask the warehouse.",
    );
    for file in ["card", "parcel", "stock", "gateway", "label"] {
        let words = format!("{file} ").repeat(20);
        let resource = format!("resource: shop/{file}.py\n");
        entry(
            &fx,
            &format!("compass/shop/{file}"),
            &resource,
            &format!("Leftover {words}"),
        );
        for folder in ["wiki/pages", "reports/architecture"] {
            let id = format!("{folder}/{file}");
            entry(&fx, &id, "", &format!("Leftover {words}"));
        }
    }
    let workspace = fx.ws.to_str().expect("utf8");
    let indexed = cairn(&fx, &[], &["index", "--workspace", workspace]);
    assert!(indexed.ok(), "{}", indexed.report());

    let card = impact_part(&fx, &[], "take_payment");
    assert!(card.starts_with("Knowledge (3):"), "{card}");
    answered(
        &fx,
        "shop/card.py",
        &format!("\n{card}\n# Memory: terminal-retries\n  The card terminal retries twice.\n"),
    );
    let ledger = impact_part(&fx, &[], "post_ledger");
    assert!(
        ledger.ends_with("... and 2 more (7 in total)\n"),
        "{ledger}"
    );
    answered(&fx, "shop/ledger.py", &format!("\n{ledger}"));
    let parcel = impact_part(&fx, &[], "weigh_parcel");
    assert!(parcel.contains("memory/tribal/heavy-boxes"), "{parcel}");
    answered(&fx, "shop/parcel.py", &format!("\n{parcel}"));
    answered(
        &fx,
        "shop/stock.py",
        "\n# Memory: night-count\n  The stock is counted at night.\n",
    );
    answered(
        &fx,
        "shop/label.py",
        "\n# Memory: label-size\n  Replaced, but among the first hits.\n",
    );
    for file in ["shop/gateway.py", "shop/blank.py"] {
        let run = context(&fx, &[], file);
        assert_eq!(run.code, Some(1), "{file}: {}", run.report());
        assert_eq!(run.stdout, format!("{}{NOTHING}\n", header(file)));
    }

    let help = cairn(&fx, &[], &["context", "--help"]);
    assert!(
        help.stdout
            .contains("Load linked knowledge and memory for a file"),
        "{}",
        help.report()
    );

    let conn = rusqlite::Connection::open(&fx.db).expect("store");
    let forgotten = conn
        .execute("DELETE FROM schema_meta WHERE key = 'entry_links'", [])
        .expect("forget the links");
    assert_eq!(forgotten, 1);
    drop(conn);
    let read_only = [("CAIRN_READ_ONLY", "1")];
    assert_eq!(impact_part(&fx, &read_only, "take_payment"), "");
    let run = context(&fx, &read_only, "shop/card.py");
    assert!(!run.stdout.contains("Knowledge"), "{}", run.report());
    assert!(run.stdout.contains("# Memory: "), "{}", run.report());
}
