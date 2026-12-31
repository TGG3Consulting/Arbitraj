//! Файл: tests/core_partial_wait_588.rs
//! Что делает: решение 588 — кнопки «Продать на бирже сейчас» и «Беру на себя» у частичной покупки, ждущей разбора другой
//! сделки. Запись NUM живого бота 20.11.2026 (tests/data/num_pool_2026-11-20/deals.json): 20261120180725680NUM (куплено на
//! KuCoin 5073.5571 по 0.00178) — в роли ждущей, 20261120180718098NUM (Gate) — сделка с неизвестным исходом продажи на DEX.
//! Проверяется: сон (нажатие до, во время, без нажатия — настоящий разбор через ledger::save); press / close в обоих
//! порядках, второй ответ, смена сделки, которую ждём, конец чужого ожидания; команды без котировки; «Беру на себя» до конца
//! (задача исполнителя в тесте — те же функции partial_wait и ledger::finish); оценка по цене покупки против худшего случая и
//! лимита дня; перезапуск; запись экрана и все места, где нужен новый вид команды.
//! partial::choose целиком здесь не идёт: ожидание начинается только после собранного DirCtx::build_held, а справочников
//! сетей и пулов в записи нет — проверено чтением.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, arb::notify, tests/usdt_return_common, tests/data/num_pool_2026-11-20. Моков нет.

mod usdt_return_common;

use std::time::Duration;

use arb::core::Core;
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::{finish, save};
use arb::core::manual_own::partial_wait::{self as wait, Kind, open, pause, press, released};
use arb::core::manual_own::{partial_row, taken_value};
use arb::core::risk::Mode;
use arb::core::sale_marks::unsure_of;
use arb::core::types::{
    Asset, CommandSource, Direction, ManualAction, ManualCommand, RecordKind, Side, TradeRequest,
    TradeResult, TradeStatus, VenueId,
};
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use usdt_return_common::{dir, start_with};

const PART: &str = "20261120180725680NUM";
const UNSURE: &str = "20261120180718098NUM";

/// Число из записи или литерала.
fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Сделка записи: монеты куплены и лежат на площадке покупки. `tag` — своя монета теста (реестр ожиданий — один на процесс).
fn bought(id: &str, tag: &str) -> Deal {
    let raw = include_str!("data/num_pool_2026-11-20/deals.json");
    let j: Value = serde_json::from_str(raw).unwrap();
    let r = j["deals"].as_array().unwrap().iter().find(|x| x["id"] == id).unwrap().clone();
    let s = |k: &str| r[k].as_str().unwrap();
    let asset = Asset { ticker: format!("NUM{tag}"), chain: None, contract: None };
    let (a, b) = (VenueId(s("buy_on").into()), VenueId(s("sell_on").into()));
    let dir = Direction { asset: asset.clone(), buy_on: a.clone(), sell_on: b, buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    let mut x = Deal::new(format!("{id}{tag}"), dir, json!(null), Decimal::ONE);
    let (qty, avg) = (d(s("buy_filled")), d(s("buy_avg")));
    let request = TradeRequest {
        venue: a,
        asset,
        side: Side::Buy,
        qty: d(s("plan_qty")),
        worst_price: arb::core::types::OwnPx::for_test(avg),
        deal_id: x.id.clone(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    };
    x.buy = Some(TradeResult {
        request,
        status: TradeStatus::PartiallyFilled,
        filled_qty: qty,
        avg_price: avg,
        fees: vec![],
        venue_ref: "запись".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    });
    (x.qty, x.invested) = (qty, qty * avg);
    x
}

/// Сделка Gate записи: монеты на DEX, исход продажи неизвестен.
fn unsure(tag: &str) -> Deal {
    let mut z = bought(UNSURE, tag);
    (z.at, z.step, z.sale_unsure) = (z.direction.sell_on.clone(), Step::Halted, true);
    z
}

/// Ядро; limit — общий дневной лимит убытка.
async fn core(name: &str, limit: &str) -> Core {
    let set = vec![("risk.max_daily_loss_total_usd", Scope::Global, json!(limit))];
    start_with(&dir(name), None, set).await.0
}

/// Команда из интерфейса.
async fn command(core: &Core, action: ManualAction) -> Result<String, String> {
    let (source, by) = (CommandSource::Ui, None);
    core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
}

/// Сделка учёта.
fn deal(core: &Core, id: &str) -> Deal {
    core.deals().into_iter().find(|x| x.id == id).unwrap()
}

#[tokio::test]
async fn sleep_ends_by_answer_or_by_resolved_deal() {
    let core = core("p588sleep", "1000").await;
    let (x, z) = (bought(PART, "A"), unsure("A"));
    save(&core, &x).await;
    save(&core, &z).await;
    let at = &x.direction.sell_on;
    assert_eq!(unsure_of(&core, at, &x.direction.asset), Some(z.id.clone()));
    // Нажатие до сна: ответ лежит в реестре.
    let w = open(&core, &x, &z.id);
    press(&core, &x.id, Kind::Sell, "Тигран").unwrap();
    let p = pause(&w, core.inner.sales.done.notified()).await.unwrap();
    assert_eq!((p.kind, p.who.as_str()), (Kind::Sell, "Тигран"));
    assert_eq!(w.close(), Some(p));
    released(&CoinKey::of(&x.direction.asset), false);
    // Нажатие во время сна.
    let w = open(&core, &x, &z.id);
    let (p, r) = tokio::join!(pause(&w, core.inner.sales.done.notified()), async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        press(&core, &x.id, Kind::Take, "Тигран").map(|_| ())
    });
    r.unwrap();
    assert_eq!(p.unwrap().kind, Kind::Take);
    drop(w);
    released(&CoinKey::of(&x.direction.asset), false);
    // Без нажатия: другую сделку разобрали — сон кончился без ответа, выбор прежний.
    let w = open(&core, &x, &z.id);
    let wake = core.inner.sales.done.notified();
    let mut done = z.clone();
    done.sale_unsure = false;
    let (p, _) = tokio::join!(pause(&w, wake), async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        save(&core, &done).await;
    });
    assert_eq!(p, None);
    assert_eq!(w.close(), None);
    assert_eq!(unsure_of(&core, at, &x.direction.asset), None);
}

