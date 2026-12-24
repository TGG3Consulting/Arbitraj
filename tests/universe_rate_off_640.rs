//! Файл: tests/universe_rate_off_640.rs
//! Что делает: решение 640-б — без курса с шагом всё по-прежнему, а рынок его не видит и с настройкой:
//! 7. шаг не задан — таблица пуста, встречный — token1, обмен «WETH — USDT» переоценивает все зависимые, как раньше; у рыночного окружения
//!    правило не действует при любых настройках, ключ настроек графа тот же;
//! 11. шаг задан, а dex_dex.rate_lost_s, dex.graph_background или закреплённого контракта нет — то же, причина в журнале, одна на причину.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/universe_rate_common (пары r11), arb::venues::bsc_dex::pools.

mod route_common;
mod universe_rate_common;

use serde_json::json;

use arb::venues::bsc_dex::pools::graph_cache::graph_settings;
use arb::venues::bsc_dex::pools::{families, rate_held, universe_sides};
use universe_rate_common::{Scene, USDT, WETH, WETH_USDT, place, scene, set, swap, unset};

/// Курс с шагом не работает: ни правила, ни хабов, ни записи.
fn off(s: &Scene) {
    assert!(rate_held::rule(&s.c).is_none() && universe_sides::hubs(&s.c).is_none());
    let v2 = families::make("uniswap_v2", "uniswap_v2").unwrap();
    assert_eq!(universe_sides::of(&s.c, v2, (WETH, USDT)), (WETH, USDT));
    assert_eq!(universe_sides::of(&s.c, v2, (USDT, WETH)), (USDT, WETH), "встречный — token1");
}

#[tokio::test]
async fn without_the_step_every_swap_recounts_every_dependent_as_before() {
    let s = scene(false).await;
    off(&s);
    let mut w = s.start();
    assert!(s.u.reg.depth().held().table().records.is_empty());
    let weth = s.with_counter(WETH);
    assert!(weth > 1000);
    for bp in [1, 200] {
        swap(&s.u.reg, &WETH_USDT, bp);
        assert_eq!(s.round(&mut w).evaluated.len(), weth + 1);
    }
    assert!(s.u.reg.depth().held().table().records.is_empty());
    assert!(s.u.reg.depth().memory().1 > 0, "память выходов пулов курса — как раньше");
}

#[tokio::test]
async fn the_market_never_uses_the_step() {
    let (with, without) = (place(true).await, place(false).await);
    assert!(rate_held::rule(&with.c).is_some());
    assert!(rate_held::rule(&with.p.ctx).is_none() && rate_held::missing(&with.p.ctx).is_none());
    assert_eq!(graph_settings(&with.p.ctx), graph_settings(&without.p.ctx), "рынок");
    assert_ne!(graph_settings(&with.c), graph_settings(&without.c), "вселенная: шаг — в настройках графа");
}

#[tokio::test]
async fn a_missing_setting_turns_everything_off_and_is_told_once() {
    let s = place(true).await;
    let mut said = None;
    universe_sides::say(&s.c, &mut said).await;
    for (name, back) in [
        (rate_held::LOST, json!(60)),
        ("dex.graph_background", json!(true)),
        ("dex.settlement_contract", json!(format!("{USDT:?}"))),
    ] {
        assert!(rate_held::rule(&s.c).is_some(), "перед {name}");
        unset(&s.p, name).await;
        assert_eq!(rate_held::missing(&s.c), Some(name));
        off(&s);
        for _ in 0..3 {
            universe_sides::say(&s.c, &mut said).await;
        }
        set(&s.p, name, back).await;
        universe_sides::say(&s.c, &mut said).await;
    }
    s.p.ctx.journal.flushed().await;
    let all = s.p.ctx.journal.list(1000, None).await.unwrap();
    let told: Vec<&String> = all.iter().map(|e| &e.message).filter(|m| m.contains("курс с шагом не работает")).collect();
    assert_eq!(told.len(), 3, "{told:?}");
    assert!(told.iter().any(|m| m.contains(rate_held::LOST)) && told.iter().any(|m| m.contains("dex.graph_background")));
}
