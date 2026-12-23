//! Файл: tests/dexdex_uni_grade_606.rs
//! Что делает: решение 606 — оценка сторон в отборе кругов вселенной (quote/cycle_uni_grade.rs, cycle_wait.rs due) на
//! НАСТОЯЩИХ записях шести пулов BSC двух блоков (routes_2026-10-29 и routes_2026-10-30; route_common), настоящий проход
//! cycle_scan_uni.rs scan, база USDT, dex_dex.max_cycles = 1 (одно место на базу):
//! - лучший круг занимает место; его сторона снята сверкой с квотером — место получает следующий годный круг (раньше
//!   проход оставался без сигнала); число плохих и причина — в итоге прохода;
//! - сторона снова годна — круг возвращается следующим проходом, хотя пулы не менялись (перебора нет);
//! - сторона без сверки (ждёт) — круг после годных, в памяти остаётся;
//! - 606-1: список проверок (pools/universe_select.rs pick) — плохих нет: ровно прежний отбор; лучший круг плохой: он остаётся
//!   в списке и добавляется следующий не плохой. Нагрузка на записи: 4 пула и 4 токена → 5 и 4 (один пул больше);
//! - все стороны годны — сигнал тот же, что без оценки (полный регресс — dexdex_signals_before_after, dexdex_max_cycles).
//!
//! Записи rec579 (бинарник записи решения 579) в проекте ещё нет — ждёт сервера (TASKS).
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, quote::{cycle_scan_uni,
//! cycle_tally}}.

mod route_common;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{graph, universe_select};
use arb::venues::bsc_dex::quote::{cycle_scan_uni, cycle_tally};
use route_common::*;

const GAS: u64 = 1_000_000_000;

/// Рынок записи: база USDT, одно место на базу. Ошибок нет.
async fn market(dir: &str) -> Parts {
    let p = parts_from(dir).await;
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!([format!("{USDT:#x}")])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(1)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(10)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    let zero = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        p.checks.set_coin(CoinCheck {
            venue: VenueId("bsc_dex".into()),
            asset: Asset { chain: None, ticker: n.into(), contract: Some(t) },
            taxes: CheckState::Known(zero.clone()),
            source: "проверка налогов (запись route_common)".into(),
            checked_at: Some(Utc::now()),
            wait: None,
        });
    }
    p.ctx.settings.set("size.refine_steps", Scope::Global, Some(json!(20)), "тест").await.unwrap();
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p
}

/// Проход вселенной: пулы каждого сигнала. Ошибок нет.
async fn scan(p: &Parts) -> Vec<Vec<PoolRef>> {
    let u = p.universe();
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(U256::from(GAS));
    let got = cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
    got.iter().map(|s| s.sig.hops.iter().map(|h| h.pool.clone()).collect()).collect()
}

/// Итог последнего прохода: (плохих кругов, ждущих, пример причины). Ошибок нет.
fn graded(p: &Parts) -> (u64, u64, String) {
    let (text, data) = cycle_tally::last(&p.ctx.venue().0).pop().expect("итог прохода");
    let g = &data["graded"];
    let bad = g["bad"].as_u64().unwrap();
    assert!(text.contains(&format!("со стороной вне допуска {bad} (не в отборе)")), "{text}");
    (bad, g["waiting"].as_u64().unwrap(), g["bad_example"].as_str().unwrap_or_default().to_string())
}

/// Итог сверки обеих сторон пула. Ошибок нет.
fn verdict(p: &Parts, r: &PoolRef, v: Option<Result<(), String>>) {
    p.checks.update_pool(r, |f| (f.quoter.buy, f.quoter.sell) = (v.clone(), v.clone()));
}

#[tokio::test]
async fn bad_side_frees_place_and_comes_back() {
    for dir in ["tests/data/routes_2026-10-29", "tests/data/routes_2026-10-30"] {
        let p = market(dir).await;
        let first = scan(&p).await;
        assert_eq!(first.len(), 1, "{dir}: одно место на базу");
        assert_eq!(graded(&p), (0, 0, String::new()), "{dir}: все стороны записи годны");
        // Пул CAKE–USDT лучшего круга: у записи их два (PancakeSwap и Uniswap), второй круг идёт через другой.
        let pools: [Address; 2] = [CAKE_USDT_PCS, CAKE_USDT_UNI];
        let used = pools.map(PoolRef::Contract).into_iter().find(|r| first[0].contains(r)).expect("пул CAKE–USDT в круге");

        verdict(&p, &used, Some(Err("квотер выше допуска".into())));
        let second = scan(&p).await;
        assert_eq!(second.len(), 1, "{dir}: место получил следующий годный круг");
        assert!(!second[0].contains(&used), "{dir}: {second:?}");
        let (bad, _, why) = graded(&p);
        assert!(bad >= 1 && why.contains("квотер выше допуска"), "{dir}: {bad} {why}");

        verdict(&p, &used, Some(Ok(())));
        assert_eq!(scan(&p).await, first, "{dir}: сторона годна — круг вернулся без изменения пулов");

        verdict(&p, &used, None);
        assert_eq!(scan(&p).await, second, "{dir}: сторона ждёт сверки — круг после годных");
        let (bad, waiting, _) = graded(&p);
        assert!(bad == 0 && waiting >= 1, "{dir}: {bad} {waiting}");

        verdict(&p, &used, Some(Ok(())));
        assert_eq!(scan(&p).await, first, "{dir}: сверка прошла — круг снова первый");
    }
}

#[tokio::test]
async fn check_list_adds_next_good_and_keeps_bad() {
    for dir in ["tests/data/routes_2026-10-29", "tests/data/routes_2026-10-30"] {
        let p = market(dir).await;
        let u = p.universe();
        let pick = async || universe_select::pick(&p.quoting_of(&u, false)).await.expect("отбор проверок");
        let (pools, tokens) = pick().await;
        assert_eq!((pools.len(), tokens.len()), (4, 4), "{dir}: одно место — один круг из четырёх пулов: {pools:?}");
        let both = [CAKE_USDT_PCS, CAKE_USDT_UNI].map(PoolRef::Contract);
        let used = both.iter().find(|r| pools.contains(r)).expect("пул CAKE–USDT в отборе").clone();
        assert!(!both.iter().all(|r| pools.contains(r)), "{dir}: второй круг ниже предела — не проверяется");

        // Сторона ждёт сверки — не плохая: список прежний (её и надо проверить).
        verdict(&p, &used, None);
        assert_eq!(pick().await, (pools.clone(), tokens.clone()), "{dir}");

        verdict(&p, &used, Some(Err("квотер выше допуска".into())));
        let (more, same) = pick().await;
        assert!(more.is_superset(&pools), "{dir}: плохой круг остаётся на перепроверке");
        assert!(both.iter().all(|r| more.contains(r)), "{dir}: добавлен следующий не плохой круг");
        assert_eq!((more.len(), same), (5, tokens), "{dir}: нагрузка — на один пул больше, токены те же");
    }
}
