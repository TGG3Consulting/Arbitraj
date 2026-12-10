//! Файл: core/settlement_glmr_tests.rs
//! Что делает: решение 515 — проверки на цифрах живой GLMR 09.12.2026 (сырой журнал BingX, сервер): денежный круг
//! BingX → Base купил 1 872 GLMR, зачислено 1 870,128 (нетто, deal.qty круга — settlement_target::amounts), три
//! вывода → 100437 (WithdrawLocked), монеты ушли со Spot на Funding; вторая сделка купила 1 870,128 на Spot.
//! - круг передаёт позицию id+«s» в восстановление Spot/Funding (не в продажу свободного Spot) только по типу отказа
//!   последней попытки вывода, со снимком и подписантом; «Продать и перегнать» и повторная проверка не трогают
//!   монеты второй сделки; после перезапуска допуск и снимок читаются из записей;
//! - исход вывода не прочитан (SQLite) — средств не двигаем, сделка видна с причиной;
//! - split после перезапуска между выделением позиции и закрытием круга — вложенное/затраты/план ровно один раз;
//! - доказательство прироста (proven) на цифрах GLMR.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: test_core.rs, settlement_close_tests.rs (поручение bingx → base_dex), settlement_stuck.rs,
//! settlement_cycle_gate.rs, settlement_withdrawal.rs, gateway/settlement_intent.rs, withdraw_recovery.rs.
use super::deal::{Deal, Step};
use super::engine::lk;
use super::settlement_close_tests::{dec, mandate, open, step_row};
use super::settlement_cycle::Mandate;
use super::settlement_cycle_gate::RECOVERY;
use crate::gateway::errors::ErrorCode;
use crate::gateway::settlement_intent::{self as log, Entry, Request};
use std::path::PathBuf;

const QTY: &str = "1870.128";

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "arb-glmr-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Ключ шага вывода монеты круга — тот же, что settlement_withdrawal.rs withdrawal_key.
fn key(p: &Mandate, id: &str) -> String {
    let d = &p.direction;
    serde_json::to_string(&("withdraw", id, &d.buy_on, &d.sell_on, Some(&p.wallet), &p.market)).unwrap()
}

/// Снимок до первой покупки (22:32:02.947–02.969): Spot 0,00000001, Funding без GLMR.
fn before() -> super::withdraw_recovery::Balances {
    let tiny = dec("0.00000001");
    super::withdraw_recovery::test_balances([tiny, tiny, dec("0"), dec("0")], Some("bingx"))
}

/// Сделка круга после покупки: 1 870,128 на bingx, вывода нет, снимок до покупки есть.
async fn bought(core: &super::Core, p: &Mandate) -> Deal {
    let mut deal = open(core, p);
    let id = deal.id.clone();
    step_row(core, format!("[\"target-order\",\"{id}\",\"w1\",\"bingx\"]")).await;
    deal.step = Step::Transfer;
    deal.at = p.direction.buy_on.clone();
    deal.qty = dec(QTY);
    deal.invested = dec("100");
    deal.withdrawal_balance_before = Some(before());
    super::ledger::save(core, &deal).await;
    deal
}

/// Попытка вывода: запись до POST (before_send) и отказ на сам POST с кодом — как settlement_withdrawal.rs refused.
async fn refused_post(core: &super::Core, p: &Mandate, id: &str, attempt: &str, code: ErrorCode) {
    let d = &p.direction;
    let req = crate::core::types::WithdrawRequest {
        venue: d.buy_on.clone(),
        asset: d.asset.clone(),
        network: "BASE".into(),
        address: "0xa9c3".into(),
        amount: dec(QTY),
        deal_id: id.into(),
    };
    let entry = Entry::prepared(
        Request::Withdrawal(Box::new(req)),
        crate::gateway::pending::PendingRef::withdraw(attempt),
    );
    let (k, body) = (key(p, id), serde_json::to_string(&entry).unwrap());
    let kk = k.clone();
    core.inner
        .deps
        .db
        .ledger()
        .write(move |c| {
            c.execute(
                "INSERT INTO core_state(kind,id,body,updated_at) VALUES ('settlement_action',?1,?2,'t')",
                [kk, body],
            )
        })
        .await
        .unwrap();
    let why = "Площадка отказала до создания вывода: 100437 deposit that has not been completed";
    log::archive_unsent(&core.inner.deps.db, &k, &entry, why, code).await.unwrap();
}

fn alert_of(core: &super::Core, deal_id: &str) -> Option<String> {
    lk(&core.inner.alerts)
        .values()
        .find(|(a, _)| a.deal_id == deal_id && a.balance_recovery.is_some())
        .map(|(a, _)| a.id.clone())
}

