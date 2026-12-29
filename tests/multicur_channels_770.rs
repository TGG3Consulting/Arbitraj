//! Файл: tests/multicur_channels_770.rs
//! Что делает: решение 770, П2.1–П2.3, П3.2 — вторая валюта помещается в пределы каналов биржи (проект, 9.2): таблица «сейчас / станет /
//! предел» и настоящие адаптеры: MEXC — подписок на соединение не больше 30, лишние пары уходят в новые соединения; OKX — предел 30
//! соединений на канал относится к каналам счёта, при списке валют к стаканам не применяется, без списка — как раньше.
//! Числа пар: KuCoin и Bybit — из записанных справочников; остальные — живые справочники 28.12.2026 (таблица 9.2): целиком они в
//! репозиторий не кладутся. Phemex — 100 стаканов на биржу: места — по порядку списка ядра (core/subscribe_pairs.rs), пара идущей сделки
//! стакан не теряет, у отрезанной — причина. Ставки — в том же порядке; добавленная валюта стаканов не гасит; нет второй пары — не предупреждение.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_pairs_common, постоянные адаптеров.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use std::collections::BTreeMap;

use arb::gateway::errors::GatewayResult;
use arb::venues::{bingx, kucoin, mexc};
use multicur_pairs_common::{BASE, MULTI, coin, fee_path, listing, live, named, pair, row, shop, symbol};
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

/// Пар к валюте в записанном справочнике Bybit.
fn bybit_pairs(quote: &str) -> usize {
    let all = band_688_common::recorded("tests/data/cex_samples_2026_11_04/bybit_instruments_spot.json");
    all["result"]["list"].as_array().unwrap().iter().filter(|r| r["quoteCoin"] == quote).count()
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
        // Пределы — docs бирж, те же числа в market.rs: Bybit 100 тем, Binance 1024 потока, Bitget 1000 каналов на соединение. У Gate и
        // OKX предела пар на соединение в документации нет — делит настройка venue.ws_symbols_per_conn.
        Row { venue: "bybit", pairs: (bybit_pairs("USDT"), bybit_pairs("USDC")), topics: 100, per_pair: 1, per_topic: 1, conns: None },
        Row { venue: "binance", pairs: (541, 255), topics: 1024, per_pair: 1, per_topic: 1, conns: None },
        Row { venue: "bitget", pairs: (3577, 31), topics: 1000, per_pair: 1, per_topic: 1, conns: None },
    ];
    let got: Vec<_> = rows.iter().map(|r| (r.venue, r.conns(r.pairs.0), r.conns(r.pairs.0 + r.pairs.1))).collect();
    // У HTX, Kraken, Poloniex и XT предел пар на соединение — настройка venue.ws_symbols_per_conn. Phemex: 20 подписок × 5 соединений — 150
    // пар к USDT не помещаются и с одной валютой (phemex_deal_pair_keeps_its_channel).
    assert_eq!((arb::venues::phemex::market::SUBS_PER_CONN * arb::venues::phemex::market::CONNS_MAX) as usize, 100);
    // MEXC — до +14 соединений, Bybit — +1; у остальных вторая валюта помещается в прежние.
    assert_eq!(got, [("mexc", 77, 91), ("kucoin", 1, 1), ("bingx", 3, 3), ("bybit", 4, 5), ("binance", 1, 1), ("bitget", 4, 4)]);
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
    let copy = |c: &str, q: &str| {
        let mut r = row("mexc", "CAKE", q);
        (r["symbol"], r["baseAsset"]) = (json!(format!("{c}{q}")), json!(c));
        r
    };
    listing(&s.e, "mexc", quotes.iter().flat_map(|(q, _)| coins.iter().map(move |c| copy(c, q))).collect());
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

/// OKX с 31 монетой по одной паре на соединение: стаканам нужно 31 соединение.
async fn okx_31(list: bool) -> GatewayResult<()> {
    let s = shop(if list { "okx-list" } else { "okx-one" }, "okx").await;
    s.set("venue.ws_symbols_per_conn", json!(1)).await;
    if list {
        s.set("venue.quote_list", json!(["USDT", "USDC"])).await;
    }
    let coins: Vec<String> = (0..31).map(|i| format!("COIN{i}")).collect();
    let copy = |c: &String| {
        let mut r = row("okx", "LINK", "USDT");
        (r["instId"], r["baseCcy"]) = (json!(format!("{c}-USDT")), json!(c));
        r
    };
    listing(&s.e, "okx", coins.iter().map(copy).collect());
    let (tx, _rx) = tokio::sync::mpsc::channel(256);
    let loaded = if list { vec!["USDT".to_string(), "USDC".to_string()] } else { vec![] };
    s.x.subscribe_market(coins.iter().map(|c| pair(c, BASE)).collect(), loaded, tx).await
}

