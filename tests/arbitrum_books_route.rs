//! Файл: tests/arbitrum_books_route.rs
//! Что делает: решение 585 ч. 4 (группа 1, критика 23.12) — сторож пути видов книг ончейн: проба и сделка идут только
//! шагом BALANCER исполнителя. tradable = да при fork = да уводит пробу в роутер форка V2 (check/probe.rs part), а вид
//! без исключения в v2_pair_quote::kind_on — сверку в обмен V2-пары; обе ошибки уже были (3e212be55, aeb882930).
//! Это сторож маршрута по таблице видов, а не сквозной тест до допуска (его ещё нет — docs/TASKS.md).
//! Кто вызывает: cargo test. От чего зависит: pools/families.rs, quote/v2_pair_quote.rs. Моков нет.
use arb::venues::bsc_dex::pools::{exec_kind::ExecKind, families};
use arb::venues::bsc_dex::quote::v2_pair_quote;

#[test]
fn book_kinds_go_only_through_the_executor_module() {
    for kind in ["clober_v1_module", "lighter_v1_module", "mangrove_module"] {
        let f = families::make(kind, kind).expect("вид есть в коде");
        assert!(f.graphable && !f.tradable && f.fork, "{kind}: spec не (да, нет, да)");
        assert_eq!(f.executor_kind, Some(ExecKind::Balancer), "{kind}: шаг исполнителя");
        assert!(!v2_pair_quote::kind_on(f), "{kind}: сверка ушла в обмен V2-пары");
    }
}
