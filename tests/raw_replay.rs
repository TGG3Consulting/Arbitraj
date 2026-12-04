//! Файл: tests/raw_replay.rs
//! Что делает: прогон сырого журнала бирж (src/replay/raw_*.rs) на РЕАЛЬНО записанных ответах: из сырого журнала бота
//! 2026-11-21 (tests/data/bingx_2026-11-21: symbols, config_getall; tests/data/mexc_2026-11-21: config_getall — поля m
//! строк raw с их t) и кадры WS BingX 2026-10-23 (tests/data/bingx/ws_spot_2026-10-23.jsonl, после GZIP). Готового
//! фрагмента raw .jsonl.zst в репозитории нет — строки {"t","c","m"} собираются из этих ответов как есть и сжимаются
//! zstd в той же раскладке <raw>/<биржа>/<мс>.jsonl.zst. Настройки — копия базы с историей (до времени записи).
//! Проверяется: фильтр (USDC — монета двух бирж, нет стакана → NoSpotBook у обеих; LAND — пара status 0 →
//! PairNotTrading), детерминированность (два прогона — байт в байт), compare (совпало / расхождение по ключу).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay, arb::settings, arb::storage, tests/data.
//! Настройки: venue.enabled, venue.quote_asset, venue.bsc_network, venue.symbols_stale_s, cex_cex.untaxed_ok.

use std::path::{Path, PathBuf};

use arb::replay::{raw_cmp, raw_read::Merged, raw_run, raw_settings::Timeline};
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Строка raw из файла ответа: (t, соединение, текст как есть).
fn rest(t: i64, path: &str, file: &str) -> String {
    let m = std::fs::read_to_string(file).unwrap();
    json!({ "t": t, "c": format!("rest {path}"), "m": m }).to_string()
}

/// Папка прогона. Паника — нет доступа к временной папке.
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("arb-raw-replay-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Пишет файл raw биржи (zstd). Паника — запись.
fn put(raw: &Path, venue: &str, start: i64, lines: &[String]) {
    std::fs::create_dir_all(raw.join(venue)).unwrap();
    let text = lines.join("\n") + "\n";
    let z = zstd::encode_all(text.as_bytes(), 3).unwrap();
    std::fs::write(raw.join(venue).join(format!("{start}.jsonl.zst")), z).unwrap();
}

/// Журнал: BingX (symbols, config_getall, кадры WS с t записи + сдвиг), MEXC (config_getall).
fn journal(raw: &Path) {
    let base = 1795261756781;
    let mut bx = vec![
        rest(
            1795259800908,
            "/openApi/spot/v1/common/symbols",
            "tests/data/bingx_2026-11-21/symbols.json",
        ),
        rest(
            base,
            "/openApi/wallets/v1/capital/config/getall",
            "tests/data/bingx_2026-11-21/config_getall.json",
        ),
    ];
    for l in std::fs::read_to_string("tests/data/bingx/ws_spot_2026-10-23.jsonl")
        .unwrap()
        .lines()
    {
        let v: Value = serde_json::from_str(l).unwrap();
        let t = base + v["t"].as_i64().unwrap();
        bx.push(json!({ "t": t, "c": "depth", "m": v["m"] }).to_string());
    }
    put(raw, "bingx", 1795257182656, &bx);
    let mx = [rest(
        1795261750806,
        "/api/v3/capital/config/getall",
        "tests/data/mexc_2026-11-21/config_getall.json",
    )];
    put(raw, "mexc", 1795260783987, &mx);
}

/// Копия базы настроек: значения заданы, история — до записи журнала. Паника — база.
async fn settings(d: &Path) -> PathBuf {
    let p = d.join("arb.sqlite");
    let db = Db::open(&p).unwrap();
    let (tx, _) = broadcast::channel(16);
    let (jtx, _) = broadcast::channel(16);
    let s = Store::load(db.clone(), tx, Journal::new(db.clone(), jtx))
        .await
        .unwrap();
    for (v, net) in [("bingx", "BEP20"), ("mexc", "BSC")] {
        let sc = || Scope::Venue(v.into());
        s.set("venue.enabled", sc(), Some(json!(true)), "тест")
            .await
            .unwrap();
        s.set("venue.quote_asset", sc(), Some(json!("USDT")), "тест")
            .await
            .unwrap();
        s.set("venue.bsc_network", sc(), Some(json!(net)), "тест")
            .await
            .unwrap();
        s.set(
            "venue.symbols_stale_s",
            sc(),
            Some(json!(1_000_000_000u64)),
            "тест",
        )
        .await
        .unwrap();
    }
    s.set(
        "cex_cex.untaxed_ok",
        Scope::Global,
        Some(json!(true)),
        "тест",
    )
    .await
    .unwrap();
    db.call(|c| {
        c.execute(
            "UPDATE settings_history SET changed_at = '2026-11-01T00:00:00+00:00'",
            [],
        )
    })
    .await
    .unwrap();
    p
}

/// Один прогон → текст результата. Паника — прогон.
async fn once(raw: &Path, st: &Path, out: &Path) -> String {
    let venues = vec!["bingx".to_string(), "mexc".to_string()];
    let feed = Merged::open(raw, &venues, None, None).unwrap();
    let tl = Timeline::open(st).unwrap();
    let f = std::fs::File::create(out).unwrap();
    raw_run::run(feed, tl, Box::new(f), &venues).await.unwrap();
    std::fs::read_to_string(out).unwrap()
}

/// Строка «filter» монеты по тикеру (последняя). Паника — нет.
fn filter_of(text: &str, ticker: &str) -> Value {
    text.lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v["k"] == "filter" && v["ticker"] == ticker)
        .next_back()
        .unwrap_or_else(|| panic!("нет строки filter {ticker}"))
}

