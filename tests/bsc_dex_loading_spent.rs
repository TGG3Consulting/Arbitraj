//! Файл: tests/bsc_dex_loading_spent.rs
//! Что делает: живой бот 29.11.2026 (base_dex, сборка f9c83908): 137 направлений Base 15 минут висели «налоги не
//! проверены: пулы монеты ещё загружаются», а пулы этих монет (QuickSwap V4, Nami, Treble, Carbon) не проходили
//! проверку формы с «неудач подряд 8–9» при dex.pool_load_retries = 5.
//! Проверяется:
//! (1) пул, исчерпавший dex.pool_load_retries по отметке неудач решения 339 (pools/load_spent.rs), больше не
//!   «загружается» (pools/loading.rs pending, reading, список ядру PoolsLoading), хотя он всё ещё в списке и на паузе
//!   повтора (повтор идёт дальше — пул может починиться); до предела — по-прежнему «загружается»;
//! (2) «застрявший» (ждёт незаданную настройку) монету в pending не держит — причина с именем настройки (awaiting,
//!   rest_15 29.11.2026); сводку первого прохода не держит, как раньше;
//! (3) без dex.pool_load_retries исчерпанных нет (как раньше);
//! (4) уточнение решения 63: монета с прочитанным пулом для пробы (check/tax_deep.rs has_deep) проверяется сразу, даже
//!   если другой её пул ещё загружается (check/tax_wait.rs loading_holds, due).
//! Пул — живая запись AAVE Uniswap V3 0x8e3ecc0b… (tests/data/depth_2026-10-25, tests/depth_common); второй
//! «загружающийся» пул монеты — ключ по адресу пула CAKE из записи GeckoTerminal 2026-10-24 (как в
//! tests/bsc_dex_tax_wait.rs; узел не спрашивается). Текст и код причины — из живого журнала 29.11.2026
//! (pools/quickswap_plugin.rs: InvalidAddress).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/native_common, tests/depth_common, arb::venues::bsc_dex::{parts, pools::{loading, load_spent,
//! pool_fail, discover}, check::{tax_wait, tax_deep, tax_pass}}.

mod depth_common;
mod native_common;

use std::time::Instant;

use alloy_primitives::Address;
use serde_json::json;
use tokio::sync::mpsc;

use arb::core::types::PoolRef;
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::tax_deep::has_deep;
use arb::venues::bsc_dex::check::tax_pass::Why;
use arb::venues::bsc_dex::check::tax_wait::{due, due_now, loading_holds};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::load_spent;
use arb::venues::bsc_dex::pools::registry::Entry;

use depth_common::{aave_v3, rec};

/// Причина из живого журнала 29.11.2026 (quickswap-v4-base).
const WHY: (Option<ErrorCode>, &str) = (
    Some(ErrorCode::InvalidAddress),
    "QuickSwap: изменился реестр, плагин пула или реализация beacon",
);

/// Найденный пул монеты записи `e` по ссылке `r`.
fn found(e: &Entry, r: PoolRef) -> Found {
    Found {
        family: e.family,
        reference: r,
        token0: e.pool.token0,
        token1: e.pool.token1,
        coin: e.coin,
        fee_pips: None,
        tick_spacing: None,
        bin_step: None,
        key: None,
        hooks: None,
    }
}

/// Окружение пачки с dex.pool_load_retries = `retries` (None — не задана).
async fn pools(tag: &str, retries: Option<u64>) -> (Pools, mpsc::Receiver<MarketEvent>) {
    let ctx = native_common::ctx(tag).await;
    if let Some(n) = retries {
        ctx.settings
            .set(
                "dex.pool_load_retries",
                Scope::Venue("bsc_dex".into()),
                Some(json!(n)),
                "тест",
            )
            .await
            .unwrap();
    }
    let p = Parts::new(ctx);
    let (tx, rx) = mpsc::channel(64);
    (p.pools(tx), rx)
}

/// Неудача чтения пула `n` раз (отметка решения 339: пауза 1 с, потолок 60 с).
fn fail(p: &Pools, r: &PoolRef, n: usize, at: Instant) {
    for _ in 0..n {
        p.reg.fails().record(r, WHY, 1_000, 60_000, at);
    }
}

/// Последний список «загружается», отправленный ядру. Ошибок нет (нет — None).
fn last_loading(rx: &mut mpsc::Receiver<MarketEvent>) -> Option<Vec<Address>> {
    let mut last = None;
    while let Ok(ev) = rx.try_recv() {
        if let MarketEvent::PoolsLoading { coins, .. } = ev {
            last = Some(coins);
        }
    }
    last
}

