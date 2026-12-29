//! Файл: tests/exec_range_common/mod.rs
//! Что делает: проверка механизма, не запись — стенд решения 683: монеты лежат на bingx, продажа здесь «выгодна», но биржа
//! снимает каждый ордер с нулём исполнения; вторая площадка — цель перегона. Живое ядро и SQLite — tests/deod_661_common,
//! снятие и перевод — lane.rs, way.rs. Имена площадок — стенда: ядро имени биржи не знает, пометку ошибки ставит тест, как адаптер.
//! Кто вызывает: tests/core_exec_range_{relay,edges,stack}.rs. От чего зависит: arb::core, tests/deod_661_common.
#![allow(dead_code)]

pub mod lane;
pub mod way;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::core::deal::Deal;
use arb::core::types::Side;
use rust_decimal::Decimal;
use serde_json::json;

use crate::deod_661_common::*;
use lane::Lane;
use way::{Cut, Way};

/// Цена здесь: сделка gain() в плюсе.
pub const HERE: &str = "0.0080";
/// Цена цели с запасом лучше, чем здесь.
pub const BETTER: &str = "0.0090";
/// Повторы стенда (stuck.unsent_retries_max, tests/deod_661_common): ордеров до сравнения — первый и столько же повторов.
pub const TRIES: usize = 3;

/// Сделка, счёт и монета у тестов одни, а замок счёта и карта перегонов — общие на процесс: тесты идут по одному.
static ONE: Mutex<()> = Mutex::new(());

/// Тело теста на большом стеке, по одному в процессе.
pub fn alone<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let _turn = ONE.lock().unwrap_or_else(|p| p.into_inner());
    big(body);
}

pub struct Range {
    pub s: Stand,
    pub way: Arc<Way>,
    to: &'static str,
}

/// Стенд: bingx снимает продажи диапазоном исполнения, цель `to` — по цене `there`; `relays` — предел перегонов.
pub async fn range(name: &str, there: &str, to: &'static str, relays: u32) -> Range {
    let s = stand(&format!("683-{name}"), level(HERE, "500000")).await;
    *s.bingx.0.coin.lock().unwrap() = d(LEFT);
    let way = Arc::new(Way::default());
    way.cuts.lock().unwrap().insert("bingx", Cut::Range);
    for shop in [&s.bingx, &s.polo, &s.dex] {
        let lane = Lane { shop: shop.clone(), way: way.clone() };
        s.core.inner.deps.gw.register(Arc::new(lane)).await;
    }
    let target = if to == "poloniex" { &s.polo } else { &s.dex };
    *target.0.bids.lock().unwrap() = level(there, "1000000");
    s.set("stuck.max_relays", None, json!(relays)).await;
    s.set("profit.sigma_window_min", None, json!(60)).await;
    s.set("profit.price_move_k", None, json!("1")).await;
    for (from, to) in [("bingx", to), (to, "bingx")] {
        s.set("venue.status_poll_ms", Some(from), json!(10)).await;
        s.set("transfer.max_time_s", Some(from), json!(60)).await;
        s.set("profit.transit_mode", Some(from), json!("manual")).await;
        s.set("profit.transit_manual_s", Some(from), json!(16)).await;
        calm(&s, from, to);
    }
    let r = Range { s, way, to };
    r.settled().await;
    r
}

/// σ продажи на `to` монет с `from` — ряд цен составлен тестом, как Stand::sigma.
fn calm(s: &Stand, from: &str, to: &str) {
    let now = chrono::Utc::now();
    let mut vol = s.core.inner.vol.lock().unwrap();
    for i in 0..60 {
        let p = if i % 2 == 0 { d("0.0078") } else { d("0.0078234") };
        let t = now - chrono::Duration::seconds(600 - i * 10);
        vol.sample(&v(to), &asset(), &arb::core::types::Cash::Base, Side::Sell, &v(from), p, t, Some(60));
    }
}

impl Range {
    /// Настройки будят фоновую пересборку справочника, она стирает монету стенда: ставим её, пока пересборка не отработала
    /// (как Stand::settled). Звать после каждой смены настроек.
    pub async fn settled(&self) {
        let live = || self.s.core.inner.coins.read().unwrap().live.clone();
        let (mut mine, mut quiet) = (None, 0);
        while quiet < 3 {
            if mine.as_ref().is_some_and(|m| Arc::ptr_eq(m, &live())) {
                quiet += 1;
            } else {
                self.s.coins(true, &["bingx", self.to]);
                (mine, quiet) = (Some(live()), 0);
            }
            self.s.units_known();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Ловушка после последнего ордера перед сравнением (первый и все повторы).
    pub fn after_tries(&self, hook: impl FnOnce() + Send + 'static) {
        for _ in 1..TRIES {
            self.way.on("order bingx", Box::new(|| {}));
        }
        self.way.on("order bingx", Box::new(hook));
    }

    /// Первая продажа сделки до конца цепочки; журнал — в вывод теста (виден при падении). Возвращает: хронологию.
    pub async fn sell(&self, x: Deal) -> Vec<String> {
        arb::core::ledger::save(&self.s.core, &x).await;
        arb::core::sell::sell_or_stuck(&self.s.core, x).await;
        for (kind, text) in self.journal().await {
            println!("{kind} {text}");
        }
        self.s.lines(REST)
    }

    /// Журнал от старых к новым: вид и текст.
    pub async fn journal(&self) -> Vec<(String, String)> {
        let all = self.s.core.inner.deps.journal.list(1000, None).await.unwrap();
        all.into_iter().rev().map(|r| (r.kind, r.message)).collect()
    }

    /// Запрошенные выводы: откуда.
    pub fn sent(&self) -> Vec<&'static str> {
        self.way.sent.lock().unwrap().iter().map(|x| x.0).collect()
    }

    /// Количества ордеров на цели.
    pub fn there(&self) -> Vec<Decimal> {
        let shop = if self.to == "poloniex" { &self.s.polo } else { &self.s.dex };
        shop.0.orders.lock().unwrap().iter().map(|(r, _)| r.qty).collect()
    }
}

/// Сделка в плюсе при продаже здесь: LEFT монет, вложено 200 и затраты 18.
pub fn gain() -> Deal {
    deal(REST, LEFT, "200")
}

/// Сколько дошло до цели.
pub fn landed() -> Decimal {
    d(LEFT) - d("33")
}

pub fn count(t: &[String], what: &str) -> usize {
    t.iter().filter(|l| l.contains(what)).count()
}

/// Строка исчерпания повторов со сравнением площадок.
pub const COMPARED: &str = "один раз сравниваем другие площадки (решение 683)";
