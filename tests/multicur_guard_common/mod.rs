//! Файл: tests/multicur_guard_common/mod.rs
//! Что делает: решение 770 — снимки прежней сборки для tests/multicur_guard_770.rs: сверка текста сценария с файлом
//! tests/data/multicur_770/single/<имя>.txt и стенд покупки. Снимки сняты этим же тестом на коммите до решения 770 (4128f5d27 с
//! решением 751): MULTICUR_770_WRITE=1 пишет файлы вместо сверки; на новой сборке так не делать.
//! Кто вызывает: tests/multicur_guard_770.rs. От чего зависит: tests/exec_range_common, buyer.rs, shim.rs.
#![allow(dead_code)]

pub mod buyer;
pub mod dex;
pub mod shim;

use std::sync::Arc;

use arb::core::ticker_index;
use arb::core::types::*;
use arb::gateway::events::MarketEvent;
use arb::gateway::price_band::PriceBandRule;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::deod_661_common::shop::Bids;
use crate::deod_661_common::{COIN, asset, d, pair, v};
use crate::exec_range_common::lane::Lane;
use crate::exec_range_common::{Range, range};
use buyer::{Buyer, Till};

/// Текст без того, что меняется от запуска к запуску: дня, времени суток, миллисекунд, ID сделки и алерта.
pub fn calm(text: &str) -> String {
    // ID алерта — UUID, 36 знаков.
    let mut parts = text.split("(алерт ");
    let first = parts.next().unwrap_or_default().to_string();
    let text = parts.fold(first, |a, b| a + "(алерт <id>" + b.get(36..).unwrap_or(b));
    let s: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < s.len() {
        let start = i > 0 && (s[i - 1].is_ascii_digit() || s[i - 1] == '.');
        if !s[i].is_ascii_digit() || start {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let end = i + s[i..].iter().take_while(|c| c.is_ascii_digit() || matches!(**c, '.' | ':')).count();
        let word: String = s[i..end].iter().collect();
        let tail: String = s[end..].iter().take(3).collect();
        let deal = word.len() >= 17 && !word.contains('.') && tail.starts_with(char::is_uppercase);
        let time = word.matches(':').count() == 2;
        let spent = tail.starts_with(" мс") || tail.starts_with("мс");
        out.push_str(if deal { "<сделка>" } else if time { "<время>" } else if spent { "<n>" } else { &word });
        i = end;
    }
    // День перед временем: «2026-12-29T<время>».
    let mut days = out.split("T<время>").peekable();
    let mut whole = String::new();
    while let Some(d) = days.next() {
        match days.peek() {
            Some(_) => whole = whole + d.get(..d.len().saturating_sub(10)).unwrap_or(d) + "<день>T<время>",
            None => whole.push_str(d),
        }
    }
    whole
}

/// Сверяет строки сценария со снимком прежней сборки.
pub fn same(name: &str, got: &[String]) {
    let got: String = got.iter().map(|l| calm(l) + "\n").collect();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/multicur_770/single");
    let path = format!("{dir}/{name}.txt");
    assert!(got.lines().count() > 1, "{name}: сценарий ничего не показал\n{got}");
    if std::env::var("MULTICUR_770_WRITE").is_ok() {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(&path, &got).unwrap();
        println!("@@{name}\n{got}@@");
        return;
    }
    let was = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}\n{got}"));
    assert_eq!(got, was, "{name}: при одной валюте результат не тот, что у прежней сборки");
}

/// JSON без отметок времени.
pub fn timeless(x: &impl serde::Serialize) -> String {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.retain(|k, _| !matches!(k.as_str(), "at" | "finished_at" | "received_at" | "updated_at" | "started_at"));
                m.values_mut().for_each(strip);
            }
            Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut v = serde_json::to_value(x).unwrap();
    strip(&mut v);
    v.to_string()
}

pub fn levels(rows: &[(&str, &str)]) -> Bids {
    rows.iter().map(|(p, q)| PriceLevel { price: d(p), qty: d(q) }).collect()
}

/// Стенд покупки: bingx продаёт монету (два уровня), poloniex дороже; лимиты и подбор объёма заданы, сделка bingx → poloniex
/// разрешена.
pub struct Desk {
    pub r: Range,
    pub till: Arc<Till>,
}

pub fn way() -> Direction {
    let mut x = crate::deod_661_common::deal("770", "1", "1").direction;
    (x.buy_on, x.sell_on) = (v("bingx"), v("poloniex"));
    x
}

