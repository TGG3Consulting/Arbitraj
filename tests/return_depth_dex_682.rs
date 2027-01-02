//! Файл: tests/return_depth_dex_682.rs
//! Что делает: проверка механизма, не запись — решение 682 на синтетической площадке DEX (tests/return_depth_682_common/
//! pool.rs): две котировки, газ один раз, цена не выше цены соседа, мелкий пул, отказ второй котировки, затрата вне цены.
//! Уровни: 10 000 монет по 0,01, дальше по 0,008. Сосед — 8 000 монет, наших приходит 5 000.
//! Кто вызывает: cargo test. От чего зависит: arb::core (relay_part_target, return_depth), tests/deod_661_common.
mod deod_661_common;
mod return_depth_682_common;

use arb::core::relay_part_target::after;
use arb::core::relay_value::value_parts;
use arb::core::return_depth::Near;
use arb::core::types::PriceLevel;
use deod_661_common::*;
use return_depth_682_common::pool::{Pool, install};
use return_depth_682_common::*;
use rust_decimal::Decimal;

const N: &str = "5000";
const GAS: &str = "0.05";

fn curve() -> Vec<PriceLevel> {
    [level("0.0100", "10000"), level("0.0080", "100000")].concat()
}

async fn pool(name: &str, pct: &str, local: bool) -> (Stand, Pool) {
    let s = stand(&format!("682-dex-{name}-{local}"), level("0.004", "1000000")).await;
    s.units_known();
    *s.dex.0.bids.lock().unwrap() = curve();
    let p = install(&s, d(GAS), d(pct), local).await;
    put(&s.core, rider("682-N", "poloniex", "bsc_dex", "8000"));
    (s, p)
}

fn asked(p: &Pool) -> Vec<Decimal> {
    std::mem::take(&mut *p.asked.lock().unwrap())
}

/// Соседа нет — одна котировка на свой приход, как у прямого расчёта.
#[test]
fn alone_we_ask_once() {
    big(async {
        for local in [true, false] {
            let (s, p) = pool("alone", "0", local).await;
            drop_deal(&s.core, "682-N");
            let x = ours(N);
            let (got, part) = price(&s.core, &x, "bsc_dex", None).await;
            assert_eq!((asked(&p), part), (vec![d(N)], None));
            let old = value_parts(&s.core, &x.at, &v("bsc_dex"), &asset(), x.qty, None).await;
            assert_eq!((got, asked(&p)), (old, vec![d(N)]));
        }
    });
}

/// Все 13 000 монет — 124 USDT, соседу 80, нам 44 без газа одного обмена. Одновременно и подряд — одно и то же.
#[test]
fn our_part_is_the_difference_and_pays_gas_once() {
    big(async {
        for local in [true, false] {
            let (s, p) = pool("both", "0", local).await;
            let (got, part) = price(&s.core, &ours(N), "bsc_dex", None).await;
            let got = got.unwrap();
            assert_eq!((got.proceeds.round_dp(9), got.net.round_dp(9), part), (d("44"), d("43.95"), None));
            assert_eq!(asked(&p), vec![d("13000"), d("8000")]);
        }
    });
}

/// Между котировками пул подешевел: сосед получил бы по 0,005 — и мы не дороже.
#[test]
fn we_never_sell_dearer_than_the_neighbour() {
    big(async {
        for local in [true, false] {
            let (s, p) = pool("cap", "0", local).await;
            let shop = s.dex.clone();
            p.hooks.lock().unwrap().push_back(Box::new(|| ()));
            p.hooks.lock().unwrap().push_back(Box::new(move || *shop.0.bids.lock().unwrap() = level("0.005", "100000")));
            let got = price(&s.core, &ours(N), "bsc_dex", None).await.0.unwrap();
            assert_eq!((got.avg, got.proceeds, got.net.round_dp(9)), (d("0.005"), d("25"), d("24.95")));
        }
    });
}

/// Пул мельче, чем нужно на всех: нам — остаток; соседи забрали всё — цель оценена, выручки нет.
#[test]
fn a_shallow_pool_leaves_us_the_rest() {
    big(async {
        let (s, p) = pool("shallow", "0", true).await;
        *s.dex.0.bids.lock().unwrap() = level("0.01", "10000");
        let (got, part) = price(&s.core, &ours(N), "bsc_dex", None).await;
        assert_eq!((part.unwrap().0, got.unwrap().net.round_dp(9)), (d("2000"), d("19.95")));
        *s.dex.0.bids.lock().unwrap() = level("0.01", "7000");
        let (got, part) = price(&s.core, &ours(N), "bsc_dex", None).await;
        let got = got.unwrap();
        assert!(got.crowded && got.net <= Decimal::ZERO && part.is_none(), "{got:?}");
        assert!(asked(&p).contains(&d("13000")));
    });
}

/// Котировка на соседа не пришла — оценка как без него, причина в журнале с ID соседа; нового отказа нет.
#[test]
fn a_failed_pair_returns_the_old_estimate() {
    big(async {
        for local in [true, false] {
            let (s, p) = pool("fail", "0", local).await;
            *p.refuse.lock().unwrap() = Some(d("8000"));
            let (got, part) = price(&s.core, &ours(N), "bsc_dex", None).await;
            assert_eq!((got.unwrap().net, part), (d("49.95"), None));
            let said = journal(&s.core, "посчитать с ними не вышло").await;
            assert!(said.len() == 1 && said[0].contains("682-N") && said[0].contains("составлено тестом"), "{said:?}");
        }
    });
}

/// Единицы соседа не известны — расчёта с ним нет, запросов тоже; причина в журнале.
#[test]
fn unknown_units_do_not_guess() {
    big(async {
        let (s, p) = pool("units", "0", true).await;
        let near = Near { ids: "682-N".into(), off: Err("единиц нет".into()) };
        let got = after(&s.core, &ours(N), &v("bsc_dex"), &asset(), None, None, near, &arb::core::relay_target::Leg::default()).await;
        assert!(got.is_none() && asked(&p).is_empty());
        assert_eq!(journal(&s.core, "единиц нет").await.len(), 1);
    });
}

/// Условие DEX из шапки return_depth.rs: затрата вне цены (1 % от 124) вычитается из нашей части вся, и за соседа.
/// Это осторожная сторона; у площадок DEX бота вне цены только газ.
#[test]
fn a_cost_outside_the_price_is_paid_for_everyone() {
    big(async {
        let (s, _) = pool("pct", "0.01", true).await;
        let got = price(&s.core, &ours(N), "bsc_dex", None).await.0.unwrap();
        assert_eq!(got.net.round_dp(9), d("42.71"));
    });
}
