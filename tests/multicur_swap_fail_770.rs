//! Файл: tests/multicur_swap_fail_770.rs
//! Что проверяет: решение 770, П6.2, проект 6.5 — отказ на каждом шаге обмена: новый ордер ставит событие, а не таймер, и только после точного отказа; пока его нет,
//! второго ордера нет. Причина видна в записи. Другие сделки идут.
//! Проверка механизма, не запись: биржа и числа составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod t533_common;

use std::time::Duration;

use arb::core::cash_return_state::converting::WaitFor;
use arb::core::cash_return_state::{Swap, UsdtReturn};
use arb::core::{Core, cash_swap};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use multicur_money_common::{d, keep};
use multicur_net_common::big;
use multicur_swap_common::*;
use serde_json::json;
use t533_common::{set, v};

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

/// Сколько раз человеку сказано об обмене.
async fn calls(core: &Core) -> usize {
    let log = core.inner.deps.journal.list(1000, None).await.unwrap();
    log.iter().filter(|r| r.kind == "core.usdt_swap" && r.message.contains(" ждёт — ")).count()
}

/// Ноль исполнения — не отказ: следующий ордер — по следующему кадру, без настроек повтора возврата. Второй ноль подряд при той же лучшей цене — уже не на каждый кадр: до
/// другой цены или конца паузы биржи, и человеку сказано один раз.
#[test]
fn zero_fill_tries_again_without_settings() {
    big(async {
        let (core, bank) = stand("770-fail-zero").await;
        set(&core, "venue.rate_limit_pause_ms", Scope::Venue("mexc".into()), json!(1_500)).await;
        bank.put("USDC", "100");
        bank.act(&vec![Act::Part("0"); 5]);
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("второй ноль", &core, || bank.sent().len() == 2).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!((bank.sent().len(), calls(&core).await), (2, 1), "цена та же — кадры новых ордеров не ставят");
        assert!(matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("без исполнения")));
        // Другая лучшая цена: снова два ордера, и опять стоим.
        bank.st().bids = vec![("0.9998", "1000")];
        until("другая цена", &core, || bank.sent().len() == 4).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!((bank.sent().len(), calls(&core).await), (4, 1), "человеку — один раз");
        // Цена стоит, а пауза кончилась: ещё ордер, потом следующая пауза.
        until("конец паузы", &core, || bank.sent().len() == 5).await;
        over(&core).await;
        assert_eq!(bank.sent(), [d("100"); 6]);
    });
}

/// Ордер принят, номер назван, а потом отклонён: ответу «отказ» не верим, спрашиваем биржу. Она подтвердила — ждём того же события, что после прямого отказа.
#[test]
fn refusal_found_by_search_waits_for_its_event() {
    big(async {
        for (code, wait) in [(ErrorCode::OrderRejected, WaitFor::Rules), (ErrorCode::PriceOutOfRange, WaitFor::Frame)] {
            let (core, bank) = stand(&format!("770-fail-found-{code:?}")).await;
            bank.put("USDC", "100");
            bank.act(&[Act::Told(code)]);
            keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
            cash_swap::start(&core, "a1", &mexc());
            until("поиск", &core, || bank.st().asked[1] > 2).await;
            assert!(matches!(step(&core, "a1"), Swap::Sent { .. }), "{code:?}: номер назван — ордер на бирже есть");
            bank.st().verdict = Some(code);
            until("отказ", &core, || waits(&core, wait)).await;
            a_while().await;
            assert_eq!(bank.sent().len(), 1, "{code:?}: без события ордера нет");
            bank.st().verdict = None;
            if code == ErrorCode::OrderRejected {
                core.inner.swaps.pairs();
            } else {
                bank.st().bids = vec![("0.9998", "1000")];
            }
            over(&core).await;
            assert_eq!(bank.sent().len(), 2, "{code:?}");
        }
    });
}

/// Программа упала на ответе биржи: обмен поднимается сам, ордер найден, второго нет.
#[test]
fn crashed_task_goes_on() {
    big(async {
        let (core, bank) = hundred("770-fail-panic", &[Act::Panic]).await;
        over(&core).await;
        assert_eq!((bank.sent().len(), back(&core, "a1").amount()), (1, d("99.99")));
    });
}

/// Пока ордер более поздней сделки шёл, ранняя видела чужие деньги. Биржа ему отказала — ранняя просыпается сама, без события баланса.
#[test]
fn refusal_wakes_the_neighbour() {
    big(async {
        let (core, bank) = stand("770-fail-neighbour").await;
        bank.put("USDC", "100");
        bank.act(&[Act::HangNo(ErrorCode::OrderRejected)]);
        keep(&core, &[sold("1a", change("USDC", "USDT", "100", "bingx", ready())), sold("2b", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "2b", &mexc());
        until("ордер 2b", &core, || bank.sent().len() == 1).await;
        cash_swap::start(&core, "1a", &mexc());
        until("1a ждёт", &core, || matches!(step(&core, "1a"), Swap::Ready { why: Some(w) } if w.contains("свободно"))).await;
        a_while().await;
        bank.open();
        until("1a", &core, || back(&core, "1a").swap().is_none()).await;
        assert_eq!(bank.sent().len(), 2);
    });
}

/// Встречные обмены, обоим «мало денег»: отказ одного другого не будит — ордеров два, а не поток.
#[test]
fn poor_neighbours_do_not_wake_each_other() {
    big(async {
        let (core, bank) = stand("770-fail-counter").await;
        bank.put("USDC", "100");
        bank.put("USDT", "100");
        bank.act(&vec![Act::No { code: ErrorCode::InsufficientBalance, unsent: false }; 50]);
        keep(&core, &[sold("1a", change("USDC", "USDT", "100", "mexc", ready())), sold("2b", change("USDT", "USDC", "100", "mexc", ready()))]).await;
        for id in ["1a", "2b"] {
            cash_swap::start(&core, id, &mexc());
        }
        until("оба", &core, || bank.sent().len() >= 2).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(bank.sent().len(), 2);
    });
}

/// Биржа изменений баланса не присылает: остаток смотрим снова через паузу опроса.
#[test]
fn silent_exchange_is_asked_again() {
    big(async {
        let (core, bank) = stand("770-fail-silent").await;
        set(&core, "venue.balance_events", Scope::Venue("mexc".into()), json!(false)).await;
        keep(&core, &[sold("a1", change("USDC", "USDT", "100", "bingx", ready()))]).await;
        cash_swap::start(&core, "a1", &mexc());
        until("ждёт", &core, || matches!(step(&core, "a1"), Swap::Ready { why: Some(w) } if w.contains("свободно"))).await;
        bank.put("USDC", "100");
        over(&core).await;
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