pub async fn desk(name: &str) -> Desk {
    let r = range(&format!("770-{name}"), "0.0095", "poloniex", 1).await;
    r.way.cuts.lock().unwrap().clear();
    let core = r.s.core.clone();
    let till = Arc::new(Till::default());
    *till.asks.lock().unwrap() = levels(&[("0.0080", "6000"), ("0.0081", "500000")]);
    *till.usdt.lock().unwrap() = d("500");
    *till.nets.lock().unwrap() = core.inner.networks.read().unwrap()[&v("bingx")].to_vec();
    *r.s.bingx.0.coin.lock().unwrap() = Decimal::ZERO;
    *r.s.polo.0.bids.lock().unwrap() = levels(&[("0.0095", "9000"), ("0.0094", "500000")]);
    for shop in [&r.s.bingx, &r.s.polo, &r.s.dex] {
        let lane = Lane { shop: shop.clone(), way: r.way.clone() };
        // Счёт у poloniex свой: покупают только на bingx.
        let till = if shop.0.id == "bingx" { till.clone() } else {
            let nets = core.inner.networks.read().unwrap().get(&v(shop.0.id)).map_or(vec![], |n| n.to_vec());
            Arc::new(Till { nets: nets.into(), ..Till::default() })
        };
        core.inner.deps.gw.register(Arc::new(Buyer { lane, till })).await;
    }
    for (name, val) in [
        ("money.min_profit_usd", json!("0.1")), ("money.min_profit_pct", json!("0.1")), ("money.max_per_trade_usd", json!("100")),
        ("money.max_per_coin_usd", json!("1000")), ("money.max_in_transit_usd", json!("1000")), ("risk.max_daily_loss_usd", json!("1000")),
        ("risk.min_bnb_balance", json!("0")), ("risk.auto_resume_check_s", json!(60)),
        ("size.bisect_steps", json!(20)), ("size.grid_points", json!(4)), ("size.refine_steps", json!(4)), ("size.max_evals", json!(200)),
        ("size.tolerance_pct", json!("0.1")), ("log.step_timing", json!(false)), ("usdt_return.mode", json!("separate")),
    ] {
        r.s.set(name, None, val).await;
    }
    for x in ["bingx", "poloniex"] {
        for (name, val) in [
            ("venue.cex_cex", json!(true)), ("profit.liquidity_share_h", json!("0.5")), ("venue.symbols_stale_s", json!(3600)),
            ("venue.networks_poll_ms", json!(60000)), ("risk.max_errors_in_row", json!(100)),
        ] {
            r.s.set(name, Some(x), val).await;
        }
    }
    for (name, val) in [("risk.max_errors_in_row", json!(100)), ("dex.net_currency", json!("USDT")), ("dex.gas_ticker", json!("BNB")),
        ("profit.liquidity_share_h", json!("0.5"))]
    {
        r.s.set(name, Some("bsc_dex"), val).await;
    }
    let a = core.inner.deps.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "стенд", &format!("wallet.{id}.key"), &format!("wallet:{id}"), "тест").await.unwrap();
    a.map_set("bingx", Some(&id), "тест").await.unwrap();
    quiet(&core).await;
    r.settled().await;
    core.inner.risk.lock().unwrap().mode = arb::core::risk::Mode::Running;
    let desk = Desk { r, till };
    desk.market();
    desk.steady();
    desk
}

/// Предпроверка записывает свежие сети и толкает фоновую пересборку справочника, а та стирает монету стенда. Толчки после одной
/// последней пересборки забирают ждущие задачи теста: очередь толчков — по порядку ожидания.
async fn quiet(core: &arb::core::Core) {
    for _ in 0..5000 {
        let c = core.clone();
        tokio::spawn(async move { c.inner.kick_rebuild.notified().await });
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    core.request_rebuild();
}

impl Desk {
    /// Стаканы обеих бирж — в памяти рынка, правила пары — с коридором цены.
    pub fn market(&self) {
        let mut m = self.r.s.core.inner.market.write().unwrap();
        for (shop, asks) in [(&self.r.s.bingx, self.till.asks.lock().unwrap().clone()), (&self.r.s.polo, vec![])] {
            let mut book = shop.full(&asset(), Side::Sell).book;
            book.asks = asks;
            m.apply(MarketEvent::Book(book));
            let mut p = pair(None);
            let reference = "составлено: опорная цена".into();
            p.price_band = Some(Box::new(PriceBandRule { buy_up: Some(d("1.1")), sell_down: Some(d("0.9")), reference, ..Default::default() }));
            let ev = MarketEvent::SpotPairs { venue: v(shop.0.id), tickers: vec![COIN.into()], pairs: vec![p], loaded_at: chrono::Utc::now() };
            m.apply(ev);
        }
    }

    /// Ряд цен продажи на poloniex и bsc_dex — тот же, что у стенда (±0,3 % раз в 10 с), но до часа вперёд: фоновая оценка монеты
    /// не допишет в него цену «сейчас», и σ не зависит от миллисекунд.
    pub fn steady(&self) {
        let last = chrono::Utc::now() + chrono::Duration::hours(1);
        let mut vol = self.r.s.core.inner.vol.lock().unwrap();
        *vol = Default::default();
        for to in ["poloniex", "bsc_dex"] {
            for i in 0..60 {
                let p = if i % 2 == 0 { d("0.0078") } else { d("0.0078234") };
                let t = last - chrono::Duration::seconds(590 - i * 10);
                vol.sample(&v(to), &asset(), Side::Sell, &v("bingx"), p, t, Some(60));
            }
        }
    }

    /// Монета стенда в справочнике ядра с тем же составом, что у registry.
    pub fn known(&self) -> bool {
        let coins = self.r.s.core.inner.coins.read().unwrap();
        ticker_index::find(&self.r.s.core, &coins, &asset()).is_some_and(|c| c.directions().contains(&way()))
    }
}
