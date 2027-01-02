//! Файл: tests/multicur_json_770.rs
//! Что делает: решение 770, П0.1 — новые поля валюты не меняют записи одной валюты: направления, сделка, запрос ордера и
//! котировки из настоящих записей читаются и пишутся байт в байт как прежней сборкой; «чем найти ордер» и состояния
//! возврата без валюты читаются и пишутся как были.
//! Кто вызывает: cargo test.
//! От чего зависит: записи tests/data (сделки и сигналы живых ботов), типы ядра. Моков нет.
//! Настройки: нет.

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Deal;
use arb::core::types::{Cash, Direction, Quote, TradeRequest, TradeResult};
use arb::gateway::pending::PendingRef;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Записи с направлениями и сколько направлений в каждой.
const RECORDS: [(&str, usize); 10] = [
    ("binance_ape_books_2026-11-24.json", 2),
    ("bsc_units_2026_11_24/deal_add_entry.json", 1),
    ("bsc_units_2026_11_24/deal_entry.json", 1),
    ("cand_rejects_2026-11-16/cases.json", 18),
    ("imo_settlement_2026-12-02/20261202102438058IMO.json", 1),
    ("mub_plateau_2026-11-09.json", 1),
    ("poloniex_manual_2026_11_25/statement.json", 1),
    ("restart_filled_2026-12-04/deal_DOS.json", 2),
    ("sigma_windows_2026-11-16/deals_sell_on_cex.jsonl", 98),
    ("tradoor_return_2026_11_22/amounts.json", 1),
];

/// Имена полей, которые решение 770 добавило в записи.
const NEW: [&str; 16] = [
    "buy_cash", "sell_cash", "cash", "raw", "client_id", "cash_net", "cur", "no", "unasked", "cost", "swaps", "rest",
    "more", "base_off", "priors", "swapped",
];

