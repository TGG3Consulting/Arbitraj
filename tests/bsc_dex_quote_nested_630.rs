//! Файл: tests/bsc_dex_quote_nested_630.rs
//! Что делает: решение 630 — вложенный счёт котировки DEX (проход вселенной внутри своего счёта зовёт котировку обмена
//! выручки, quote/bases_convert.rs → quote/cpu.rs) при ОДНОМ месте на всех (cpu.threads_max = 1; dex.quote_cpu_max = 1)
//! не ждёт второго места: котировка CAKE изнутри счёта та же, что снаружи, место после неё свободно. До 630 внешний
//! счёт ждал вложенного, вложенный — места внешнего: навсегда (по коду; прогоном на старом коде не проверено).
//! Данные — запись маршрута CAKE (tests/data/routes_2026-10-29, route_common). Места — общий статик процесса, поэтому
//! отдельный бинарник. Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::quote::{cpu, routing}, arb::gateway::cpu_budget, tests/route_common.

mod route_common;

use std::time::Duration;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, Quote, Side, TokenTaxes};
use arb::gateway::cpu_budget;
use arb::gateway::errors::GatewayError;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::{Quoting, cpu, routing};

use route_common::{CAKE, USDT};

/// Окружение записи маршрута в режиме графа и предел мест `limit` (настройка, область).
async fn parts(limit: (&str, Scope)) -> Parts {
    let p = route_common::parts().await;
    let v = Scope::Venue("bsc_dex".into());
    for (n, s, val) in [
        ("dex.router_mode", v.clone(), json!("graph")),
        ("dex.swap_mode", v, json!("direct")),
        (limit.0, limit.1, json!(1)),
    ] {
        p.ctx.settings.set(n, s, Some(val), "тест").await.unwrap();
    }
    p
}

/// Выбор маршрута покупки 5 000 CAKE (вход — как у quote/mod.rs).
async fn route(q: Quoting) -> Result<Quote, GatewayError> {
    let entries = q.reg.by_pair(CAKE, USDT).into_iter().filter(|e| e.ticker == "CAKE").collect();
    let mids = q.mids.active(&q.ctx).into_iter().map(|m| (m, 18)).collect();
    let zero = Decimal::ZERO;
    let input = routing::Input {
        asset: Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) },
        side: Side::Buy,
        qty: Decimal::from(5_000),
        coin: CAKE,
        usdt: USDT,
        taxes: TokenTaxes { buy_pct: zero, sell_pct: zero, transfer_pct: zero },
        coin_dec: 18,
        usdt_dec: 18,
        entries,
        mids,
        gas: U256::from(1_000_000_000u64),
        usdt_ticker: "USDT".into(),
        smart: false,
    };
    routing::run(q, input).await
}

/// Обе настройки предела по очереди. Паника — вложенный счёт ждёт или итог другой.
async fn nested_in_both_limits() {
    for limit in [("cpu.threads_max", Scope::Global), ("dex.quote_cpu_max", Scope::Venue("bsc_dex".into()))] {
        let name = limit.0;
        let p = parts(limit).await;
        let q = p.quoting();
        let plain = cpu::run(&q.ctx, Box::pin(route(q.clone()))).await.expect("котировка снаружи");
        let inner = q.clone();
        let pass = Box::pin(async move { cpu::run(&inner.ctx, Box::pin(route(inner.clone()))).await });
        let got = tokio::time::timeout(Duration::from_secs(20), cpu::run(&q.ctx, pass)).await;
        let got = got.unwrap_or_else(|_| panic!("{name} = 1: вложенный счёт ждёт второе место"));
        let got = got.expect("котировка изнутри счёта");
        assert_eq!((got.fillable_qty, got.avg_price), (plain.fillable_qty, plain.avg_price), "{name}");
        assert_eq!(got.route, plain.route, "{name}");
        assert_eq!(cpu_budget::used(), 0, "{name}: место не отдано");
    }
}

/// Свой рантайм, закрытый без ожидания потоков счёта: вечное ожидание — упавший тест, а не повисший прогон.
#[test]
fn nested_quote_needs_no_second_place() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let done = rt.block_on(async { tokio::spawn(nested_in_both_limits()).await });
    rt.shutdown_background();
    done.expect("вложенный счёт");
}
