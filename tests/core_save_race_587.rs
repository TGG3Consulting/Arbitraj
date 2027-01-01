//! Файл: tests/core_save_race_587.rs
//! Что делает: решение 587 (критика) — закрытую сделку одновременно правят перегон, зачисление, человек и общий возврат
//! группы; ни одна правка не стирает другую ни в памяти, ни в базе (core/ledger_now.rs). Каждая пара идёт много раз на
//! четырёх потоках:
//! - «Перегнать» по одной части — и «вывод принят» по другой;
//! - строка ожидания перед выводом (withdraw_wait.rs) — и «вывод принят»;
//! - начисление дня после возврата (deal_book.rs keep_day) — и «вывод принят»;
//! - общий возврат группы докупки (coin_group_flush.rs) — и строки хронологии у носителя и у вложенной сделки.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/sold_587_common (живые PIT и JCT), tests/replay_587_common.

mod replay_587_common;
mod sold_587_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::cash_accepted::mark;
use arb::core::cash_return_parts::{get, put};
use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_group::{after_close, dropped, hold_parts, join};
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_book::settle_closed;
use arb::core::deal_group::DealGroup;
use arb::core::ledger::save;
use arb::core::manual_own::human_hold::note;
use arb::core::types::{ManualAction, VenueId};
use arb::core::withdraw_wait::before;
use arb::gateway::contract::{Venue, VenueKind};
use arb::settings::value::Scope;
use replay_587_common::orders::dex_coin;
use replay_587_common::{Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, start, start_with};
use sold_587_common::{d, deal, jct, pit, press, v, wait_deal};

const ROUNDS: usize = 100;

/// Сделка, какой её увидит перезапуск.
async fn in_base(core: &Core, id: &str) -> Deal {
    let all: Vec<Deal> = arb::core::persist::load(&core.inner.deps.db, "deal").await.unwrap();
    all.into_iter().find(|x| x.id == id).unwrap()
}