fn read(file: &str) -> String {
    let path = format!("{}/tests/data/{file}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Все направления записи: объекты с монетой и обеими площадками.
fn directions<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(o) => {
            if o.get("asset").is_some_and(Value::is_object) && o.contains_key("buy_on") && o.contains_key("sell_on") {
                out.push(v);
            }
            o.values().for_each(|x| directions(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| directions(x, out)),
        _ => {}
    }
}

/// Вид прежней сборки: поля направления и монеты в порядке их объявления до решения 770.
fn before(v: &Value) -> String {
    let asset: Vec<String> = ["ticker", "chain", "bsc_contract"]
        .iter()
        .filter_map(|k| v["asset"].get(k).map(|x| format!("\"{k}\":{x}")))
        .collect();
    format!(r#"{{"asset":{{{}}},"buy_on":{},"sell_on":{}}}"#, asset.join(","), v["buy_on"], v["sell_on"])
}

/// Текст записи без пробелов вне строк.
fn compact(raw: &str) -> String {
    let (mut out, mut inside, mut escaped) = (String::with_capacity(raw.len()), false, false);
    for c in raw.chars() {
        if inside || !c.is_whitespace() {
            out.push(c);
        }
        (inside, escaped) = match (c, inside, escaped) {
            (_, true, true) => (true, false),
            ('\\', true, false) => (true, true),
            ('"', _, false) => (!inside, false),
            _ => (inside, false),
        };
    }
    out
}

/// Прочитать и записать обратно.
fn again<T: DeserializeOwned + Serialize>(text: &str) -> String {
    let v: T = serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"));
    serde_json::to_string(&v).unwrap()
}

#[test]
fn recorded_deals_and_signals_round_trip_byte_for_byte() {
    for (file, want) in RECORDS {
        let raw = read(file);
        let values: Vec<Value> = if file.ends_with(".jsonl") {
            raw.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect()
        } else {
            vec![serde_json::from_str(&raw).unwrap()]
        };
        let mut found = vec![];
        values.iter().for_each(|v| directions(v, &mut found));
        assert_eq!(found.len(), want, "{file}: сколько направлений");
        for v in found {
            let d: Direction = serde_json::from_value(v.clone()).unwrap();
            assert_eq!((&d.buy_cash, &d.sell_cash), (&Cash::Base, &Cash::Base), "{file}");
            assert_eq!(serde_json::to_string(&d).unwrap(), before(v), "{file}");
        }
    }
}

#[test]
fn recorded_deal_keeps_its_bytes() {
    let raw = read("restart_filled_2026-12-04/deal_DOS.json");
    let record = compact(&raw);
    // Плановой прибыли в выписке записи нет (поле обязательное) — на сверяемые части она не влияет.
    let mut value: Value = serde_json::from_str(&raw).unwrap();
    value["plan_profit_usd"] = "0".into();
    let deal: Deal = serde_json::from_value(value).unwrap();
    let part = |name: &str, text: String| {
        assert!(record.contains(&format!("\"{name}\":{text}")), "{name} записан иначе: {text}");
    };
    part("direction", serde_json::to_string(&deal.direction).unwrap());
    part("buy", serde_json::to_string(&deal.buy).unwrap());
    part("usdt_return", serde_json::to_string(&deal.usdt_return).unwrap());
    assert!(!deal.sells.is_empty());
    for s in &deal.sells {
        part("request", serde_json::to_string(&s.request).unwrap());
    }
    // Новых полей в записи сделки одной валюты нет нигде.
    let written = serde_json::to_string(&deal).unwrap();
    for name in NEW {
        assert!(!written.contains(&format!("\"{name}\":")), "в записи появилось поле {name}");
    }
    assert_eq!(again::<Deal>(&written), written);
}

#[test]
fn recorded_fills_and_quotes_keep_their_fields() {
    for file in ["bsc_units_2026_11_24/deal_add_entry.json", "bsc_units_2026_11_24/deal_entry.json"] {
        let v: Value = serde_json::from_str(&read(file)).unwrap();
        let request: TradeRequest = serde_json::from_value(v["buy"]["request"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), v["buy"]["request"], "{file}");
        let fill: TradeResult = serde_json::from_value(v["buy"].clone()).unwrap();
        assert!(fill.request.cash.is_base() && fill.request.client_id.is_none(), "{file}");
    }
    let v: Value = serde_json::from_str(&read("bsc_units_2026_11_24/signal_quotes.json")).unwrap();
    let q: Quote = serde_json::from_value(v["buy_quote"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&q).unwrap(), v["buy_quote"]);
}

#[test]
fn old_pending_reads() {
    // Виды записи «чем найти» прежней сборки: ордер биржи, вывод, транзакция DEX.
    for old in [
        r#"{"symbol":"CAKE-USDT","client_id":"own-1","sent_qty":"10.5","sent_at_s":1766966400,"received":"CAKE"}"#,
        r#"{"client_id":"w-1"}"#,
        r#"{"venue_ref":"0xabc","nonce":7,"parse":{"route":null}}"#,
        "{}",
    ] {
        let p: PendingRef = serde_json::from_str(old).unwrap();
        assert!(p.cash.is_base());
        assert_eq!(serde_json::to_string(&p).unwrap(), old);
    }
}

#[test]
fn old_return_states_keep_their_bytes() {
    for old in [
        r#"{"state":"pending","amount":"300","from":"kucoin","to":"mexc"}"#,
        r#"{"state":"done","amount":"300","credited":"299","from":"kucoin","to":"mexc","sent":"300","fee_usd":"0.1"}"#,
        r#"{"state":"done","amount":"300","credited":"299","from":"kucoin","to":"mexc"}"#,
        r#"{"state":"not_returned","amount":"300","at":"kucoin","why":"нет сети","maybe_sent":false}"#,
        r#"{"state":"retrying","amount":"300","from":"kucoin","to":"mexc","tries":2,"why":"нет сети"}"#,
        r#"{"state":"manual","amount":"300","at":"kucoin","to":"mexc","by":"human","credited":"299"}"#,
    ] {
        assert_eq!(again::<UsdtReturn>(old), old);
    }
}
