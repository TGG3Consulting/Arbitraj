//! Файл: tests/core_fact_spot_only_618.rs
//! Что проверяет: решение 618 (К16) — факт счёта сделки (remain_read.rs), слепок USDT площадки (drawdown_fact.rs) и снятие
//! паузы «баланс не читается» (fact_pause.rs) спрашивают у биржи ТОЛЬКО торговый счёт. Стенд tests/t198_live — настоящий
//! адаптер XT; адреса фьючерсов заданы на тот же стенд, поэтому лишний запрос был бы виден (Stand.other).
//! Контроль: панель «Балансы» (account_balances) фьючерсы спрашивает.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{remain_read, drawdown_fact, fact_pause}, tests/t198_common, tests/t198_live.

mod t198_common;
mod t198_live;

use arb::core::auto_pause::Kind;
use arb::core::drawdown_fact::{Place, usdt};
use arb::core::types::VenueId;
use arb::core::{fact_pause, remain_read};
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use t198_common::{credited, d};
use t198_live::{Hit, big, start};

#[test]
fn only_the_trading_account_is_asked() {
    big(async {
        let (core, stand) = start(&t198_common::dir("spot-618"), "1.5").await;
        let url = {
            let s = &core.inner.deps.settings;
            let at = arb::settings::read::At {
                venue: Some("xt"),
                coin: None,
            };
            s.text("venue.rest_url", at).unwrap()
        };
        for n in ["venue.futures_rest_url", "venue.futures_coin_rest_url"] {
            let scope = Scope::Venue("xt".into());
            let s = &core.inner.deps.settings;
            s.set(n, scope, Some(json!(url)), "тест").await.unwrap();
        }
        let v = VenueId("xt".into());
        let reads = || {
            let hits = stand.hits.lock().unwrap();
            hits.iter().filter(|h| h.0 == Hit::Balance).count()
        };
        let extra = || stand.other.lock().unwrap().clone();

        // Факт сделки: один запрос, сумма — с торгового счёта.
        let mut a = credited("S618", "xt", d("1"));
        a.direction.asset.ticker = "BTC".into();
        arb::core::ledger::save(&core, &a).await;
        let (fact, _) = remain_read::read(&core, &a).await;
        assert_eq!(fact, Ok(d("1.5")));
        assert_eq!((reads(), extra()), (1, vec![]));

        // Слепок USDT площадки покупки: строки USDT нет — ноль, лишних запросов нет.
        let place = Place {
            venue: v.clone(),
            acc: None,
            dex: false,
            others: vec![],
        };
        assert_eq!(usdt(&core, &place).await, Ok(Decimal::ZERO));
        assert_eq!((reads(), extra()), (2, vec![]));

        // Пауза «баланс не читается» снимается тем же запросом.
        fact_pause::set(&core, &v, "проверка").await;
        assert_eq!(core.control().venue_auto[&v].kind, Kind::NoFact);
        fact_pause::recheck_venue(&core, &v).await;
        assert!(!core.control().venue_paused.contains_key(&v));
        assert_eq!((reads(), extra()), (3, vec![]));

        // Контроль: панель спрашивает и фьючерсы.
        let gw = core.inner.deps.gw.get(&v).await.unwrap();
        gw.account_balances().await.unwrap();
        assert!(
            extra().iter().any(|p| p.contains("/future/")),
            "{:?}",
            extra()
        );
    });
}
