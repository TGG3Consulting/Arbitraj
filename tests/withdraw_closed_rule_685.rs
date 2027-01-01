//! Файл: tests/withdraw_closed_rule_685.rs
//! Что делает: решение 685 — чистое правило «стоит ли ждать» (числа условные, проверка механизма), очередь ждущих и сторож исходников:
//! порядок веток, от которого зависят деньги и который не видно по одному тесту.
//! Кто вызывает: cargo test. От чего зависит: arb::core::{relay_reserve, withdraw_closed*}, исходники src/core (читает как текст).
mod deod_661_common;

use std::time::Duration;

use arb::core::relay_reserve::{Est, Params, wait_worth};
use arb::core::withdraw_closed::{Plan, plan};
use arb::core::withdraw_closed_seat::Seat;
use arb::gateway::contract::WithdrawClosed;
use chrono::Utc;
use deod_661_common::*;
use rust_decimal::Decimal;

/// Оценка цели: выручка 100, σ 0,001/с; запас задан тестом.
fn est(k: &str, reserve: &str) -> Est {
    let p = Params { k: d(k), sigma: d("0.001"), transit_s: d("60"), share: None, c: Decimal::ZERO, keep: Decimal::ONE };
    Est { raw: d("100"), reserve: d(reserve), base: Decimal::ZERO, closure: None, p }
}

/// 400 с: обычный ход 0,001 × 20 × 100 = 2. Лучше на 3 — ждать, ровно на 2 и меньше — нет.
#[test]
fn the_gain_must_beat_the_usual_move() {
    let worth = |here: &str, e: &Est| {
        let (more, usual) = wait_worth(d(here), e, d("400")).unwrap();
        assert_eq!(usual.round_dp(9), d("2"), "ход цены");
        more > usual.round_dp(9)
    };
    let free = est("0", "0");
    assert!(worth("97", &free) && !worth("98", &free) && !worth("99", &free));
    // Порог от k не зависит; разница — зависит: в ней запас цели, который считают с k.
    assert!(worth("96", &est("2", "1")) && !worth("97", &est("2", "1")));
    assert_eq!(wait_worth(d("97"), &free, Decimal::ZERO), Some((d("3"), Decimal::ZERO)), "срок вышел — хода нет");
}

/// Места: наименьшее свободное, у каждой биржи свои, освобождаются при выходе. Открытый вывод ждать не заставляет.
#[test]
fn seats_are_reused_and_an_open_venue_never_waits() {
    big(async {
        let s = stand("685-seats", level("0.0080", "500000")).await;
        let take = |x: &str| Seat::take(&s.core, &v(x));
        let (a, b, c) = (take("bingx"), take("bingx"), take("bingx"));
        assert_eq!((a.place(), b.place(), c.place(), take("poloniex").place()), (0, 1, 2, 0));
        drop(a);
        assert_eq!(take("bingx").place(), 0);
        assert!(matches!(plan(&s.core, &deal(REST, LEFT, "255"), Some(d("1")), &est("0", "0")), Plan::Go));
    });
}

/// Три сделки ждут одну биржу: концы — через шаг адаптера; сделка с назначенным концом ждёт до него же.
#[test]
fn waiting_deals_wake_one_by_one() {
    big(async {
        let s = stand("685-queue", level("0.0080", "500000")).await;
        s.core.inner.deps.gw.register(std::sync::Arc::new(Closed)).await;
        let x = deal(REST, LEFT, "255");
        let (e, now) = (est("0", "0"), Utc::now());
        let mut held = vec![];
        for n in 0..3 {
            let Plan::Wait(seat, end) = plan(&s.core, &x, None, &e) else { panic!("место {n}: не ждёт") };
            let ms = (end - now).num_milliseconds() - n * 1000;
            assert!((300_000..300_900).contains(&ms), "место {n}: {ms}");
            held.push((seat, end));
        }
        let mut same = x.clone();
        same.withdraw_closed = Some(Box::new(arb::core::withdraw_closed::Mark { again: true, until: Some(held[1].1) }));
        let Plan::Wait(_, end) = plan(&s.core, &same, None, &e) else { panic!("срок назначен") };
        assert_eq!(end, held[1].1, "конец не продлевается");
    });
}

