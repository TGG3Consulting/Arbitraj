//! Файл: tests/core_rest_claim_618.rs
//! Что делает: решение 618 (К5) — круг сверки закрывает решённую без монет сделку (credit_rest_park.rs close_empty) и
//! «Продано вручную» человека не стирают друг друга: хозяин записи — кто первым захватил её под замком
//! (manual_own/claim.rs take_empty / take). Живая сделка JCT (tests/sold_587_common), остановлена, монет 0.
//! - оба порядка по очереди; одновременно — много раз на четырёх потоках: принят ввод ⇒ сумма в сделке в памяти и в базе.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/sold_587_common. Моков нет.

mod sold_587_common;

use arb::core::Core;
use arb::core::credit_rest_park::close_empty;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::save;
use arb::core::manual_own::claim;
use arb::core::remain_others::Others;
use rust_decimal::Decimal;
use sold_587_common::base::{dir, start};
use sold_587_common::{d, deal, jct, sold, sold_manually};

const ROUNDS: usize = 100;

/// JCT со своей монетой (замок монеты у сделок теста — разный), решена без монет.
async fn empty(core: &Core, id: &str) {
    let mut x = jct(id);
    x.direction.asset.ticker = id.into();
    x.qty = Decimal::ZERO;
    save(core, &x).await;
}

async fn in_base(core: &Core, id: &str) -> Deal {
    let all: Vec<Deal> = arb::core::persist::load(&core.inner.deps.db, "deal")
        .await
        .unwrap();
    all.into_iter().find(|x| x.id == id).unwrap()
}

/// Круг сверки: на счёте 0, других нет.
async fn round(core: &Core, id: &str) {
    close_empty(core, id, Decimal::ZERO, &Others::default()).await;
}

#[tokio::test]
async fn one_owner_in_both_orders() {
    let (core, _j) = start(&dir("c618order"), None).await;
    empty(&core, "a1JCT").await;
    round(&core, "a1JCT").await;
    let x = deal(&core, "a1JCT");
    assert_eq!((x.step, x.human_sales.len()), (Step::Closed, 0));
    assert!(
        sold_manually(&core, "a1JCT", "5").await.is_err(),
        "уже закрыта"
    );
    // Круг захватил запись — ввод отклонён, пока он закрывает.
    empty(&core, "a2JCT").await;
    assert!(claim::take_empty(&core, "a2JCT").is_some());
    let e = sold_manually(&core, "a2JCT", "5").await.unwrap_err();
    assert!(e.contains("ведёт бот"), "{e}");
    assert!(claim::take_empty(&core, "a2JCT").is_none(), "второй захват");
    // Человек первый — круг не трогает его запись.
    empty(&core, "a3JCT").await;
    sold_manually(&core, "a3JCT", "5").await.unwrap();
    round(&core, "a3JCT").await;
    let x = deal(&core, "a3JCT");
    assert_eq!(
        (x.human_sales.len(), x.proceeds),
        (1, sold(&jct("x")) + d("5"))
    );
    // Монеты есть — не захватывается.
    save(&core, &jct("a4JCT")).await;
    assert!(claim::take_empty(&core, "a4JCT").is_none());
    assert_eq!(deal(&core, "a4JCT").step, Step::Halted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepted_input_is_never_erased() {
    let (core, _j) = start(&dir("c618race"), None).await;
    let mut accepted = 0;
    for n in 0..ROUNDS {
        let id = format!("r{n}JCT");
        empty(&core, &id).await;
        let (c, i) = (core.clone(), id.clone());
        let circle = tokio::spawn(async move { round(&c, &i).await });
        if n % 2 == 0 {
            tokio::task::yield_now().await;
        }
        let input = sold_manually(&core, &id, "5").await;
        circle.await.unwrap();
        for x in [deal(&core, &id), in_base(&core, &id).await] {
            let want = usize::from(input.is_ok());
            assert_eq!(
                (x.step, x.human_sales.len()),
                (Step::Closed, want),
                "{id}: {input:?}"
            );
            let sum = sold(&jct("x")) + if input.is_ok() { d("5") } else { d("0") };
            assert_eq!(x.proceeds, sum, "{id}");
        }
        accepted += usize::from(input.is_ok());
    }
    println!("ввод принят {accepted} из {ROUNDS}");
}
