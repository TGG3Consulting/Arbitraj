//! Файл: tests/multicur_refusals_single_770.rs
//! Что проверяет: решение 770, П4.2 — у бота без списка валют контекст направления, тексты отказов и план с возвратом выручки байт в байт те же, что у
//! прежней сборки (e529d91cf): снимок tests/data/multicur_770/single/refusals.txt снят этим же тестом на ней. Бот BSC и бот Base, биржи в USDT и в USDC, три
//! вида направлений; сеть валюты закрыта, пропала, устарела, без комиссии; возврат отдельно; валюты бирж разные.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_cases,multicur_guard}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_cases_common;
mod multicur_guard_common;
mod t533_common;

use std::sync::Arc;

use arb::core::costs;
use arb::core::dirctx::DirCtx;
use arb::core::types::Direction;
use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use multicur_cases_common::{BASE, BSC, Desk, X, big, d};
use multicur_guard_common::{same, timeless};
use serde_json::json;
use t533_common::{set, v};

/// Контекст и план словами: отказ — его текст.
async fn told(t: &Desk, way: &Direction) -> String {
    let cx = match DirCtx::build(&t.core, way) {
        Ok(cx) => cx,
        // Возраст записи в секундах от запуска к запуску свой.
        Err(e) => return format!("отказ: {}", e.split(" с > ").next().unwrap().trim_end_matches(|c: char| c.is_ascii_digit())),
    };
    let out = cx.usdt_b.as_ref().map(|i| format!("{} {} {:?} {:?}", i.asset.ticker, i.network, i.withdraw_fee, i.withdraw_min));
    let head = format!("{:?} {:?} вывод {out:?} сети {} {}", cx.quote, cx.usdt, cx.net_a, cx.net_b);
    let plan = match costs::evaluate(&t.core, &cx, d("1000")).await {
        Ok(p) => timeless(&p),
        Err(e) => format!("отказ расчёта: {e}"),
    };
    format!("{head}; {plan}")
}

#[test]
fn single_currency_bsc_same_refusals() {
    big(async {
        let mut rows = vec![];
        for (net, main) in [(BSC, "USDT"), (BSC, "USDC"), (BASE, "USDC"), (BASE, "USDT")] {
            let t = Desk::new(&format!("same-{}-{main}", net.dex), net, main, &[]).await;
            t.price(net.dex, X, net.d, "1.0050");
            t.price("mexc", X, main, "1");
            t.price("bingx", X, main, "1.0100");
            let ways = [(("mexc", main), (net.dex, "")), ((net.dex, ""), ("bingx", main)), (("mexc", main), ("bingx", main))];
            for (buy, sell) in ways {
                let way = t.way(buy, sell);
                let name = format!("{} {main} {} → {}", net.dex, buy.0, sell.0);
                let add = async |rows: &mut Vec<String>, what: &str| rows.push(format!("{name}, {what}: {}", told(&t, &way).await));
                add(&mut rows, "всё открыто").await;
                for id in ["mexc", "bingx"] {
                    t.edit(id, main, |i| (i.deposit_enabled, i.withdraw_enabled) = (false, false));
                    add(&mut rows, &format!("{id} закрыл валюту")).await;
                    t.nets(&["USDT", "USDC", "FDUSD"]);
                    t.edit(id, main, |i| i.withdraw_fee = None);
                    add(&mut rows, &format!("{id} без комиссии вывода")).await;
                    t.edit(id, main, |i| i.updated_at -= chrono::Duration::hours(5));
                    add(&mut rows, &format!("{id} — запись валюты старая")).await;
                    t.nets(&["USDT", "USDC", "FDUSD"]);
                    t.edit(id, main, |i| i.withdraw_min = Some(d("5000")));
                    add(&mut rows, &format!("{id} — минимум вывода 5000")).await;
                    t.edit(id, main, |i| i.network = "ДРУГАЯ".into());
                    add(&mut rows, &format!("{id} без сети валюты")).await;
                    t.nets(&["USDT", "USDC", "FDUSD"]);
                }
                // Список валют — у биржи, которой в направлении нет: ничего не включает.
                t.core.inner.kinds.write().unwrap().push((v("gate"), VenueKind::Cex));
                let gate = || Scope::Venue("gate".into());
                set(&t.core, "venue.quote_asset", gate(), json!("USDT")).await;
                set(&t.core, "venue.quote_list", gate(), json!(["USDT", "USDC"])).await;
                add(&mut rows, "список у третьей биржи").await;
                t.core.inner.deps.settings.set("venue.quote_list", gate(), None, "тест").await.unwrap();
                t.core.inner.kinds.write().unwrap().pop();
                let had = t.core.inner.networks.read().unwrap().clone();
                t.core.inner.networks.write().unwrap().insert(v("bingx"), Arc::new(vec![]));
                add(&mut rows, "справочник bingx пуст").await;
                *t.core.inner.networks.write().unwrap() = had;
                set(&t.core, "usdt_return.mode", Scope::Global, json!("separate")).await;
                add(&mut rows, "возврат отдельно").await;
                set(&t.core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
                let other = if main == "USDT" { "USDC" } else { "USDT" };
                set(&t.core, "venue.quote_asset", Scope::Venue("bingx".into()), json!(other)).await;
                add(&mut rows, "валюты бирж разные").await;
                set(&t.core, "venue.quote_asset", Scope::Venue("bingx".into()), json!(main)).await;
            }
        }
        assert!(rows.iter().filter(|r| r.contains(": отказ: ")).count() > 20 && rows.iter().any(|r| r.contains("profit_usd")));
        same("refusals", &rows);
    });
}
