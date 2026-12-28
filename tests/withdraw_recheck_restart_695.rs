//! Файл: tests/withdraw_recheck_restart_695.rs
//! Что делает: проверка механизма, не запись — решение 695 и перезапуск: ключи закрыты, потом открыты; перезапуск после захвата и после отметки
//! о переводе; база не приняла захват.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common.
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use arb::core::deal::Step;
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::*;
use withdraw_closed_common::GOOD;

/// Папка базы стенда `name` (tests/deod_661_common/start.rs).
fn folder(name: &str) -> String {
    format!("683-685-695-{name}")
}

fn alerts(s: &Stand) -> Vec<arb::core::types::StuckAlert> {
    s.core.inner.alerts.lock().unwrap().values().map(|(a, _)| a.clone()).collect()
}

/// До захвата: карточка на месте. Пока ключи закрыты (площадка не отвечает), сверка не проходит; открыли — сделка продолжилась сама.
#[test]
fn unlocking_the_keys_resumes_the_check() {
    alone(async {
        let k = desk("unlock", BETTER).await;
        k.funding("0", LEFT);
        k.refuse(refused(REST)).await;
        k.card(REST).await;
        let s = restarted(&folder("unlock"), level(GOOD, "500000")).await;
        assert_eq!((s.saved(REST).step, alerts(&s).len()), (Step::WaitingHuman, 1));
        assert!(alerts(&s)[0].visible());
        *s.bingx.0.coin.lock().unwrap() = d(LEFT);
        k.funding("0", "0");
        s.settled().await;
        attach(&s, &k.c, &k.shelf).await;
        s.core.secrets_changed();
        until("сделка закрыта", || s.saved(REST).step == Step::Closed).await;
        assert_eq!(s.orders().len(), 1, "{:#?}", s.lines(REST));
    });
}

/// После захвата: сделка остановлена с обычными кнопками, карточки сверки нет, сама ничего не продаёт.
#[test]
fn a_restart_after_the_claim_halts_the_deal() {
    alone(async {
        let k = desk("claimed", BETTER).await;
        k.funding("0", LEFT);
        k.refuse(refused(REST)).await;
        k.card(REST).await;
        // Захват записан, карточка из базы ещё не снята — так выглядит обрыв между двумя записями.
        let mut x = k.deal(REST);
        x.step = Step::Stuck;
        k.put(x).await;
        let s = restarted(&folder("claimed"), level(GOOD, "500000")).await;
        assert_eq!((s.saved(REST).step, alerts(&s).len(), s.orders().len()), (Step::Halted, 0, 0), "{:#?}", s.lines(REST));
    });
}

/// После отметки о переводе: она в базе, и новый запуск сам второй раз не переводит.
#[test]
fn a_restart_after_the_move_mark_does_not_move_again() {
    alone(async {
        let k = desk("marked", BETTER).await;
        k.funding(LEFT, "0");
        *k.shelf.deny_move.lock().unwrap() = true;
        k.refuse(refused(REST)).await;
        k.card(REST).await;
        let s = restarted(&folder("marked"), level(GOOD, "500000")).await;
        assert!(alerts(&s)[0].balance_recovery.unwrap().funding_move_started);
        *s.bingx.0.coin.lock().unwrap() = d("0");
        attach(&s, &k.c, &k.shelf).await;
        s.core.secrets_changed();
        quiet().await;
        assert_eq!((k.moves().len(), s.saved(REST).step, s.orders().len()), (1, Step::WaitingHuman, 0));
    });
}

/// База не приняла захват: карточка и шаг прежние, продажи нет. База снова пишет — то же нажатие продолжает.
#[test]
fn an_unsaved_claim_is_given_back() {
    alone(async {
        let k = desk("nodb", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        k.funding("0", LEFT);
        k.refuse(refused(REST)).await;
        k.card(REST).await;
        k.funding("0", "0");
        k.spot(LEFT);
        let path = std::env::temp_dir().join(format!("arb-661-{}-{}", folder("nodb"), std::process::id()));
        let db = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db.execute_batch("CREATE TRIGGER t695 BEFORE INSERT ON core_state WHEN NEW.kind = 'deal' BEGIN SELECT RAISE(ABORT, 'стенд'); END").unwrap();
        let said = k.press(REST).await.unwrap_err();
        assert!(said.contains("не сохранено"), "{said}");
        quiet().await;
        assert_eq!((k.step(REST), k.sent()), (Step::WaitingHuman, (0, 0)));
        assert!(k.alert(REST).is_some() && k.deal(REST).withdraw_closed.is_none());
        db.execute_batch("DROP TRIGGER t695").unwrap();
        k.press(REST).await.unwrap();
        k.closed(REST).await;
        assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
    });
}
