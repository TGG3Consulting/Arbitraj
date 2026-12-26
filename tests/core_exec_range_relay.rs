//! Файл: tests/core_exec_range_relay.rs
//! Что делает: проверка механизма, составлено по документации — решение 683 на живом ядре (стенд tests/exec_range_common):
//! биржа снимает продажу диапазоном исполнения с нулём, повторы исчерпаны — один раз сравниваются другие площадки. Едем, только
//! если там с запасом лучше и убыток не выше порога; иначе, без условий или без пометки — путь прежний.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, sell_unsent, relay), tests/exec_range_common.
mod deod_661_common;
mod exec_range_common;

use arb::core::deal::{Deal, Step};
use arb::core::sell::{BUTTON, market};
use deod_661_common::*;
use exec_range_common::lane::CUT;
use exec_range_common::way::Cut;
use exec_range_common::*;
use serde_json::json;

/// Здесь выгодно, но не исполняется; там лучше: ровно один вывод и одна продажа на цели.
#[test]
fn a_better_venue_gets_the_coins_once() {
    alone(async {
        let r = range("better", BETTER, "poloniex", 1).await;
        let t = r.sell(gain()).await;
        assert_eq!((r.s.orders().len(), r.sent()), (TRIES, vec!["bingx"]), "{t:#?}");
        assert_eq!(r.there(), vec![landed()], "{t:#?}");
        let x = r.s.saved(REST);
        assert_eq!((x.step, x.relays, x.at), (Step::Closed, 1, v("poloniex")), "{t:#?}");
        assert_eq!(count(&t, COMPARED), 1, "{t:#?}");
        assert_eq!(count(&t, "продажа здесь по порогу"), 0, "{t:#?}");
    });
}

/// Цель сравнили, но она хуже цены здесь: вывода нет, ещё одна продажа здесь — и человек.
#[test]
fn a_worse_venue_means_one_more_try_here_and_a_human() {
    alone(async {
        let r = range("worse", "0.0078", "poloniex", 1).await;
        let t = r.sell(gain()).await;
        assert_eq!((r.s.orders().len(), r.sent(), r.there()), (TRIES + 1, vec![], vec![]), "{t:#?}");
        assert_eq!((r.s.saved(REST).step, count(&t, COMPARED)), (Step::WaitingHuman, 1), "{t:#?}");
        let said = r.journal().await;
        let seen = |kind: &str, what: &str| said.iter().filter(|l| l.0 == kind && l.1.contains(what)).count();
        assert_eq!(seen("core.relay", "на poloniex: ожидается"), 1, "{said:#?}");
        assert_eq!(seen("core.sell_unsent_exhausted", "повторы исчерпаны"), 1, "{said:#?}");
    });
}

/// К сравнению цена здесь упала. Цель лучше, но убыток на ней выше порога — не едем, решает человек. У остатка после проданной
/// части порог — от его себестоимости: сделка целиком на той же цене цели была бы в плюсе.
#[test]
fn a_better_venue_over_the_loss_limit_is_dropped() {
    alone(async {
        for (name, x, first, then, there) in [
            ("loss", gain(), HERE, "0.0040", "0.0050"),
            ("rest-loss", tail(), "0.0086", "0.0050", "0.0060"),
        ] {
            let r = range(name, there, "poloniex", 1).await;
            *r.s.bingx.0.bids.lock().unwrap() = level(first, "500000");
            r.after_tries({
                let shop = r.s.bingx.clone();
                move || *shop.0.bids.lock().unwrap() = level(then, "500000")
            });
            let t = r.sell(x).await;
            assert_eq!((r.s.orders().len(), r.sent()), (TRIES, vec![]), "{t:#?}");
            assert_eq!(count(&t, "цели перегона с убытком выше порога"), 1, "{t:#?}");
            assert_eq!(r.s.saved(REST).step, Step::WaitingHuman, "{t:#?}");
        }
    });
}

