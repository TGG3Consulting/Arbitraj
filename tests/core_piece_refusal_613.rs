//! Файл: tests/core_piece_refusal_613.rs
//! Что проверяет: решение 613 (п. 7) — общий возврат группы кусками (core/cash_return_pieces.rs), база перестала принимать
//! записи после первого куска: второй кусок не уходит, «не вернулись» — ровно остаток; база ожила — «Перегнать» отправляет
//! остаток одним разом. Площадки — tests/replay_587_common; сеть USDT BEP20 BingX записанная, её максимум вывода (30), суммы
//! сделок и сколько зачислено за кусок — параметр теста.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{sold_587_common, usdt277_common, replay_587_common}.

mod replay_587_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::path::Path;
use std::sync::Arc;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_group::{dropped, join};
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::ledger::{finish, save};
use arb::core::types::ManualAction;
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use sold_587_common::base::{dir, start_with};
use sold_587_common::{d, deal, jct, press, sold, wait_deal};
use usdt277_common::{bingx_usdt, usdt, v};

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
const LEAD: &str = "p1JCT";
const OTHER: &str = "p2JCT";

/// Куплено на DEX, бот продал всё на BingX на `usdt`.
fn selling(id: &str, usdt: &str) -> Deal {
    let mut x = jct(id);
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bsc_dex"), v("bingx"), v("bingx"));
    x.sells[0].request.venue = v("bingx");
    (x.sells[0].filled_qty, x.sells[0].avg_price) = (d(usdt) * d("100"), d("0.01"));
    x.sells[0].fees.clear();
    (x.proceeds, x.qty, x.step) = (sold(&x), Decimal::ZERO, Step::Selling);
    x
}

fn sql(path: &Path, text: &str) {
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(text).unwrap();
}

fn sent(cex: &Replay) -> Vec<Decimal> {
    cex.tape.withdrawn.lock().unwrap().iter().map(|w| w.amount).collect()
}

#[tokio::test]
async fn base_refusal_between_pieces_keeps_the_rest() {
    let path = dir("t613piece");
    let tape = || Tape {
        coin: Some(Decimal::ZERO).into(),
        moved: Some(Moved { hash: HASH.into(), credited: d("28") }),
        cash: d("100").into(),
        ..Default::default()
    };
    let start = async |set| start_with(&path, None, set).await.0;
    let (core, cex, _) = stand::stand(start, vec![], (tape(), tape())).await;
    let mut nets = bingx_usdt().0;
    nets.iter_mut().find(|n| n.asset == usdt()).unwrap().withdraw_max = Some(d("30"));
    core.inner.networks.write().unwrap().insert(v("bingx"), Arc::new(nets));
    join(&core, LEAD);
    for (id, usdt) in [(LEAD, "30"), (OTHER, "28.84")] {
        let mut x = selling(id, usdt);
        x.group = Some(Box::new(DealGroup::new(LEAD)));
        save(&core, &x).await;
        finish(&core, &mut x, Step::Closed, "продано").await;
    }
    // Запись о дошедшем куске (и всё после неё) база не принимает.
    sql(
        &path,
        &format!(
            "CREATE TRIGGER stop_613 BEFORE INSERT ON core_state WHEN NEW.kind = 'deal' AND NEW.id = '{LEAD}' \
             AND json_extract(NEW.body, '$.group.pieces.n') = 1 BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END"
        ),
    );
    dropped(&core, &CoinKey::of(&jct(LEAD).direction.asset), LEAD);
    let x = wait_deal(&core, LEAD, |x| matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. }))).await;
    let Some(UsdtReturn::NotReturned { why, amount, maybe_sent, .. }) = x.usdt_return else {
        panic!("ждали «не вернулись»");
    };
    assert!(why.contains("кусок 2 из 2") && why.contains("база не приняла запись"), "{why}");
    assert_eq!((sent(&cex), amount), (vec![d("29.42")], d("29.42")), "второй кусок не ушёл");
    assert_ne!(maybe_sent, Some(true), "второй кусок точно не уходил: {why}");
    sql(&path, "DROP TRIGGER stop_613");
    press(&core, ManualAction::UsdtRetry { deal_id: LEAD.into(), not_sent: None, small: false }).await.unwrap();
    wait_deal(&core, LEAD, |x| matches!(x.usdt_return, Some(UsdtReturn::Done { .. }))).await;
    assert!(matches!(deal(&core, LEAD).usdt_return, Some(UsdtReturn::Done { .. })));
    assert_eq!(sent(&cex), vec![d("29.42"), d("29.42")], "остаток — один раз");
}