#[tokio::test]
async fn one_answer_and_one_owner_of_the_end() {
    let core = core("p588press", "1000").await;
    let (x, key) = (bought(PART, "B"), CoinKey::of(&bought(PART, "B").direction.asset));
    save(&core, &x).await;
    // Исполнитель закончил первым — кнопке отказ.
    assert_eq!(open(&core, &x, "Z1").close(), None);
    let e = press(&core, &x.id, Kind::Sell, "а").map(|_| ()).unwrap_err();
    assert!(e.contains("бот продолжил сделку"), "{e}");
    // Кнопка первой: второй ответ — отказ, ответ переживает смену сделки, которую ждём.
    let w = open(&core, &x, "Z1");
    let (seat, z) = press(&core, &x.id, Kind::Take, "а").unwrap();
    assert_eq!(z, "Z1");
    let e = press(&core, &x.id, Kind::Sell, "б").map(|_| ()).unwrap_err();
    assert!(e.contains("уже принято (а)"), "{e}");
    assert_eq!(wait::waits(&x.id), None, "с экрана запись ушла");
    w.retarget("Z2");
    assert_eq!(w.target(), "Z2");
    assert_eq!(w.close().unwrap().kind, Kind::Take);
    // Ожидание исполнителя кончилось раньше, чем освобождена монета: команда всё равно проснётся (Р8). Конец задачи,
    // которая уже вела сделку в «идущих», — не наш.
    released(&key, true);
    let early = tokio::time::timeout(Duration::from_millis(50), seat.freed()).await;
    assert!(early.is_err(), "монета ещё у исполнителя");
    released(&key, false);
    tokio::time::timeout(Duration::from_secs(5), seat.freed()).await.unwrap();
    // Конец старого ожидания новую запись той же сделки не снимает.
    let old = open(&core, &x, "Z1");
    let new = open(&core, &x, "Z2");
    drop(old);
    assert_eq!(wait::waits(&x.id), Some("Z2".into()));
    drop(new);
    assert_eq!(wait::waits(&x.id), None);
}

