//! Файл: tests/multicur_k_stop_770.rs
//! Что проверяет: решение 770, П1.2 (К8) — пара во второй валюте без коэффициента не торгуется, пара к основной — торгует: контекст входа
//! (core/dirctx.rs) у ядра с настоящим BingX, у которого пары обмена нет. Валюта сети — основная: нужен K именно USDC, хотя K у USDT всегда 1.
//! Идущая сделка доводится и без K: её контекст проверку не проходит.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_wired_common, arb::core. Только то, что было до П1.2: на прежней сборке тест красный.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;
mod multicur_registry_common;
mod multicur_wired_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::dirctx::DirCtx;
use arb::core::rebuild::rebuild;
use arb::core::types::{Cash, Direction};
use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use multicur_pairs_common::{BASE, Shop, named, row};
use multicur_registry_common::live::pairs;
use multicur_registry_common::{networks, v};
use multicur_wired_common::{list, until, wired};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Ядро: BingX с парами LINK к обеим валютам и без пары обмена; gate — вторая сторона, пара LINK к основной.
async fn two(test: &str, main: &str, other: &str) -> (Core, Shop) {
    let (core, s) = wired(test, main, vec![row("bingx", "LINK", "USDT"), row("bingx", "LINK", "USDC")]).await;
    let gate = || Scope::Venue("gate".into());
    for (k, x) in [("venue.quote_asset", json!(main)), ("venue.enabled", json!(true)), ("venue.bsc_network", json!("BSC")), ("venue.symbols_stale_s", json!(3600))] {
        s.e.settings.set(k, gate(), Some(x), "тест").await.unwrap();
    }
    s.e.settings.set("cex_cex.untaxed_ok", Scope::Global, Some(json!(true)), "тест").await.unwrap();
    core.inner.kinds.write().unwrap().push((v("gate"), VenueKind::Cex));
    let mut rows = networks()[&v("gate")].to_vec();
    rows.retain(|i| i.asset.ticker == "RWA");
    rows.iter_mut().for_each(|i| i.asset.ticker = "LINK".into());
    core.inner.networks.write().unwrap().insert(v("gate"), Arc::new(rows));
    pairs(&core, "gate", vec![("LINK", BASE)]);
    list(&s, json!([main, other])).await;
    until("стаканы обеих пар", &s, || {
        let m = core.inner.market.read().unwrap();
        [BASE, named(other)].iter().all(|c| arb::core::ask::own_book(&m, &v("bingx"), "LINK", c).is_some())
    })
    .await;
    rebuild(&core).await;
    (core, s)
}

/// Направление gate → bingx, продажа в паре к `cash`.
fn dir(core: &Core, cash: Cash) -> Direction {
    let asset = core.inner.coins.read().unwrap().live.iter().find(|c| c.asset.ticker == "LINK").unwrap().asset.clone();
    Direction { asset, buy_on: v("gate"), sell_on: v("bingx"), buy_cash: BASE, sell_cash: cash }
}

/// Причина отказа контекста входа; пусто — контекст собран.
fn refusal(core: &Core, d: &Direction) -> String {
    DirCtx::build(core, d).err().unwrap_or_default()
}

#[tokio::test]
async fn second_currency_waits_for_k_and_main_does_not() {
    for (main, other) in [("USDC", "USDT"), ("USDT", "USDC")] {
        let (core, s) = two(&format!("k-stop-{main}"), main, other).await;
        let (first, second) = (dir(&core, BASE), dir(&core, named(other)));
        assert_eq!(refusal(&core, &second), format!("нет K для USDC на BingX: LINK/{other} не пересчитать в валюту сети"));
        let base = refusal(&core, &first);
        assert!(!base.contains("нет K") && !base.contains("нет у монеты"), "{main}: {base}");
        // Идущая сделка в той же паре доводится без K.
        let mut x = Deal::new("s1".into(), second.clone(), Value::Null, Decimal::ONE);
        (x.step, x.at, x.qty) = (Step::Selling, v("bingx"), Decimal::from(10));
        let held = DirCtx::build_held(&core, &x).err().unwrap_or_default();
        assert!(!held.contains("нет K") && !held.contains("нет у монеты"), "{main}: {held}");
        // Число человека снимает отказ без перезапуска: дальше обе пары останавливает одно и то же.
        s.set("venue.quote_k", json!(["USDC 0.9998"])).await;
        s.set("venue.quote_k_manual", json!(true)).await;
        until("число человека", &s, || !refusal(&core, &second).contains("нет K")).await;
        assert_eq!(refusal(&core, &second), base, "{main}");
    }
}
