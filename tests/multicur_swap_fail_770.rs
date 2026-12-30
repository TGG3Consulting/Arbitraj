//! Файл: tests/multicur_swap_fail_770.rs
//! Что проверяет: решение 770, П6.2, проект 6.5 — отказ на каждом шаге обмена: новый ордер ставит событие, а не таймер, и только после точного отказа; пока его нет,
//! второго ордера нет. Причина видна в записи. Другие сделки идут.
//! Проверка механизма, не запись: биржа и числа составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod t533_common;

use arb::core::cash_return_state::converting::WaitFor;
use arb::core::cash_return_state::{Swap, UsdtReturn};
use arb::core::{Core, cash_swap};
use arb::gateway::errors::ErrorCode;
use multicur_money_common::{d, keep};
use multicur_net_common::big;
use multicur_swap_common::*;
use t533_common::v;

/// Обмен 100 USDC → USDT, деньги на счёте есть.
async fn hundred(name: &str, acts: &[Act]) -> (Core, Bank) {
    let (core, bank) = stand(name).await;
    bank.put("USDC", "100");
    bank.act(acts);
    keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
    cash_swap::start(&core, "a1", &mexc());
    (core, bank)
}

async fn over(core: &Core) {
    until("обмен", core, || back(core, "a1").swap().is_none()).await;
}

fn waits(core: &Core, wait: WaitFor) -> bool {
    matches!(back(core, "a1").swap().map(|c| c.step), Some(Swap::Refused { wait: w, .. }) if w == wait)
}

/// Точный отказ биржи: какого события ждём, и кто его приносит. До него ордер один, после — второй, с новым ID.
#[test]
fn refusal_waits_for_its_event() {
    big(async {
        type Kick = fn(&Core, &Bank);
        let money: Kick = |core, _| core.inner.swaps.money(&v("mexc"), "USDC");
        let all: [(ErrorCode, WaitFor, Kick); 4] = [
            (ErrorCode::InsufficientBalance, WaitFor::Money, money),
            (ErrorCode::PriceOutOfRange, WaitFor::Frame, |_, bank| bank.st().bids = vec![("0.9998", "1000")]),
            (ErrorCode::OrderRejected, WaitFor::Rules, |core, _| core.inner.swaps.pairs()),
            (ErrorCode::InvalidCredentials, WaitFor::Secrets, |core, _| core.secrets_changed()),
        ];
        for (code, wait, kick) in all {
            let (core, bank) = hundred(&format!("770-fail-{code:?}"), &[Act::No { code, unsent: false }]).await;
            until("отказ", &core, || waits(&core, wait)).await;
            a_while().await;
            assert_eq!(bank.sent().len(), 1, "{code:?}: без события ордера нет");
            // Чужое событие не будит.
            core.inner.swaps.money(&v("mexc"), "USDT");
            core.inner.swaps.money(&v("bingx"), "USDC");
            a_while().await;
            assert_eq!(bank.sent().len(), 1, "{code:?}: событие не его");
            kick(&core, &bank);
            over(&core).await;
            let orders = bank.st().orders.clone();
            assert_eq!(orders.len(), 2, "{code:?}");
            assert_ne!(orders[0].1.client_id, orders[1].1.client_id, "{code:?}: новый ID");
        }
    });
}

/// Лимит запросов: повтор — после паузы биржи, сам.
#[test]
fn limit_waits_for_the_pause() {
    big(async {
        let (core, bank) = hundred("770-fail-limit", &[Act::No { code: ErrorCode::RateLimited, unsent: false }]).await;
        over(&core).await;
        assert_eq!(bank.sent().len(), 2);
    });
}

