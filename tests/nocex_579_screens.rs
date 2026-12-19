//! Файл: tests/nocex_579_screens.rs
//! Что делает: решение 579, этап 4 (cc 12, venue_screen.rs) — данные экранов площадки DEX на настоящем Parts
//! (SQLite настроек — route_common::ctx), без узла: вне П (НЕТ / ЖДЁТ / Р) — рыночный реестр (у него нет peer), даже
//! если вселенная создана; в П без вселенной — рыночный; в П со вселенной — реестр вселенной (peer = рыночный реестр,
//! parts_universe.rs universe).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{parts, venue_screen, resubscribe::place}.

mod route_common;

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