/// Закрытая JCT с двумя частями возврата: DEX «идёт», биржа — `second`.
async fn closed(core: &Core, id: &str, second: UsdtReturn) {
    let mut x = jct(id);
    (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
    put(&mut x, going("bsc_dex", "335"));
    put(&mut x, second);
    save(core, &x).await;
}

/// Часть возврата «идёт».
fn going(from: &str, sum: &str) -> UsdtReturn {
    UsdtReturn::Pending { amount: d(sum), from: v(from), to: v("bingx"), cur: None, no: None, unasked: false }
}

/// Площадка DEX приняла вывод первой части — отдельной задачей.
fn accepted(core: &Core, id: &str) -> tokio::task::JoinHandle<()> {
    let (c, i, f) = (core.clone(), id.to_string(), v("bsc_dex"));
    tokio::spawn(async move { mark(&c, &i, &f, d("335"), Default::default()).await })
}

/// Сколько строк хронологии содержит текст.
fn lines(x: &Deal, part: &str) -> usize {
    x.timeline.iter().filter(|(_, t)| t.contains(part)).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn press_keeps_other_parts_accepted_transfer() {
    let (core, _) = start(&dir("r587press"), None).await;
    let (a, b): (VenueId, VenueId) = (v("bsc_dex"), v("mexc"));
    for n in 0..ROUNDS {
        let id = format!("k{n}JCT");
        let lost = UsdtReturn::NotReturned { amount: d("136.96"), at: b.clone(), result_at_failure: None, maybe_sent: None, why: "отказ".into(), cur: None, no: None };
        closed(&core, &id, lost).await;
        let sent = accepted(&core, &id);
        press(&core, ManualAction::UsdtRetry { deal_id: format!("{id}@mexc"), not_sent: None, small: false }).await.unwrap();
        sent.await.unwrap();
        let failed = |x: &Deal| matches!(get(x, Some(&b)), Some(UsdtReturn::NotReturned { .. }));
        let y = wait_deal(&core, &id, |x| lines(x, "«Перегнать»") > 0 && failed(x)).await;
        assert_eq!(y.usdt_accepted.iter().filter(|x| x.from == a).count(), 1, "{id}: «вывод принят» на месте");
        assert!(matches!(get(&y, Some(&a)), Some(UsdtReturn::Pending { .. })), "{id}: первая часть идёт");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wait_line_and_day_record_keep_accepted_transfer() {
    let ready = vec![("venue.withdraw_ready_wait_ms", Scope::Venue("mexc".into()), json!(10))];
    let (core, _) = start_with(&dir("r587wait"), None, ready).await;
    let gw: Arc<dyn Venue> = Arc::new(Replay::new("mexc", VenueKind::Cex, Tape::default()));
    for n in 0..ROUNDS {
        let id = format!("w{n}JCT");
        closed(&core, &id, going("mexc", "136.96")).await;
        let mut copy = deal(&core, &id);
        let sent = accepted(&core, &id);
        let (c, i, g) = (core.clone(), id.clone(), gw.clone());
        let waits = tokio::spawn(async move { before(&c, &i, &v("mexc"), &g, &dex_coin(), d("136.96")).await });
        settle_closed(&core, &mut copy, d("-0.15")).await;
        sent.await.unwrap();
        waits.await.unwrap();
        for y in [deal(&core, &id), in_base(&core, &id).await] {
            assert_eq!((y.usdt_accepted.len(), lines(&y, "Ожидание доступности")), (1, 1), "{id}");
            assert_eq!(y.day_book.len(), copy.day_book.len(), "{id}: начисление дня на месте");
        }
    }
}

/// Закрытая ботом сделка группы: продана на площадке плана, выручка 40 ждёт общего возврата.
fn grouped(id: &str, group: &str) -> Deal {
    let mut x = pit(id);
    x.direction.asset.ticker = group.into();
    (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
    x.group = Some(Box::new(DealGroup { id: group.into(), ..Default::default() }));
    let from = x.at.clone();
    assert!(hold_parts(&mut x, vec![(from, d("40"))]).is_empty());
    x
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn group_return_keeps_lines_of_every_deal() {
    let (core, _) = start(&dir("r587group"), None).await;
    for n in 0..ROUNDS {
        let (lead, other) = (format!("g{n}PIT"), format!("h{n}PIT"));
        // Пока ещё одна сделка группы «до покупки», общий возврат ждёт; её отказ его и запускает.
        join(&core, &lead);
        for id in [&lead, &other] {
            let mut x = grouped(id, &lead);
            save(&core, &x).await;
            after_close(&core, &mut x).await;
            assert!(deal(&core, id).group.unwrap().wait.is_some(), "{id}: общий возврат ещё не ушёл");
        }
        let key = CoinKey::of(&deal(&core, &lead).direction.asset);
        let mut jobs = vec![];
        for id in [lead.clone(), other.clone(), lead.clone(), other.clone()] {
            let c = core.clone();
            jobs.push(tokio::spawn(async move {
                for _ in 0..5 {
                    note(&c, &id, "чужая строка").await;
                }
            }));
        }
        dropped(&core, &key, &lead);
        for j in jobs {
            j.await.unwrap();
        }
        let x = wait_deal(&core, &lead, |x| matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. }))).await;
        let Some(UsdtReturn::NotReturned { amount, .. }) = &x.usdt_return else { panic!("{:?}", x.usdt_return) };
        assert_eq!(*amount, d("80"), "одна часть на всю группу");
        let (y, g) = (deal(&core, &other), x.group.as_ref().unwrap());
        assert_eq!((g.sum.clone().unwrap().deals, g.wait.is_none()), (vec![other.clone()], true));
        let h = y.group.as_ref().unwrap();
        assert_eq!((h.wait.is_none(), h.shared_in.as_deref()), (true, Some(lead.as_str())));
        assert_eq!((lines(&x, "чужая строка"), lines(&y, "чужая строка")), (10, 10), "{lead}: строки на месте");
    }
}