/// Отказ до отправки: ордера не было — новый с новым ID, поиска и человека нет.
#[test]
fn unsent_order_is_placed_again() {
    big(async {
        for code in [ErrorCode::OrderRejected, ErrorCode::Unreachable, ErrorCode::RateLimited] {
            let (core, bank) = hundred(&format!("770-fail-unsent-{code:?}"), &[Act::No { code, unsent: true }]).await;
            over(&core).await;
            let asked = bank.st().asked;
            assert_eq!((bank.sent().len(), asked[0], asked[1]), (1, 0, 0), "{code:?}");
        }
    });
}

/// Неясный ответ и «такой ID уже есть» — не отказ: ордер ищут, второго нет.
#[test]
fn unclear_answer_is_searched() {
    big(async {
        for code in [ErrorCode::DuplicateOrderId, ErrorCode::OutcomeUnknown, ErrorCode::Timeout, ErrorCode::BadResponse, ErrorCode::OrderNotFilled, ErrorCode::Internal] {
            let (core, bank) = hundred(&format!("770-fail-unclear-{code:?}"), &[Act::No { code, unsent: false }]).await;
            until("поиск", &core, || bank.st().asked[1] > 3).await;
            assert_eq!(bank.sent().len(), 1, "{code:?}");
            assert!(matches!(step(&core, "a1"), Swap::Sent { ask: Some(_), .. }), "{code:?}: человек позван");
        }
    });
}

/// Пары у биржи нет — человек; пара остановлена — ждём; справочника ещё нет — ждём молча. Появилась — обмен идёт сам.
#[test]
fn pair_comes_back() {
    big(async {
        for (name, all) in [("gone", vec![]), ("closed", vec![{ let mut p = rules("0.1", "5"); p.api_sell = false; p }])] {
            let (core, bank) = stand(&format!("770-fail-pair-{name}")).await;
            bank.put("USDC", "100");
            pairs(&core, "mexc", all);
            keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
            cash_swap::start(&core, "a1", &mexc());
            until("пары нет", &core, || match step(&core, "a1") {
                Swap::Human { maybe_sent: false, .. } => name == "gone",
                Swap::Refused { wait: WaitFor::Pair, .. } => name == "closed",
                _ => false,
            })
            .await;
            assert_eq!(back(&core, "a1").human().is_some(), name == "gone");
            pairs(&core, "mexc", vec![rules("0.1", "5")]);
            over(&core).await;
            assert_eq!(bank.sent().len(), 1, "{name}");
        }
    });
}

/// Сумма меньше минимума ордера: биржу не спрашивают; правила сменились — обмен прошёл.
#[test]
fn small_sum_waits_for_the_rules() {
    big(async {
        let (core, bank) = stand("770-fail-small").await;
        bank.put("USDC", "100");
        pairs(&core, "mexc", vec![rules("0.1", "500")]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("мало", &core, || waits(&core, WaitFor::Rules)).await;
        assert_eq!((bank.sent().len(), bank.st().asked[2]), (0, 0));
        pairs(&core, "mexc", vec![rules("0.1", "5")]);
        over(&core).await;
    });
}

/// Ноль исполнения и нехватка глубины — не отказ: новый ордер без настроек повтора возврата.
#[test]
fn zero_fill_tries_again_without_settings() {
    big(async {
        let (core, bank) = hundred("770-fail-zero", &[Act::Part("0"), Act::Part("0")]).await;
        over(&core).await;
        assert_eq!(bank.sent(), [d("100"); 3]);
    });
}

/// Обмен одной сделки ждёт — обмен другой валюты и другой биржи идёт.
#[test]
fn other_deals_go_on() {
    big(async {
        let (core, bank) = hundred("770-fail-others", &[Act::Lost { placed: false }]).await;
        bank.put("USDT", "50");
        until("ордер ушёл", &core, || bank.sent().len() == 1).await;
        keep(&core, &[sold("b2", change("USDT", "USDC", "50", "mexc", ready()))]).await;
        cash_swap::start(&core, "b2", &mexc());
        until("другая", &core, || matches!(back(&core, "b2"), UsdtReturn::Done { .. })).await;
        assert!(matches!(step(&core, "a1"), Swap::Sent { .. }));
    });
}