/// Главный тест: первая позиция на Funding, вторая сделка пришла на Spot.
#[tokio::test]
async fn glmr_first_on_funding_second_on_spot_never_mixes() {
    let d = dir();
    let core = super::test_core::open(&d).await;
    let p = mandate();
    let mut deal = bought(&core, &p).await;
    let id = deal.id.clone();
    for a in ["w1GLMR", "w2GLMR", "w3GLMR"] {
        refused_post(&core, &p, &id, a, ErrorCode::WithdrawLocked).await;
    }
    super::settlement_stuck::mark(&mut deal, "вывод отклонён площадкой");
    assert!(super::settlement_stuck::take(&core, &mut deal, &p, "100437", (false, false)).await);
    assert_eq!(deal.step, Step::Closed, "круг закрыт, монета — в позиции");
    let child_id = format!("{id}s");
    let child = lk(&core.inner.deals).get(&child_id).cloned().unwrap();
    assert_eq!(child.qty, dec(QTY), "позиция — нетто зачисленное 1 870,128");
    assert_eq!(child.plan[RECOVERY]["attempt"], "w3GLMR", "допуск — по последней попытке");
    assert_eq!(child.plan[RECOVERY]["code"], "WithdrawLocked");
    assert_eq!(child.plan[RECOVERY]["signer"], "bingx");
    assert!(child.withdrawal_balance_before.is_some(), "снимок до покупки перешёл в позицию");
    let alert = alert_of(&core, &child_id).expect("позиция — в восстановлении Spot/Funding, не в relay_here");
    // Вторая сделка 20261209223216225GLMR: 1 870,128 на Spot той же монеты и счёта.
    let mut second = super::ledger::open(
        &core,
        &p.direction,
        serde_json::json!({}),
        dec("0"),
        Some(p.wallet.clone()),
    );
    second.step = Step::Selling;
    second.at = p.direction.buy_on.clone();
    second.qty = dec(QTY);
    super::ledger::save(&core, &second).await;
    // Повтор из Telegram: «Продать и перегнать» не берёт свободный Spot, пока баланс не подтверждён.
    let sold = super::manual::sell_now(&core, &alert, true).await;
    assert!(sold.is_err(), "кнопка не должна продать монеты второй сделки: {sold:?}");
    for auto in [true, false] {
        let r = super::withdraw_recovery::check(&core, &alert, auto).await;
        assert!(r.is_err(), "при второй сделке на счёте — без перевода и продажи: {r:?}");
    }
    let c = lk(&core.inner.deals).get(&child_id).cloned().unwrap();
    assert_eq!((c.step, c.qty), (Step::WaitingHuman, dec(QTY)));
    let started = lk(&core.inner.alerts).get(&alert).and_then(|(a, _)| a.balance_recovery);
    assert!(started.is_some_and(|s| !s.funding_move_started), "перевода Funding → Spot не было");
    // Перезапуск: допуск, снимок и отказ до создания вывода читаются из записей; повтор круга не дублирует позицию.
    let core = super::test_core::open(&d).await;
    let db = &core.inner.deps.db;
    let (m, dd) = (&p.market, &p.direction);
    let last = super::settlement_effect::last_refusal(db, m, &id, &dd.buy_on, &dd.sell_on, Some(&p.wallet));
    assert_eq!(last.await.unwrap(), Some(("w3GLMR".into(), Some(ErrorCode::WithdrawLocked))));
    let c = lk(&core.inner.deals).get(&child_id).cloned().unwrap();
    assert_eq!(c.plan[RECOVERY]["attempt"], "w3GLMR");
    assert!(c.withdrawal_balance_before.is_some());
    assert_eq!(c.qty, dec(QTY), "после перезапуска количество позиции то же");
    if let Some(alert) = alert_of(&core, &child_id) {
        assert!(super::manual::sell_now(&core, &alert, true).await.is_err());
        assert!(super::withdraw_recovery::check(&core, &alert, true).await.is_err());
        let s = lk(&core.inner.alerts).get(&alert).and_then(|(a, _)| a.balance_recovery);
        assert!(s.is_some_and(|s| !s.funding_move_started), "после перезапуска перевода нет");
    }
    let n = lk(&core.inner.deals).keys().filter(|k| k.starts_with(&id) && *k != &id).count();
    assert_eq!(n, 1, "одна позиция");
}

