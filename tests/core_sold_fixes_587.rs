//! Файл: tests/core_sold_fixes_587.rs
//! Что делает: решение 587, правки по критике реализации:
//! - В1: сделка «ждёт решения», которую бот ещё выясняет после перезапуска, не становится остановленной — в обоих порядках
//!   (алерт появился раньше загрузки записей и позже неё);
//! - В3: после закрытия — строка «на … ещё N — проверьте», монеты других сделок не считаются, баланс не прочитан — сказано;
//! - М2: перевод (и кусок возврата группы) не начинается, пока сделка с вводом не записана;
//! - М3: ввод, который не помещается в счёт, отклонён до захвата сделки;
//! - монеты уже не там, где была продажа с неизвестным исходом, — так и сказано, площадку не спрашивают;
//! - М4: закрытие с перегоном пишет сделку в базу два раза, а не три.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/sold_587_common, tests/replay_587_common. Записи — живая PIT.

mod replay_587_common;
mod sold_587_common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use arb::core::Core;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Step;
use arb::core::ledger::save;
use arb::core::manual::{load, raise_alert};
use arb::core::manual_own::human_hold::watched;
use arb::core::manual_own::late_sale::remember;
use arb::core::manual_own::left::text;
use arb::core::manual_own::sold_text::Ask;
use arb::core::op_error::OpError;
use arb::core::remain_others::Others;
use arb::core::restart_resolve::{resolving, spawn};
use arb::gateway::contract::VenueKind;
use arb::settings::value::Scope;
use replay_587_common::orders::{cex_unknown, request};
use replay_587_common::{Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, start, start_with};
use sold_587_common::{d, deal, pit, sold_manually, v, wait_deal};

/// Есть ли у сделки алерт на экране.
fn alerted(core: &Core, id: &str) -> bool {
    core.inner.alerts.lock().unwrap().values().any(|(a, _)| a.deal_id == id)
}

#[tokio::test]
async fn resolving_deal_is_not_halted_by_load() {
    let long = |n| (n, Scope::Global, json!(30));
    let set = vec![long("risk.outcome_poll_s"), long("risk.outcome_max_s")];
    let (core, _) = start_with(&dir("f587load"), None, set).await;
    for id in ["r1PIT", "r2PIT", "r3PIT"] {
        let mut x = pit(id);
        x.direction.asset.ticker = id.into();
        x.step = Step::WaitingHuman;
        save(&core, &x).await;
    }
    // Выяснение идёт: площадки в реестре нет, оно ждёт её до risk.outcome_max_s.
    spawn(&core, vec!["r1PIT".into(), "r2PIT".into()]);
    // r1: алерт раньше загрузки записей.
    raise_alert(&core, deal(&core, "r1PIT"), None, "не продано".into(), None).await;
    load(&core).await;
    assert!(resolving("r1PIT") && resolving("r2PIT"));
    assert_eq!(deal(&core, "r1PIT").step, Step::WaitingHuman);
    assert!(alerted(&core, "r1PIT"));
    // r2: алерта ещё нет — сделка не тронута, алерт ставит выяснение.
    assert_eq!(deal(&core, "r2PIT").step, Step::WaitingHuman);
    raise_alert(&core, deal(&core, "r2PIT"), None, "не продано".into(), None).await;
    assert_eq!(deal(&core, "r2PIT").step, Step::WaitingHuman);
    assert!(alerted(&core, "r2PIT"));
    // r3 никто не выясняет — остановлена, у неё обычные кнопки.
    assert_eq!(deal(&core, "r3PIT").step, Step::Halted);
}

#[tokio::test]
async fn left_coins_are_told() {
    let (core, _) = start(&dir("f587left"), None).await;
    let tape = Tape { coin: Some(d("1229.325787234")).into(), ..Default::default() };
    let r = Replay::new("bsc_dex", VenueKind::Dex, tape);
    core.inner.deps.gw.register(Arc::new(r.clone())).await;
    *core.inner.kinds.write().unwrap() = vec![(v("bsc_dex"), VenueKind::Dex)];
    let (a, mut b) = (pit("l1PIT"), pit("l2PIT"));
    b.qty = d("729.325787234");
    save(&core, &a).await;
    save(&core, &b).await;
    // На кошельке 1229.3…, из них 729.3… — сделки l2: лишних 500.
    let t = sold_manually(&core, "l1PIT", "0").await.unwrap();
    assert!(t.contains("ещё 500 PIT — проверьте"), "{t}");
    let x = deal(&core, "l1PIT");
    assert_eq!(x.step, Step::Closed);
    assert!(x.timeline.iter().any(|(_, t)| t.contains("ещё 500 PIT — проверьте")));
    // Баланс не прочитан — сказано, закрытие состоялось.
    *r.tape.coin.lock().unwrap() = None;
    let t = sold_manually(&core, "l2PIT", "0").await.unwrap();
    assert!(t.contains("не прочитан"), "{t}");
    assert_eq!(deal(&core, "l2PIT").step, Step::Closed);
    // Числа строки: чужое вычтено, меньше шага — молчим, «в пути» названы.
    let mut o = Others { qty: d("90"), ..Default::default() };
    assert_eq!(text(d("90"), &o, "MEXC", "PIT", |_| false), None);
    assert_eq!(text(d("91"), &o, "MEXC", "PIT", |_| true), None);
    o.unclear = vec!["z1".into()];
    assert!(text(d("91"), &o, "MEXC", "PIT", |_| false).unwrap().contains("сделок z1"));
}