/// Биржа с закрытым на 300 с выводом; прочее в тесте не зовут.
struct Closed;

fn unused<T>() -> arb::gateway::errors::GatewayResult<T> {
    use arb::gateway::errors::{ErrorCode, GatewayError};
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

mod closed {
    use arb::core::types::*;
    use arb::gateway::contract::*;
    use arb::gateway::errors::GatewayResult;
    use arb::gateway::events::MarketEvent;
    use rust_decimal::Decimal;
    use tokio::sync::mpsc;

    use super::{Closed, Duration, unused};

    #[async_trait::async_trait]
    impl Venue for Closed {
        fn id(&self) -> VenueId {
            VenueId("bingx".into())
        }
        fn kind(&self) -> VenueKind {
            VenueKind::Cex
        }
        fn withdraw_closed(&self) -> Option<WithdrawClosed> {
            Some(super::term(Duration::from_secs(300)))
        }
        async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
        async fn quote(&self, _: &arb::core::types::Pair, _: Side, _: Decimal) -> GatewayResult<Quote> { unused() }
        async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
        async fn balances(&self) -> GatewayResult<Vec<Balance>> { unused() }
        async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
        async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
        async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
        async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
        async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { unused() }
        async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> { unused() }
        async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
        async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
        async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
        async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
        async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
    }
}

fn term(left: Duration) -> WithdrawClosed {
    WithdrawClosed { left, gap: Duration::from_secs(1) }
}

/// Исходник ядра без комментариев.
fn code(name: &str) -> String {
    let text = std::fs::read_to_string(format!("{}/src/core/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    text.lines().map(|l| l.split("//").next().unwrap_or_default()).collect::<Vec<_>>().join("\n")
}

fn at(s: &str, what: &str) -> usize {
    assert_eq!(s.matches(what).count(), 1, "«{what}» — ровно одно место");
    s.find(what).unwrap()
}

#[test]
fn the_order_of_branches_is_kept() {
    let s = code("relay.rs");
    // Исход неизвестен → 681 → 685 → сверка счетов → закрытие монеты → продажа здесь.
    let steps = [
        "Err(e) if e.outcome_unknown() =>",
        "return_again::allowed(",
        "withdraw_closed::again(",
        "withdraw_recovery::applies(",
        "withdraw_block::close(",
        "withdraw_closed_turn::recover(",
        "relay_here::transfer_failed(",
    ];
    let found: Vec<usize> = steps.iter().map(|x| at(&s, x)).collect();
    assert!(found.is_sorted(), "{found:?}");
    // Ожидание — до сверки соседей 682 и записи «перевод», «здесь» — на том же количестве, что у цели.
    let wait = at(&s, "withdraw_closed_turn::gate(core, &deal, on, (&to, &e), &cap, profit_first)");
    assert!(at(&s, "let on = went.here.or(comparison_here);") < wait);
    assert!(wait < at(&s, "return_again::rival(") && wait < at(&s, "deal.step = Step::Transfer;"));

    let s = code("executor.rs");
    let steps = [
        "return unknown(core, &mut deal, \"перевод\", &e)",
        "withdraw_recovery::start(",
        "withdraw_closed::again(",
        "relay_here::transfer_failed(",
    ];
    let found: Vec<usize> = steps.iter().map(|x| at(&s, x)).collect();
    assert!(found.is_sorted(), "{found:?}");
}

#[test]
fn new_files_name_no_venue_and_stay_small() {
    for file in ["withdraw_closed.rs", "withdraw_closed_wait.rs", "withdraw_closed_ask.rs", "withdraw_closed_seat.rs", "withdraw_closed_turn.rs"] {
        let text = code(file).to_lowercase();
        for x in ["mexc", "gate\"", "bingx", "binance", "bsc_dex", "unwrap()", "settings"] {
            assert!(!text.contains(x), "{file}: {x}");
        }
        let path = format!("{}/src/core/{file}", env!("CARGO_MANIFEST_DIR"));
        assert!(std::fs::read_to_string(path).unwrap().lines().count() <= 200, "{file}");
    }
}