/// Чем отличаются прогоны условий: имя, настройка, сделка.
async fn case(name: &str, cut: Cut) -> (usize, Vec<String>, Vec<String>, Step) {
    let relays = if name == "spent" { 1 } else { 2 };
    let r = range(&format!("{name}-{}", cut == Cut::Range), BETTER, "poloniex", relays).await;
    r.way.cuts.lock().unwrap().insert("bingx", cut);
    let mut x: Deal = gain();
    match name {
        "no-limit" => r.s.unset("stuck.relay_max_loss_pct").await,
        "wait" => {
            r.s.set("stuck.mode", None, json!("wait")).await;
            r.s.set("stuck.wait_ms", None, json!(50)).await;
        }
        "loss" => {
            r.s.set("stuck.mode", None, json!("loss_limit")).await;
            r.s.set("stuck.max_loss_pct", None, json!("5")).await;
        }
        "spent" => x.relays = 1,
        "refused" => x.withdraw_refused.push(v("bingx")),
        "off" => r.s.unset("stuck.unsent_retries_max").await,
        _ => {}
    }
    r.settled().await;
    match name {
        "alone" => r.s.coins(true, &["bingx"]),
        "paused" => {
            r.s.core.inner.risk.lock().unwrap().venue_paused.insert(v("poloniex"), "тест".into());
        }
        _ => {}
    }
    let t = r.sell(x).await;
    assert!(r.sent().is_empty() && r.there().is_empty(), "{name}: {t:#?}");
    assert_eq!(count(&t, "решение 683"), 0, "{name}: {t:#?}");
    let kinds = r.journal().await.into_iter().map(|l| l.0);
    let kinds = kinds.filter(|k| ["core.stuck", "core.sell", "core.relay"].iter().any(|p| k.starts_with(p))).collect();
    // Возраст стакана, доли секунды и номер алерта у прогонов разные: сравниваем строки без них.
    let plain = |l: &String| l.split(" (алерт ").next().unwrap().to_string();
    let t = t.iter().map(|l| plain(l).chars().filter(|c| !c.is_ascii_digit() && !".,".contains(*c)).collect()).collect();
    (r.s.orders().len(), kinds, t, r.s.saved(REST).step)
}

/// Хоть одного условия нет — ордера, журнал, хронология и итог те же, что у такого же снятия без пометки.
#[test]
fn without_any_condition_the_path_is_the_old_one() {
    alone(async {
        for name in ["no-limit", "wait", "loss", "spent", "refused", "alone", "paused", "off"] {
            let (old, new) = (case(name, Cut::Plain).await, case(name, Cut::Range).await);
            assert_eq!(new, old, "{name}");
            assert_eq!(new.3, Step::WaitingHuman, "{name}: {new:#?}");
        }
    });
}

/// То же снятие с нулём без пометки: лучшая площадка есть, но бот её не ищет — порядок журнала прежний.
#[test]
fn an_unmarked_cut_never_leaves() {
    alone(async {
        let r = range("plain", BETTER, "poloniex", 1).await;
        r.way.cuts.lock().unwrap().insert("bingx", Cut::Plain);
        let t = r.sell(gain()).await;
        assert_eq!((r.s.orders().len(), r.sent()), (TRIES + 1, vec![]), "{t:#?}");
        let line = "повторы исчерпаны (stuck.unsent_retries_max = 2), продажа здесь по порогу stuck.relay_max_loss_pct (решение 229)";
        assert_eq!(count(&t, &format!("продажа не прошла: {CUT} — {line}")), 1, "{t:#?}");
        let kinds: Vec<String> = r.journal().await.into_iter().map(|l| l.0).collect();
        let kinds: Vec<&str> = kinds.iter().map(String::as_str).filter(|k| *k == "core.stuck" || k.starts_with("core.sell_unsent")).collect();
        let (retry, stuck) = ("core.sell_unsent_retry", "core.stuck");
        assert_eq!(kinds, [retry, stuck, retry, stuck, "core.sell_unsent_here", "core.sell_unsent_exhausted"]);
    });
}

/// Остаток после проданной части едет по тем же правилам: один вывод, продажа там.
#[test]
fn the_rest_of_a_sale_leaves_too() {
    alone(async {
        let r = range("rest-go", "0.0095", "poloniex", 1).await;
        *r.s.bingx.0.bids.lock().unwrap() = level("0.0086", "500000");
        let t = r.sell(tail()).await;
        assert_eq!((count(&t, COMPARED), r.sent(), r.there()), (1, vec!["bingx"], vec![landed()]), "{t:#?}");
        assert_eq!(r.s.saved(REST).step, Step::Closed, "{t:#?}");
    });
}

/// Кнопка «Продать сейчас»: один ордер и человек, как раньше.
#[test]
fn the_button_does_not_compare() {
    alone(async {
        let r = range("button", BETTER, "poloniex", 1).await;
        arb::core::ledger::save(&r.s.core, &gain()).await;
        market(&r.s.core, gain(), BUTTON).await;
        let t = r.s.lines(REST);
        assert_eq!((r.s.orders().len(), r.sent(), count(&t, "решение 683")), (1, vec![], 0), "{t:#?}");
        assert_eq!(r.s.saved(REST).step, Step::WaitingHuman, "{t:#?}");
    });
}