/// Триггеры на настоящем файле учёта: запись сделки запрещена (on) / журнал её записей.
fn sql(path: &Path, text: &str) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(text).unwrap();
    c
}

#[tokio::test]
async fn no_piece_goes_without_saved_deal() {
    let path = dir("f587piece");
    let (core, _) = start(&path, None).await;
    save(&core, &pit("m1PIT")).await;
    sold_manually(&core, "m1PIT", "0").await.unwrap();
    wait_deal(&core, "m1PIT", |x| x.usdt_return.is_some()).await;
    let sent = AtomicUsize::new(0);
    let go = || async {
        sent.fetch_add(1, Ordering::SeqCst);
        Ok::<_, OpError>(())
    };
    let stop = "CREATE TRIGGER stop_587 BEFORE INSERT ON core_state WHEN NEW.id = 'm1PIT' \
                BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END";
    drop(sql(&path, stop));
    let e = watched(&core, "m1PIT", &v("bsc_dex"), go()).await.unwrap_err();
    assert!(e.to_string().contains("запись сделки в базу не удалась"), "{e}");
    assert_eq!(sent.load(Ordering::SeqCst), 0);
    drop(sql(&path, "DROP TRIGGER stop_587"));
    watched(&core, "m1PIT", &v("bsc_dex"), go()).await.unwrap();
    assert_eq!(sent.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn too_big_input_is_refused_before_claim() {
    let (core, _) = start(&dir("f587big"), None).await;
    save(&core, &pit("b1PIT")).await;
    for big in ["79228162514264337593543950335", "7922816251426433759354395033"] {
        let e = sold_manually(&core, "b1PIT", big).await.unwrap_err();
        assert!(e.contains("слишком велика"), "{e}");
    }
    assert_eq!(deal(&core, "b1PIT").step, Step::Halted);
    sold_manually(&core, "b1PIT", "0").await.unwrap();
}

#[tokio::test]
async fn closing_is_not_written_third_time() {
    let path = dir("f587count");
    let (core, _) = start(&path, None).await;
    let tape = Tape { coin: Some(Decimal::ZERO).into(), ..Default::default() };
    core.inner.deps.gw.register(Arc::new(Replay::new("bsc_dex", VenueKind::Dex, tape))).await;
    save(&core, &pit("w1PIT")).await;
    // Каждая запись закрытой сделки, пока её перегон «идёт».
    drop(sql(
        &path,
        "CREATE TABLE seen_587 (n INTEGER);
         CREATE TRIGGER log_587 BEFORE INSERT ON core_state
         WHEN NEW.id = 'w1PIT' AND json_extract(NEW.body, '$.step') = 'Closed'
              AND json_extract(NEW.body, '$.usdt_return.state') = 'pending'
         BEGIN INSERT INTO seen_587 VALUES (1); END",
    ));
    sold_manually(&core, "w1PIT", "0").await.unwrap();
    wait_deal(&core, "w1PIT", |x| matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. }))).await;
    let c = sql(&path, "");
    let n: i64 = c.query_row("SELECT count(*) FROM seen_587", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 2, "закрытие и его подтверждение; третьей записи нет");
}

#[tokio::test]
async fn sale_on_other_venue_is_named_and_not_asked() {
    // Исход неизвестен у продажи на MEXC, а монеты уже на DEX: ответ MEXC не про этот остаток — не спрашиваем и говорим прямо.
    let long = |n| (n, Scope::Global, json!(30));
    let set = vec![long("risk.outcome_poll_s"), long("risk.outcome_max_s")];
    let (core, _) = start_with(&dir("f587moved"), None, set).await;
    let tape = Tape { coin: Some(Decimal::ZERO).into(), ..Default::default() };
    let dex = Replay::new("bsc_dex", VenueKind::Dex, tape);
    core.inner.deps.gw.register(Arc::new(dex.clone())).await;
    let mut x = pit("v1PIT");
    x.sale_unsure = true;
    save(&core, &x).await;
    let req = request("v1PIT", &v("mexc"), &x.direction.asset, d("5"));
    remember(&core, "v1PIT", &req, &cex_unknown(), false);
    let t = Ask::of(&core, &deal(&core, "v1PIT")).button().input.unwrap();
    assert!(t.contains("Исход продажи бота на MEXC") && t.contains("а монеты уже на") && !t.contains("нет поиска"), "{t}");
    let t = sold_manually(&core, "v1PIT", "0").await.unwrap();
    assert!(t.contains("проверьте на MEXC"), "{t}");
    assert_eq!((dex.asked(), deal(&core, "v1PIT").step), (0, Step::Closed));
}