#[tokio::test]
async fn okx_books_ignore_account_limit() {
    okx_31(true).await.unwrap();
}

#[tokio::test]
async fn okx_single_currency_unchanged() {
    let e = okx_31(false).await.unwrap_err();
    assert!(e.message.contains("31 соединений, а на канал не больше 30"), "{}", e.message);
}

/// Событие пар Phemex: сколько пар и каким не хватило канала.
async fn cut(rx: &mut tokio::sync::mpsc::Receiver<arb::gateway::events::MarketEvent>) -> (usize, Vec<(String, arb::core::types::Cash, String)>) {
    loop {
        if let arb::gateway::events::MarketEvent::SpotPairs { pairs, cut, .. } = rx.recv().await.expect("событие пар") {
            return (pairs.len(), cut);
        }
    }
}

/// Phemex, каналов на 2 стакана: место — по порядку списка ядра, у каждой отрезанной пары причина, и после перечитывания справочника. Идущая
/// сделка в USDC стакан не теряет: уступает монета к основной валюте. Одна валюта — то же правило.
#[tokio::test]
async fn phemex_deal_pair_keeps_its_channel() {
    let s = shop("phemex-cut", "phemex").await;
    for (k, x) in [("venue.ws_max_conns", json!(1)), ("venue.ws_symbols_per_conn", json!(2)), ("venue.symbols_refresh_s", json!(1))] {
        s.set(k, x).await;
    }
    let why = |n: usize| format!("нет места в каналах: {n} из {n}");
    let (swap, main, second) = (pair("USDC", BASE), pair("LINK", BASE), pair("LINK", named("USDC")));
    // Порядок core/subscribe_pairs.rs: пара обмена, пара идущей сделки, основная валюта.
    let both = || vec!["USDC".to_string()];
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    s.x.subscribe_market(vec![swap.clone(), second.clone(), main.clone()], both(), tx).await.unwrap();
    for _ in 0..2 {
        assert_eq!(cut(&mut rx).await, (3, vec![("LINK".to_string(), BASE, why(2))]));
    }
    s.wait_sent("sLINKUSDC", 1).await;
    assert!(!s.sent_with("sUSDCUSDT").is_empty() && s.sent_with("sLINKUSDT").is_empty(), "{:?}", s.sent.lock().unwrap());
    // Сделки нет: вторая пара — последняя и уступает.
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    s.x.subscribe_market(vec![swap.clone(), main.clone(), second], both(), tx).await.unwrap();
    assert_eq!(cut(&mut rx).await, (3, vec![("LINK".to_string(), named("USDC"), why(2))]));
    s.set("venue.ws_symbols_per_conn", json!(1)).await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    s.x.subscribe_market(vec![swap, main], vec![], tx).await.unwrap();
    assert_eq!(cut(&mut rx).await, (2, vec![("LINK".to_string(), BASE, why(1))]));
}