#[tokio::test]
async fn raw_replay_filter_deterministic_and_compare() {
    let d = dir("main");
    let raw = d.join("raw");
    journal(&raw);
    let st = settings(&d).await;
    let a = once(&raw, &st, &d.join("a.jsonl")).await;
    let b = once(&raw, &st, &d.join("b.jsonl")).await;
    assert_eq!(a, b, "два прогона одного входа — байт в байт");

    let usdc = filter_of(&a, "USDC");
    let why = usdc["why"].to_string();
    assert_eq!(usdc["pass"], false);
    assert!(
        why.contains("bingx: \\\"NoSpotBook\\\"") && why.contains("mexc: \\\"NoSpotBook\\\""),
        "{why}"
    );
    let land = filter_of(&a, "LAND");
    assert!(land["why"].to_string().contains("PairNotTrading"), "{land}");
    assert!(a.lines().any(|l| l.contains("\"k\":\"no_input\"")));
    assert!(a.lines().last().unwrap().contains("\"k\":\"summary\""));

    let same = raw_cmp::compare(&a, &b).unwrap();
    assert!(same.differ.is_empty() && same.same > 0);
    let changed = a.replacen("PairNotTrading", "NoSpotBook", 1);
    let diff = raw_cmp::compare(&a, &changed).unwrap();
    assert_eq!(diff.differ.len(), 1, "{}", diff.text(5));
    assert!(diff.differ[0].starts_with("filter "));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn raw_line_skips_node_rpc() {
    let node = r#"{"t":1,"c":"bsc","k":"node_rpc","q":{},"r":{}}"#;
    assert!(arb::replay::raw_read::parse_line(node, "bsc_dex", 1).is_none());
    let l =
        arb::replay::raw_read::parse_line(r#"{"t":5,"c":"rest /x","m":"{}"}"#, "bingx", 2).unwrap();
    assert_eq!((l.t, l.conn.as_str(), l.msg.as_str()), (5, "rest /x", "{}"));
}
