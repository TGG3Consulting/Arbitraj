//! Файл: tests/nocex_579_screens.rs
//! Что делает: решение 579, этап 4 (cc 12, venue_screen.rs) — данные экранов площадки DEX на настоящем Parts
//! (SQLite настроек — route_common::ctx; пулы — запись routes_2026-10-29 через route_common::parts), без узла:
//! вне П (НЕТ / ЖДЁТ / Р) — рыночный реестр (у него нет peer), даже если вселенная создана; в П без вселенной —
//! рыночный; в П со вселенной — реестр вселенной (peer = рыночный реестр, parts_universe.rs universe). «Пересобрать
//! граф» в П: dex.graph_background не «да» — NotConfigured; вселенной нет или её владелец графа не запущен —
//! VenueNotConnected; запущен — запрос полной пересборки уходит графу ВСЕЛЕННОЙ, граф рынка не трогается. Классы шага
//! исполнителя в П — сводка pass_view на реестре вселенной (засеянном записанными пулами рынка).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx, parts), arb::venues::bsc_dex::{parts, venue_screen, resubscribe::place,
//! exec::executor::pass_view}.

mod route_common;

use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::pass_view;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::resubscribe::place::Mode;

#[tokio::test]
async fn screens_use_universe_only_in_p() {
    let p = Parts::new(route_common::ctx().await);
    p.place.set(Mode::P);
    assert!(p.screen().0.peer().is_none(), "П без вселенной — рыночный реестр");
    let _u = p.universe();
    for m in [Mode::No, Mode::Wait, Mode::R] {
        p.place.set(m);
        assert!(p.screen().0.peer().is_none(), "{m:?}: рыночный реестр");
    }
    p.place.set(Mode::P);
    assert!(p.screen().0.peer().is_some(), "П со вселенной — реестр вселенной");
}

#[tokio::test]
async fn rebuild_in_p_goes_to_universe_graph() {
    let p = route_common::parts().await;
    p.place.set(Mode::P);
    let e = p.graph_rebuild_place("тест").expect_err("dex.graph_background не задана");
    assert_eq!(e.code, ErrorCode::NotConfigured);
    let s = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set("dex.graph_background", s, Some(serde_json::json!(true)), "тест").await.unwrap();
    let e = p.graph_rebuild_place("тест").expect_err("вселенной нет");
    assert_eq!(e.code, ErrorCode::VenueNotConnected);
    let u = p.universe();
    let e = p.graph_rebuild_place("тест").expect_err("владельца графа вселенной нет");
    assert_eq!(e.code, ErrorCode::VenueNotConnected);
    assert!(u.reg.graph_cache().bg().start_once());
    p.graph_rebuild_place("тест").unwrap();
    let asked = u.reg.graph_cache().bg().take_full().expect("запрос графу вселенной");
    assert!(asked.contains("граф вселенной"), "{asked}");
    assert!(p.registry.graph_cache().bg().take_full().is_none(), "граф рынка не трогается");
}

#[tokio::test]
async fn executor_classes_in_p_use_universe_pools() {
    let p = route_common::parts().await;
    let u = p.universe();
    p.place.set(Mode::P);
    assert!(u.reg.peer().is_some_and(|m| !m.refs().is_empty()), "вселенная засеяна записанными пулами рынка");
    assert_eq!(p.executor_classes_place(), pass_view::proofs(&p.ctx, &u.reg));
}