#[tokio::test]
async fn sell_without_price_refuses_and_keeps_waiting() {
    let core = core("p588sell", "1000").await;
    let x = bought(PART, "C");
    save(&core, &x).await;
    let w = open(&core, &x, "Z");
    // Площадок в реестре нет — цены нет: продажа отказывает, сделка ждёт дальше, кнопки на месте.
    let e = command(&core, ManualAction::PartialSell { deal_id: x.id.clone() }).await.unwrap_err();
    assert!(e.contains("нет котировки") && e.contains("ждёт дальше"), "{e}");
    assert_eq!(wait::waits(&x.id), Some("Z".into()));
    assert_eq!(deal(&core, &x.id).step, Step::Buying);
    assert_eq!(w.close(), None);
    // Ожидание кончилось — обе кнопки отказывают, сделка не тронута.
    for action in [
        ManualAction::PartialSell { deal_id: x.id.clone() },
        ManualAction::PartialTake { deal_id: x.id.clone() },
    ] {
        let e = command(&core, action).await.unwrap_err();
        assert!(e.contains("бот продолжил сделку"), "{e}");
    }
    assert_eq!(deal(&core, &x.id).step, Step::Buying);
}

#[tokio::test]
async fn take_without_price_ends_with_human() {
    // Лимит дня 5 USDT, вложено 9.03: худший случай поставил бы «Стоп», цена покупки — нет.
    let core = core("p588take", "5").await;
    core.set_mode(Mode::Running).await;
    let x = bought(PART, "D");
    save(&core, &x).await;
    let w = open(&core, &x, "Z");
    // Задача исполнителя: сон, ответ, остановка, освобождение монеты — теми же функциями, что partial.rs и executor.rs.
    let (c, mut y) = (core.clone(), x.clone());
    let task = tokio::spawn(async move {
        pause(&w, std::future::pending()).await.unwrap();
        y.taken_unpriced = w.close().unwrap().kind == Kind::Take;
        finish(&c, &mut y, Step::Halted, "решение человека").await;
        released(&CoinKey::of(&y.direction.asset), false);
    });
    let t = command(&core, ManualAction::PartialTake { deal_id: x.id.clone() }).await.unwrap();
    task.await.unwrap();
    assert!(t.contains("у вас"), "{t}");
    let z = deal(&core, &x.id);
    assert_eq!(z.step, Step::TakenOver);
    assert_eq!(core.inner.holdings.lock().unwrap().values().filter(|(h, _)| h.deal_id == x.id).count(), 1);
    assert!(z.timeline.iter().any(|(_, t)| t.contains("цены нет, оценка по цене покупки")), "{:?}", z.timeline);
    let r = core.control();
    assert_eq!(r.day.provisional_usd, Decimal::ZERO, "вложено = монеты по цене покупки");
    assert_eq!(r.mode, Mode::Running);
    // Повтор — отказ, вторая запись не появляется.
    assert!(command(&core, ManualAction::PartialTake { deal_id: x.id.clone() }).await.is_err());
    assert_eq!(core.inner.holdings.lock().unwrap().len(), 1);
    // Та же остановка без «Беру на себя» — прежний худший случай и «Стоп» по лимиту.
    let mut h = bought(PART, "E");
    finish(&core, &mut h, Step::Halted, "остановлена").await;
    assert_eq!(h.provisional_usd, Some(-h.invested));
    assert_ne!(core.control().mode, Mode::Running);
}

