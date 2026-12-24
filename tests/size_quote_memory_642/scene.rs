//! Файл: tests/size_quote_memory_642/scene.rs
//! Что делает: решение 642 — сцена теста памяти котировок: окружение записи, точка подбора с памятью по пути
//! quote/market_selection.rs, счёт без памяти (часть tests/size_quote_memory_642.rs, вынесено по размеру).
//! Кто вызывает: tests/size_quote_memory_642.rs, inputs.rs.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::quote.

use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::{Mutex, MutexGuard};

use arb::core::types::{Asset, Quote, Side, TokenTaxes};
use arb::gateway::calc_share::{self, Share};
use arb::gateway::errors::GatewayResult;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::routing::{self, Input};
use arb::venues::bsc_dex::quote::size_memory::{self, stamp::Stamp};
use arb::venues::bsc_dex::quote::{Quoting, cpu};

use crate::route_common::{self, CAKE, USDT};

/// Память одна на процесс: тесты — по очереди.
pub static TURN: Mutex<()> = Mutex::const_new(());

pub const SIZES: [&str; 5] = ["10", "100", "1000.5", "5000", "20000"];

pub fn taxes(transfer: u32) -> TokenTaxes {
    TokenTaxes {
        buy_pct: Decimal::ZERO,
        sell_pct: Decimal::ZERO,
        transfer_pct: Decimal::from(transfer),
    }
}

pub fn cake() -> Asset {
    Asset {
        chain: None,
        ticker: "CAKE".into(),
        contract: Some(CAKE),
    }
}

/// Входные данные выбора маршрута (как их собирает quote/mod.rs priced_at).
pub fn input(q: &Quoting, side: Side, qty: &str) -> Input {
    Input {
        asset: cake(),
        side,
        qty: qty.parse().unwrap(),
        coin: CAKE,
        usdt: USDT,
        taxes: taxes(0),
        coin_dec: 18,
        usdt_dec: 18,
        entries: q.reg.by_pair(CAKE, USDT),
        mids: q.mids.active(&q.ctx).into_iter().map(|m| (m, 18)).collect(),
        gas: U256::from(1_000_000_000u64),
        usdt_ticker: "USDT".into(),
        smart: false,
    }
}

/// Котировка текстом без времени (момент счёта — не итог).
pub fn text(r: GatewayResult<Quote>) -> String {
    r.map_or_else(
        |e| format!("ошибка: {}", e.message),
        |q| {
            format!(
                "{:?}",
                Quote {
                    at: Default::default(),
                    ..q
                }
            )
        },
    )
}

/// Счёт без памяти и короба.
pub async fn plain(q: &Quoting, side: Side, qty: &str) -> String {
    text(
        cpu::run(
            &q.ctx,
            Box::pin(routing::run(q.clone(), input(q, side, qty))),
        )
        .await,
    )
}

/// Что меняется по ходу точки: вызов, до отпечатка у счёта, после него.
pub struct Turn<'a> {
    pub call: &'a dyn Fn(&mut Input),
    pub copied: &'a dyn Fn(),
    pub entered: &'a dyn Fn(),
}

pub const CALM: Turn<'static> = Turn {
    call: &|_| {},
    copied: &|| {},
    entered: &|| {},
};

/// Точка подбора с памятью. Возвращает: котировку и взята ли она из памяти.
pub async fn point(
    q: &Quoting,
    side: Side,
    qty: &str,
    share: &Arc<Share>,
    turn: &Turn<'_>,
) -> (String, bool) {
    let before = Arc::new(Stamp::take(q, CAKE).expect("отпечаток собирается"));
    let work = async {
        let mut i = input(q, side, qty);
        (turn.call)(&mut i);
        (turn.copied)();
        let memo = size_memory::enter(q, q, &i, false, false);
        (turn.entered)();
        let known = memo.as_ref().and_then(|m| m.answer());
        let hit = known.is_some();
        let raw = match known {
            Some(a) => Ok(a),
            None => cpu::run(&q.ctx, Box::pin(routing::run(q.clone(), i))).await,
        };
        if let Some(m) = memo {
            m.settle(q, &raw);
        }
        (text(raw), hit)
    };
    calc_share::scope(
        share.clone(),
        size_memory::offered(before, Duration::ZERO, work),
    )
    .await
}

pub fn share() -> Arc<Share> {
    Arc::new(Share::new(false, true))
}

pub async fn set(p: &Parts, scope: Scope, name: &str, v: serde_json::Value) {
    p.ctx
        .settings
        .set(name, scope, Some(v), "тест")
        .await
        .unwrap();
}

/// Окружение записи: режимы маршрута и памяти, канал отправки; очередь тестов.
pub async fn scene(router: &str, memory: &str) -> (Parts, MutexGuard<'static, ()>) {
    let turn = TURN.lock().await;
    let p = route_common::parts().await;
    route_common::channel(&p, "club48", "bundle").await;
    let v = || Scope::Venue("bsc_dex".into());
    set(&p, v(), "dex.router_mode", json!(router)).await;
    set(&p, v(), "dex.swap_mode", json!("direct")).await;
    set(&p, v(), size_memory::SETTING, json!(memory)).await;
    (p, turn)
}

/// Три подбора подряд: последний — из памяти (глубина и граф первого счёта уже на месте).
pub async fn warm(q: &Quoting, side: Side, qty: &str) {
    for _ in 0..3 {
        point(q, side, qty, &share(), &CALM).await;
    }
    assert!(
        point(q, side, qty, &share(), &CALM).await.1,
        "прогретая точка — из памяти"
    );
}
