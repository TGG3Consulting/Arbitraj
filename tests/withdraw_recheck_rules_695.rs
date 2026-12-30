//! Файл: tests/withdraw_recheck_rules_695.rs
//! Что делает: проверка механизма, не запись — решение 695: какие события будят сверку; сверка балансов не ставит биржу на паузу из-за монет,
//! которые ищут, и площадки сравниваются; лишних чтений Spot и Funding вокруг покупки нет (сторож исходников).
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common, исходники src/core (читает как текст).
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use std::path::Path;
use std::time::Duration;

use arb::core::deal::Step;
use arb::core::reconcile_confirm::expected;
use arb::core::types::BalanceKind;
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::*;
use serde_json::json;
use withdraw_closed_common::GOOD;

/// Ордер (и с минусом, и с нулём) сверку не будит: это может быть продажа человека. Депозит и перевод между счетами — будят.
#[test]
fn orders_do_not_wake_the_check() {
    alone(async {
        for (name, event, delta) in [("deposit", (BalanceKind::Deposit, false), "5"), ("shift", SHIFT, "0")] {
            let k = desk(&format!("wake-{name}"), BETTER).await;
            k.c.here(level(GOOD, "500000"));
            k.refuse(refused(REST)).await;
            k.card(REST).await;
            k.spot(LEFT);
            let before = k.reads();
            k.event(ORDER, "-100").await;
            k.event(ORDER, "0").await;
            quiet().await;
            assert_eq!((k.reads(), k.step(REST)), (before, Step::WaitingHuman));
            k.event(event, delta).await;
            k.closed(REST).await;
            assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
        }
    });
}

/// Монеты на Funding дольше двух кругов сверки балансов: паузы биржи нет, и нажатие ведёт к сравнению площадок, а не к продаже здесь.
#[test]
fn sought_coins_do_not_pause_the_venue() {
    alone(async {
        let k = desk("pause", BETTER).await;
        k.c.r.s.set("ledger.reconcile_confirm_rounds", None, json!(2)).await;
        k.c.r.s.set("ledger.reconcile_interval_s", None, json!(1)).await;
        k.c.r.settled().await;
        k.funding("0", LEFT);
        k.refuse(refused(REST)).await;
        k.card(REST).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        let paused = || k.core().inner.risk.lock().unwrap().venue_paused.contains_key(&v("bingx"));
        assert!(!paused());
        assert!(expected(k.core(), &v("bingx"), None).is_empty(), "монеты, которые ищут, на Spot не требуются");
        k.funding(LEFT, "0");
        k.press(REST).await.unwrap();
        k.closed(REST).await;
        assert_eq!((k.sent(), k.deal(REST).at), ((1, 0), v("poloniex")), "{:#?}", k.lines(REST));
        // Обратная проверка: остальные сделки сверяются, как раньше, и круг стенда паузу ставит.
        let mut x = other("695-T", "1000", Step::Halted);
        x.step = Step::WaitingHuman;
        k.put(x).await;
        assert_eq!(expected(k.core(), &v("bingx"), None).len(), 1);
        until("пауза биржи", paused).await;
    });
}

/// Обе пары счетов ядро читает в одном месте — в заходе сверки; снимка до покупки нет.
#[test]
fn both_accounts_are_read_only_by_the_check() {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                let code = text.lines().map(|l| l.split("//").next().unwrap_or_default());
                if code.into_iter().any(|l| l.contains("tradable_account_balances(")) {
                    out.push(p.file_name().unwrap().to_string_lossy().to_string());
                }
            }
        }
    }
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core");
    let mut found = vec![];
    walk(&core, &mut found);
    assert_eq!(found, ["money.rs"]);
    let text = std::fs::read_to_string(core.join("withdraw_recovery.rs")).unwrap();
    let body = text.split("fn start_snapshot(").nth(1).unwrap().split('}').next().unwrap().to_string();
    assert!(body.trim_end().ends_with("None"), "до покупки счета не читаются: {body}");
}