#[tokio::test]
async fn spent_pool_is_not_loading_but_retry_goes_on() {
    let (p, mut rx) = pools("loading-spent", Some(5)).await;
    let (e, _, _) = aave_v3(&rec());
    let f = found(&e, e.pool.reference.clone());
    let r = f.reference.clone();
    p.loading.add([&f]);
    p.loading.publish(&p).await;
    assert_eq!(last_loading(&mut rx), Some(vec![e.coin]));
    let t0 = Instant::now();
    // Первое чтение + 4 повтора — попытки ещё есть: «загружается».
    fail(&p, &r, 5, t0);
    assert!(!load_spent::spent(&p, &r));
    assert_eq!(p.loading.pending(&p, e.coin), 1);
    assert!(p.loading.reading(&p));
    // Пятый повтор не прочитал — dex.pool_load_retries исчерпаны: «недостоверен», а не «загружается», хотя пул ещё в
    // списке (reload.rs retry его не читал — пауза; admit.rs — принят на паузе после переподключения).
    fail(&p, &r, 1, t0);
    assert!(load_spent::spent(&p, &r));
    assert_eq!(p.loading.pending(&p, e.coin), 0, "монету не держит");
    assert!(!p.loading.reading(&p), "сводку первого прохода не держит");
    assert!(!p.loading.stuck_only(&p, e.coin));
    p.loading.publish(&p).await;
    assert_eq!(last_loading(&mut rx), Some(vec![]), "ядру — пусто");
    // Повтор с растущей паузой идёт дальше: отметка на месте, пул на паузе.
    assert!(!p.reg.fails().due(&r, t0));
    // «Застрял» (ждёт незаданную настройку, rest_15 29.11.2026): монету в pending не держит — у неё причина с именем
    // настройки и пулом (awaiting); сводку первого прохода не держит (stuck_only), как раньше.
    p.loading
        .stuck(&p, &r, Some("dex.pool_load_retries".into()));
    assert_eq!(p.loading.pending(&p, e.coin), 0);
    assert_eq!(
        p.loading.awaiting(&p, e.coin),
        Some((r.clone(), "dex.pool_load_retries".to_string()))
    );
    assert!(p.loading.stuck_only(&p, e.coin));
    assert!(!p.loading.reading(&p));
    p.loading.stuck(&p, &r, None);
    // Прочитался (registry.rs put снимает отметку, reload.rs — done) — из списка.
    p.reg.fails().clear(&r);
    p.loading.done(&r);
    assert_eq!(p.loading.pending(&p, e.coin), 0);
}

#[tokio::test]
async fn without_retries_setting_nothing_is_spent() {
    let (p, _rx) = pools("loading-spent-unset", None).await;
    let (e, _, _) = aave_v3(&rec());
    let f = found(&e, e.pool.reference.clone());
    p.loading.add([&f]);
    fail(&p, &f.reference, 10, Instant::now());
    assert!(!load_spent::spent(&p, &f.reference));
    assert_eq!(p.loading.pending(&p, e.coin), 1, "как раньше");
}

#[tokio::test]
async fn coin_with_probe_pool_does_not_wait_slow_pools() {
    let (p, _rx) = pools("loading-deep", Some(5)).await;
    let (e, _, _) = aave_v3(&rec());
    let coin = e.coin;
    let slow = PoolRef::Contract(
        "0x0ed7e52944161450477ee417de9cd3a859b14fd0"
            .parse()
            .unwrap(),
    );
    p.loading.add([&found(&e, slow)]);
    let waiting = vec![(coin, "AAVE".to_string(), Why::Loading)];
    let pending = |a: Address| p.loading.pending(&p, a);
    let deep = |a: Address| has_deep(&p, &a);
    // Пула для пробы нет, пул монеты грузится — ждёт.
    assert!(loading_holds(pending(coin), || deep(coin)));
    assert!(due_now(&waiting, pending, deep).is_empty());
    // Прочитан достоверный пул монеты, годный для пробы, — второй её пул ещё грузится, но монета проверяется сразу.
    p.reg.put(e);
    assert_eq!(pending(coin), 1);
    assert!(!loading_holds(pending(coin), || deep(coin)));
    assert_eq!(
        due(&waiting, false, pending, deep),
        vec![(coin, "AAVE".to_string())]
    );
    // Пулов в загрузке нет — как раньше, has_deep не спрашивается.
    assert!(!loading_holds(0, || -> bool {
        panic!("не спрашивается")
    }));
}
