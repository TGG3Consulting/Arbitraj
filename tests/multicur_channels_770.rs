//! Файл: tests/multicur_channels_770.rs
//! Что делает: решение 770, П2.1 — вторая валюта помещается в пределы каналов биржи (проект, 9.2): таблица «сейчас / станет / предел»
//! для MEXC, KuCoin, BingX и настоящий адаптер MEXC — подписок на соединение не больше 30, лишние пары уходят в новые соединения.
//! Числа пар: KuCoin — из записанного справочника; MEXC и BingX — живые справочники 28.12.2026 (таблица 9.2), записи их в
//! репозитории нет. Остальные биржи добавляют пакеты П2.2 и П2.3.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_pairs_common, постоянные адаптеров.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use std::collections::BTreeMap;

use arb::venues::{bingx, kucoin, mexc};
use multicur_pairs_common::{BASE, listing, named, pair, row, shop};
use serde_json::{Value, json};

struct Row {
    venue: &'static str,
    /// Пар к USDT и к USDC.
    pairs: (usize, usize),
    /// Предел тем на соединение, тем на пару, пар в одной теме.
    topics: usize,
    per_pair: usize,
    per_topic: usize,
    /// Предел соединений; None — в документации не указан.
    conns: Option<usize>,
}

impl Row {
    /// Соединений на столько пар, если занять их до предела тем.
    fn conns(&self, pairs: usize) -> usize {
        pairs.div_ceil(self.topics / self.per_pair * self.per_topic)
    }
}

/// Пар к валюте в записанном справочнике KuCoin (торгуются или нет — верхняя граница).
fn kucoin_pairs(quote: &str) -> usize {
    let text = cex_public_common::read("tests/data/cex_samples_2026_11_04/kucoin_symbols_v2.json").unwrap();
    let all: Value = serde_json::from_str(&text).unwrap();
    all["data"].as_array().unwrap().iter().filter(|r| r["quoteCurrency"] == quote).count()
}

#[test]
fn second_currency_fits_channels() {
    let (mexc_max, fast) = (mexc::market::MAX_TOPICS_PER_CONN as usize, mexc::market::TOPICS_PER_FAST_PAIR as usize);
    let rows = [
        Row { venue: "mexc", pairs: (1143, 216), topics: mexc_max, per_pair: fast, per_topic: 1, conns: None },
        Row {
            venue: "kucoin",
            pairs: (kucoin_pairs("USDT"), kucoin_pairs("USDC")),
            topics: kucoin::ws_conn::TOPICS_PER_CONN,
            per_pair: 2,
            per_topic: kucoin::ws_conn::SYMBOLS_PER_TOPIC,
            conns: Some(800),
        },
        Row { venue: "bingx", pairs: (530, 22), topics: bingx::market::MAX_TOPICS_PER_CONN as usize, per_pair: 1, per_topic: 1, conns: None },
    ];
    let got: Vec<_> = rows.iter().map(|r| (r.venue, r.conns(r.pairs.0), r.conns(r.pairs.0 + r.pairs.1))).collect();
    // MEXC — до +15 соединений; у KuCoin и BingX вторая валюта помещается в прежние.
    assert_eq!(got, [("mexc", 77, 91), ("kucoin", 1, 1), ("bingx", 3, 3)]);
    for r in rows {
        assert!(r.conns.is_none_or(|max| r.conns(r.pairs.0 + r.pairs.1) <= max), "{}", r.venue);
    }
}

/// Настоящий адаптер MEXC с быстрым стаканом: 16 пар (8 монет × 2 валюты) — 2 соединения, на каждом не больше 30 подписок.
#[tokio::test]
async fn mexc_second_currency_opens_new_connections() {
    let s = shop("channels", "mexc").await;
    for (k, x) in [
        ("venue.fast_book_interval", json!("100ms")),
        ("venue.fast_book_snapshot_per_sec", json!(1)),
        ("venue.fast_book_snapshot_limit", json!(100)),
        ("venue.ws_symbols_per_conn", json!(30)),
        ("venue.ws_subs_per_sec", json!(1000)),
    ] {
        s.set(k, x).await;
    }
    let coins: Vec<String> = (0..8).map(|i| format!("COIN{i}")).collect();
    let quotes = [("USDT", BASE), ("USDC", named("USDC"))];
    listing(&s.e, "mexc", quotes.iter().flat_map(|(q, _)| coins.iter().map(move |c| row("mexc", c, q))).collect());
    let pairs = quotes.iter().flat_map(|(_, cash)| coins.iter().map(move |c| pair(c, cash.clone()))).collect();
    let (_rx, _, seen) = s.subscribe(pairs, &["USDT", "USDC"]).await;
    assert_eq!(seen.len(), 16);
    let mut by_conn: BTreeMap<usize, usize> = BTreeMap::new();
    for c in s.wait_sent("\"SUBSCRIPTION\"", 32).await {
        *by_conn.entry(c).or_default() += 1;
    }
    let mut counts: Vec<usize> = by_conn.into_values().collect();
    counts.sort();
    assert_eq!(counts, [2, 30]);
}