#[tokio::test]
async fn coin_taken_by_new_deal_waits_and_goes_on() {
    let core = core("p588busy", "1000").await;
    let x = bought(PART, "I");
    save(&core, &x).await;
    let w = open(&core, &x, "Z");
    let key = CoinKey::of(&x.direction.asset);
    let (c, k, mut y) = (core.clone(), key.clone(), x.clone());
    let task = tokio::spawn(async move {
        pause(&w, std::future::pending()).await.unwrap();
        y.taken_unpriced = w.close().unwrap().kind == Kind::Take;
        finish(&c, &mut y, Step::Halted, "решение человека").await;
        // Монету успела занять новая сделка раньше команды кнопки.
        assert!(arb::core::coin_ride::take(&c, &k));
        released(&k, false);
    });
    let t = command(&core, ManualAction::PartialTake { deal_id: x.id.clone() }).await.unwrap();
    task.await.unwrap();
    assert!(t.contains("ждёт окончания"), "{t}");
    assert_eq!(deal(&core, &x.id).step, Step::Halted);
    // Новая сделка кончилась — ожидание (405) само доводит «Беру на себя» с остановленной сделки.
    arb::core::coin_ride::free_active(&core, &key);
    for _ in 0..250 {
        if deal(&core, &x.id).step == Step::TakenOver {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(deal(&core, &x.id).step, Step::TakenOver);
}

#[test]
fn purchase_price_only_while_no_market_price() {
    let mut x = bought(PART, "F");
    x.spent = d("0.02");
    let no = || Err::<Decimal, String>("нет стакана".into());
    let worst = taken_value::of(&x, no());
    assert_eq!((worst.amount, worst.priced), (-x.invested - x.spent, false));
    x.taken_unpriced = true;
    let own = taken_value::of(&x, no());
    assert_eq!((own.amount, own.priced), (-x.spent, false));
    assert!(own.note.starts_with("цены нет, оценка по цене покупки"), "{}", own.note);
    // Цена появилась — по ней.
    let live = taken_value::of(&x, Ok(d("4")));
    assert_eq!((live.amount, live.priced), (d("4") - x.invested - x.spent, true));
    // Монеты уже не на площадке покупки — отметка не действует.
    x.at = x.direction.sell_on.clone();
    assert_eq!(taken_value::of(&x, no()).amount, worst.amount);
}

#[tokio::test]
async fn restart_leaves_halted_deal_without_wait() {
    let core = core("p588restart", "1000").await;
    let x = bought(PART, "G");
    save(&core, &x).await;
    arb::core::ledger_load::load(&core).await;
    assert_eq!(deal(&core, &x.id).step, Step::Halted);
    let keys: Vec<String> = core.manual_records().into_iter().map(|r| r.key).collect();
    assert_eq!(keys, vec![format!("d.{}", x.id)]);
}

#[tokio::test]
async fn record_and_every_place_that_knows_the_command() {
    let core = core("p588row", "1000").await;
    let x = bought(PART, "H");
    save(&core, &x).await;
    let w = open(&core, &x, UNSURE);
    let rec = core.manual_records().remove(0);
    assert_eq!((rec.kind, rec.key.clone()), (RecordKind::PartialWait, format!("p.{}", x.id)));
    assert!(rec.reason_full.contains(UNSURE) && rec.text.contains("5074 "), "{}", rec.text);
    let titles: Vec<&str> = rec.buttons.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(titles, ["Продать на бирже сейчас", "Беру на себя"]);
    // Telegram — та же запись: обе кнопки влезли в callback_data (≤ 64 байт).
    let (buttons, refused) = arb::notify::mirror_view::buttons(&rec, "");
    assert_eq!((buttons.len(), refused.len()), (2, 0), "{refused:?}");
    for b in &buttons {
        assert!(b["callback_data"].as_str().unwrap().len() <= 64);
    }
    let (sell, take) = (rec.buttons[0].action.clone(), rec.buttons[1].action.clone());
    assert!(rec.matches(&sell) && rec.matches(&take));
    // Вопрос о газе, оценка до «Да», итог продажи в Telegram знают новую команду.
    assert_eq!(arb::core::manual_gas::deal_of_action(&core, &sell), Some(x.id.clone()));
    assert_eq!(sell.sale_preview_record(), Some((format!("p.{}", x.id), false)));
    assert!(arb::notify::mirror_track::is_sale(&sell) && !arb::notify::mirror_track::is_sale(&take));
    let p = partial_row::position(&core, &x.id).unwrap();
    assert_eq!((p.step, p.qty), (Step::Halted, x.qty));
    // Монеты на DEX — надпись «на DEX».
    let mut y = x.clone();
    y.at = y.direction.sell_on.clone();
    assert_eq!(partial_row::record(&y, "Z").buttons[0].title, "Продать на DEX сейчас");
    drop(w);
    assert!(core.manual_records().is_empty() && partial_row::position(&core, &x.id).is_none());
}
