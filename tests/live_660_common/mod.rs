//! Файл: tests/live_660_common/mod.rs
//! Что делает: решение 660 — общее для тестов на стенде tests/t198_live (настоящий адаптер XT, баланс BTC — из ячейки):
//! ядро с настройками ожидания, сделка в учёте, доля, алерт человеку, круг дорешения с балансом, прочитанным как в
//! сверке, строки журнала. Стенда Gate с записанными ответами баланса нет: суммы инцидента GTAI идут монетой BTC на xt.
//! Кто вызывает: tests/credit_decide_order_660.rs, tests/credit_recover_660.rs, tests/credit_recover_human_660.rs.
//! От чего зависит: arb::core, arb::settings; tests/t198_common, tests/t198_live (модули набора).

#![allow(dead_code)]

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use arb::core::Core;
use arb::core::deal::Deal;
use arb::core::types::VenueId;
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::json;

use crate::t198_live::Stand;

pub const V: &str = "xt";
pub const T: &str = "BTC";

/// Встречи круга — общая память процесса (у бота ядро одно): такие тесты идут по одному.
static ONE: Mutex<()> = Mutex::new(());

pub fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|p| p.into_inner())
}

/// Стенд с балансом `btc`: предел ожидания видимости `wait` мс, опрос 50 мс, предел перевода 10 с.
pub async fn live(name: &str, btc: &str, wait: u64) -> (Core, Stand) {
    let (core, stand) = crate::t198_live::start(&crate::t198_common::dir(name), btc).await;
    let venue = |k: &'static str, v: u64| (k, Scope::Venue(V.into()), json!(v));
    let list = [
        venue("transfer.credit_visible_wait_ms", wait),
        venue("venue.status_poll_ms", 50),
        venue("transfer.max_time_s", 10),
        // Выключенное событие dispatch пишет в журнал (решение 251) — так тест видит уведомление.
        (
            "notify.event.enabled",
            Scope::Event("deal.credit_visible".into()),
            json!(false),
        ),
    ];
    for (k, sc, v) in list {
        let s = &core.inner.deps.settings;
        s.set(k, sc, Some(v), "тест").await.unwrap();
    }
    (core, stand)
}

pub fn mem(core: &Core, id: &str) -> Deal {
    core.inner.deals.lock().unwrap().get(id).cloned().unwrap()
}

/// Подтверждённая доля в учёте; None — ждёт доли.
pub fn share(core: &Core, id: &str) -> Option<Decimal> {
    mem(core, id).credit.unwrap().share
}

/// Круг дорешения с балансом, прочитанным как в сверке.
pub async fn round(core: &Core) {
    let v = VenueId(V.into());
    let gw = core.inner.deps.gw.get(&v).await.unwrap();
    let rows = gw.balances().await.unwrap();
    arb::core::credit_recover::round(core, &v, gw.as_ref(), &rows).await;
}

/// Сделка — в алерт человеку, как у бота. Возвращает: ID алерта.
pub async fn alert(core: &Core, x: &Deal, error: Option<String>) -> String {
    arb::core::ledger::save(core, x).await;
    arb::core::manual::raise_alert(core, x.clone(), None, "тест".into(), error).await;
    alert_of(core, &x.id).unwrap()
}

pub fn alert_of(core: &Core, id: &str) -> Option<String> {
    let m = core.inner.alerts.lock().unwrap();
    let a = m.values().find(|(a, _)| a.deal_id == id);
    a.map(|(a, _)| a.id.clone())
}

/// Сколько строк журнала вида `kind` с текстом `has`.
pub async fn logged(core: &Core, kind: &str, has: &str) -> usize {
    tokio::time::sleep(Duration::from_millis(200)).await;
    let all = core.inner.deps.journal.list(1000, None).await.unwrap();
    let hit = all
        .iter()
        .filter(|e| e.kind == kind && e.message.contains(has));
    hit.count()
}