/// К28: ставки спрашиваются в порядке списка ядра — пара обмена, основная валюта, вторая. Биржи, где запрос называет пару.
#[tokio::test]
async fn base_fees_warm_first() {
    let mut named_in_request = vec![];
    for v in MULTI {
        let s = shop("fees-order", v).await;
        let order = [multicur_pairs_common::swap(v), pair(coin(v), BASE), pair(coin(v), named("USDC"))];
        let _rx = s.subscribe(order.to_vec(), &["USDC"]).await;
        let symbols = [("USDC", "USDT"), (coin(v), "USDT"), (coin(v), "USDC")].map(|(a, b)| symbol(v, a, b));
        let asked = || s.e.srv.all(fee_path(v)).join("\n");
        for _ in 0..200 {
            if symbols.iter().all(|x| asked().contains(x.as_str())) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let at: Vec<usize> = symbols.iter().filter_map(|x| asked().find(x.as_str())).collect();
        if at.len() == 3 {
            assert!(at.is_sorted(), "{v}: {}", asked());
            named_in_request.push(v);
        }
    }
    assert!(named_in_request.len() >= 4, "{named_in_request:?}");
}

/// К31: к подписанной паре добавили вторую валюту — ядро не получает «стакан недостоверен» по прежней паре, её кадры идут дальше.
#[tokio::test]
async fn add_currency_keeps_old_book() {
    use arb::gateway::events::MarketEvent;
    for v in MULTI {
        let s = live("add-currency", v).await;
        let main = pair(coin(v), BASE);
        let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
        // Ждёт стаканы монеты во всех этих валютах, в любом порядке.
        let books = async |rx: &mut tokio::sync::mpsc::Receiver<MarketEvent>, mut left: Vec<arb::core::types::Cash>| {
            while !left.is_empty() {
                let e = tokio::time::timeout(std::time::Duration::from_secs(20), rx.recv()).await;
                match e.unwrap_or_else(|_| panic!("{v}: стаканов {left:?} нет")).expect("канал жив") {
                    MarketEvent::Book(b) if b.asset.ticker == coin(v) => left.retain(|c| *c != b.cash),
                    MarketEvent::Invalidated { ticker, cash, .. } => assert!(ticker != coin(v) || !cash.is_base(), "{v}: стакан погас"),
                    _ => {}
                }
            }
        };
        s.x.subscribe_market(vec![main.clone()], vec![], tx.clone()).await.unwrap();
        books(&mut rx, vec![BASE]).await;
        let both = vec![multicur_pairs_common::swap(v), main, pair(coin(v), named("USDC"))];
        s.x.subscribe_market(both, vec!["USDC".into()], tx).await.unwrap();
        books(&mut rx, vec![named("USDC"), BASE]).await;
    }
}

/// Подписка держит все сочетания монет и валют: у биржи нет пары к другой валюте — норма, в журнале одно число уровня Info. О монете без пары
/// к основной валюте — прежнее предупреждение с её именем.
#[tokio::test]
async fn no_second_pair_is_not_a_warning() {
    use arb::storage::journal::Level;
    for v in MULTI {
        let s = shop("no-second-pair", v).await;
        let usdc = |t: &str| pair(t, named("USDC"));
        let pairs = vec![pair(coin(v), BASE), pair("NOPAIR", BASE), usdc(coin(v)), usdc("NOPAIR"), usdc("NOSECOND")];
        let _rx = s.subscribe(pairs, &["USDC"]).await;
        s.e.journal.flushed().await;
        let all = s.e.journal.list(500, None).await.unwrap();
        let lines = |level: Level| -> Vec<&str> { all.iter().filter(|e| e.kind == "venue.subscribe" && e.level == level).map(|e| e.message.as_str()).collect() };
        let (warn, info) = (lines(Level::Warn), lines(Level::Info));
        let main: Vec<_> = warn.iter().filter(|m| m.contains("NOPAIR")).collect();
        assert!(main.len() == 1 && main[0].contains(" для 1 "), "{v}: {warn:?}");
        assert!(!all.iter().any(|e| e.message.contains("NOSECOND") || e.message.contains("NOPAIR/")), "{v}: {warn:?} {info:?}");
        assert!(info.contains(&"подписка: нет торгуемой пары к другой валюте списка у 2 монет"), "{v}: {info:?}");
    }
}

/// Пара обмена подписана в обе стороны, у биржи есть одна — ни слова: основная USDC (пары «USDT к USDC» почти нигде нет) и Poloniex, где пара
/// перевёрнута. Нет ни одной стороны — предупреждение.
#[tokio::test]
async fn one_side_of_swap_is_enough() {
    use arb::storage::journal::Level;
    for v in MULTI {
        for (main, other) in [("USDC", "USDT"), ("USDT", "USDC")] {
            for exists in [true, false] {
                let s = shop(&format!("swap-{main}-{exists}"), v).await;
                s.set("venue.quote_asset", json!(main)).await;
                if !exists {
                    listing(&s.e, v, vec![row(v, coin(v), "USDT"), row(v, coin(v), "USDC")]);
                }
                let pairs = vec![pair(other, BASE), pair(main, named(other)), pair(coin(v), BASE), pair(coin(v), named(other))];
                let _rx = s.subscribe(pairs, &[other]).await;
                s.e.journal.flushed().await;
                let all = s.e.journal.list(500, None).await.unwrap();
                let warn: Vec<_> = all.iter().filter(|e| e.kind == "venue.subscribe" && e.level == Level::Warn).map(|e| e.message.as_str()).collect();
                let want = ["подписка: у биржи нет пары обмена между валютами ни в одну сторону: USDC и USDT"];
                assert_eq!(warn, if exists { &[][..] } else { &want[..] }, "{v}, основная {main}");
                assert!(!all.iter().any(|e| e.message.contains("к другой валюте списка")), "{v}, основная {main}");
            }
        }
    }
}
