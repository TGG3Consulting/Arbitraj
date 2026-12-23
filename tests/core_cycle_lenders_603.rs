//! Файл: tests/core_cycle_lenders_603.rs
//! Что проверяет: решение 603 — предел дешёвого кредитора внутри отрезка входов цикла (замечание И1 критика к 599): на нём
//! комиссия займа растёт скачком. Циклы — записанные пулы (tests/cycle_common), выбор кредитора и пределы — код
//! адаптера (quote/flash_pick.rs pick, limits) на книге из двух кредиторов сценария (дешёвый с пределом, дорогой без):
//! - пределы в изломах входа (Params.buy_breaks): найденный вход не хуже предела и следующего шага, не хуже прежнего
//!   подбора, а где вершина — на пределе, лучше больше чем на 1 USDT;
//! - секущие: между посчитанными точками прибыль не выше верха, в том числе у предела;
//! - занятый шагами и непрочитанный кредитор в пределы не входят; книги нет (режим кошелька) — изломов нет.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_search, cycle_topup, cycle_curve}, quote/{flash_pick, flash_book}.rs.

mod cycle_common;
mod route_common;
mod size_common;

use alloy_primitives::{Address, U256};
use arb::core::cycle_curve::point;
use arb::core::cycle_topup::run;
use arb::core::size::{Curve, Fail, Point};
use arb::core::size_mode::{Mode, Rule};
use arb::core::size_search::search;
use arb::core::types::CycleQuote;
use arb::venues::bsc_dex::exec::flash::Lender;
use arb::venues::bsc_dex::num::{to_decimal, to_units};
use arb::venues::bsc_dex::quote::flash_book::{Fee, Offer, Row};
use arb::venues::bsc_dex::quote::flash_pick::{limits, pick};
use cycle_common::{RecCycle, Scene, params};
use rust_decimal::Decimal;

/// Кривая цикла с книгой займа: комиссия — у выбранного кредитора.
struct Loan<'a> {
    inner: RecCycle<'a>,
    rows: Vec<Row>,
}

fn dec(v: U256) -> Decimal {
    to_decimal(v, 18).unwrap()
}

#[async_trait::async_trait]
impl Curve for Loan<'_> {
    type Data = CycleQuote;

    async fn at(&mut self, qty: Decimal) -> Result<Point<CycleQuote>, Fail> {
        let mut c = self.inner.at(qty).await?.data;
        let p = pick(&self.rows, to_units(qty, 18).unwrap(), &[], &[]).map_err(Fail::TooLarge)?;
        c.loan_fee_base = dec(p.fee);
        c.loan_limits = limits(&self.rows, &[]).into_iter().map(dec).collect();
        Ok(point(qty, c))
    }
}

fn row(line: &str, available: u64, fee: Fee) -> Row {
    let one = U256::from(10u64).pow(U256::from(18u8));
    let offer = Offer {
        available: U256::from(available) * one,
        fee,
    };
    (Lender::parse(line).unwrap(), Ok(offer))
}

const CHEAP: &str = "balancer_v2 0x00000000000000000000000000000000000000c1";
const DEAR: &str = "aave_v3 0x00000000000000000000000000000000000000d2";

#[tokio::test]
async fn cheap_lender_limit_is_a_break() {
    let s = Scene::load().await;
    let (mut most, mut checked) = (Decimal::ZERO, 0);
    for k in [1, 100] {
        for (name, legs) in s.cycles(k) {
            for (cheap, limit) in [(0u128, 700u64), (5, 2_500), (0, 9_000), (0, 30_000)] {
                let mut c = Loan {
                    inner: RecCycle {
                        ctx: s.ctx(),
                        legs: &legs,
                        cost: Decimal::new(5, 2),
                        fee: Fee::Zero,
                        loan_in_goal: true,
                        evals: 0,
                    },
                    rows: vec![
                        row(DEAR, 1_000_000, Fee::Bps(30)),
                        row(CHEAP, limit, Fee::Bps(cheap)),
                    ],
                };
                let old = search(&mut c, &params(50_000.into()))
                    .await
                    .expect("подбор")
                    .best;
                let mut p = params(50_000.into());
                p.buy_breaks.clone_from(&old.data.loan_limits);
                assert_eq!(
                    p.buy_breaks,
                    [Decimal::from(limit), Decimal::from(1_000_000)]
                );
                let rule = Rule {
                    mode: Mode::Record,
                    gap: None,
                    extra: None,
                    need: None,
                };
                let (f, dots) = run(&mut c, &p, rule).await.expect("подбор");
                let new = f.best;
                assert!(
                    new.profit >= old.profit - Decimal::new(1, 2),
                    "{name} ÷{k} {limit}: хуже прежнего"
                );
                for x in [Decimal::from(limit), Decimal::from(limit) + p.step] {
                    if let Ok(at) = c.at(x).await {
                        assert!(
                            new.profit >= at.profit,
                            "{name} ÷{k}: предел {x} лучше найденного"
                        );
                    }
                }
                println!(
                    "{name} ÷{k} предел {limit}: {} → {}",
                    old.profit, new.profit
                );
                most = most.max(new.profit - old.profit);
                let Some((sec, _)) = dots else {
                    assert_eq!(name, "V3 → V3", "верха нет только при повторе пула");
                    continue;
                };
                for i in 0..sec.dots.len() - 1 {
                    let Some(g) = sec.gap(i).expect("верх") else {
                        continue;
                    };
                    let (a, b) = (sec.dots[i].x, sec.dots[i + 1].x);
                    let near = [
                        a + p.step,
                        b - p.step,
                        (a + b) / Decimal::TWO,
                        Decimal::from(limit),
                    ];
                    for x in near.into_iter().filter(|x| *x > a && *x < b) {
                        let q = c.at(x.round_dp(9)).await.expect("внутри отрезка");
                        assert!(
                            q.profit <= g.u,
                            "{name} ÷{k} {x}: {} выше {}",
                            q.profit,
                            g.u
                        );
                        checked += 1;
                    }
                }
            }
        }
    }
    println!("наибольший выигрыш {most}, сверено с секущими {checked}");
    assert!(
        most > Decimal::ONE,
        "предел ни разу не был вершиной: {most}"
    );
    assert!(checked > 500);
}

#[test]
fn limits_skip_busy_and_unread() {
    let one = |n: u64| U256::from(n) * U256::from(10u64).pow(U256::from(18u8));
    let mut rows = vec![row(DEAR, 50, Fee::Bps(9)), row(CHEAP, 7, Fee::Zero)];
    assert_eq!(limits(&rows, &[]), [one(7), one(50)]);
    let busy: Address = "0x00000000000000000000000000000000000000c1"
        .parse()
        .unwrap();
    assert_eq!(limits(&rows, &[busy]), [one(50)]);
    rows[0].1 = Err("не прочитан".into());
    assert_eq!(limits(&rows, &[busy]), Vec::<U256>::new());
    assert!(limits(&[], &[]).is_empty(), "режим кошелька — изломов нет");
}