/// Отказ после принятия или без кода (старые записи) — не допуск: обычная продажа здесь, как раньше.
#[tokio::test]
async fn refusal_without_post_code_keeps_old_path() {
    let core = super::test_core::open(&dir()).await;
    let p = mandate();
    let mut deal = bought(&core, &p).await;
    let id = deal.id.clone();
    let k = key(&p, &id);
    core.inner
        .deps
        .db
        .ledger()
        .write(move |c| {
            c.execute(
                "INSERT INTO core_state(kind,id,body,updated_at) VALUES ('settlement_action',?1,json_object('closed','x'),'t')",
                [format!("{k}/closed/w1GLMR")],
            )
        })
        .await
        .unwrap();
    assert!(!super::settlement_cycle_gate::funding_refusal(&core, &mut deal, &p).await.unwrap());
    assert!(deal.plan.get(RECOVERY).is_none());
}

/// Исход вывода не прочитан (запись попытки повреждена — ошибка SQLite json_extract) — средства не двигаются.
#[tokio::test]
async fn unreadable_withdrawal_outcome_moves_nothing_and_is_visible() {
    for can_wait in [false, true] {
        let core = super::test_core::open(&dir()).await;
        let p = mandate();
        let mut deal = bought(&core, &p).await;
        let id = deal.id.clone();
        let k = key(&p, &id);
        core.inner
            .deps
            .db
            .ledger()
            .write(move |c| {
                c.execute(
                    "INSERT INTO core_state(kind,id,body,updated_at) VALUES ('settlement_action',?1,'not json','z')",
                    [format!("{k}/closed/bad")],
                )
            })
            .await
            .unwrap();
        super::settlement_stuck::mark(&mut deal, "вывод отклонён площадкой");
        let done = super::settlement_stuck::take(&core, &mut deal, &p, "100437", (false, can_wait)).await;
        assert!(lk(&core.inner.deals).get(&format!("{id}s")).is_none(), "позиция не выделена");
        assert!(alert_of(&core, &format!("{id}s")).is_none());
        let seen = deal.timeline.iter().any(|(_, t)| t.contains("исход вывода не прочитан"));
        if can_wait {
            assert!(!done && deal.step == Step::Transfer && seen, "ожидание с причиной");
        } else {
            assert!(done && deal.step == Step::Halted && seen, "остановка с причиной");
        }
    }
}

/// split: перезапуск между записью позиции и закрытием круга — доли вложенного, затрат и плана снимаются один раз.
#[tokio::test]
async fn split_after_restart_counts_once() {
    let d = dir();
    let core = super::test_core::open(&d).await;
    let p = mandate();
    let mut deal = bought(&core, &p).await;
    deal.spent = dec("2");
    deal.plan_profit_usd = dec("0.79");
    super::ledger::save(&core, &deal).await;
    let id = deal.id.clone();
    super::settlement_rest::split(&core, &mut deal, dec(QTY), "x").await.unwrap();
    let first = (deal.invested, deal.spent, deal.plan_profit_usd, deal.qty);
    assert_eq!(first, (dec("0"), dec("0"), dec("0"), dec("0")));
    // Круг не сохранён (перезапуск до ledger::finish): новое ядро читает его прежним.
    let core = super::test_core::open(&d).await;
    let mut again = lk(&core.inner.deals).get(&id).cloned().expect("круг после перезапуска");
    assert_eq!(again.invested, dec("100"));
    super::settlement_rest::split(&core, &mut again, dec(QTY), "x").await.unwrap();
    assert_eq!((again.invested, again.spent, again.plan_profit_usd, again.qty), first);
    let c = lk(&core.inner.deals).get(&format!("{id}s")).cloned().unwrap();
    assert_eq!((c.qty, c.invested, c.spent, c.plan_profit_usd), (dec(QTY), dec("100"), dec("2"), dec("0.79")));
}

/// proven на цифрах GLMR: первая покупка целиком на Funding — перевод ровно 1 870,128; пришла вторая на Spot или
/// после её продажи осталась пыль 0,128 — прирост не равен позиции, ни перевода, ни продажи.
#[test]
fn glmr_balances_prove_only_the_first_purchase() {
    use super::withdraw_recovery::{test_balances, test_proven};
    let (tiny, qty) = (dec("0.00000001"), dec(QTY));
    let b = before();
    let first = test_balances([tiny, tiny, qty, qty], None);
    assert_eq!(test_proven(&b, &first, qty), Some((dec("0"), qty)));
    let second = test_balances([tiny + qty, tiny + qty, qty, qty], None);
    assert_eq!(test_proven(&b, &second, qty), None);
    let dust = tiny + dec("0.128");
    let sold = test_balances([dust, dust, qty, qty], None);
    assert_eq!(test_proven(&b, &sold, qty), None);
}
