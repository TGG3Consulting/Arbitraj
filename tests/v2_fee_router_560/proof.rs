//! Файл: tests/v2_fee_router_560/proof.rs
//! Что делает: решение 560 — доказательство комиссии на записи узла (блок 139565901, три пары BabyDogeSwap):
//! запрос роутеру (quote/quoter_calls.rs request) и getReserves побайтно равны записанным, разбор записанного ответа
//! равен записанному выходу, дробь бота из комиссии в долях 1e-6 равна (1e6 − p) / 1e6;
//! отрезок каждой из 18 точек — одно число, равное записанному transactionFee роутера той же пары и стороны;
//! доказательство по шести точкам пары даёт 0, 500 и 3000 долей 1e-6; формула бота с комиссией одной пары на точках
//! другой не проходит (6 сочетаний); комиссия разная по сторонам — причина «разная по сторонам»; горячий путь
//! (quote/pool_quote.rs swap) с найденной комиссией равен ответу роутера на всех 18 точках, а с общей комиссией DEX
//! 0,3 % у пары BABYDOGE/USDT сверка даёт расхождение (так пара и встала на паузу).
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod proof).
//! От чего зависит: arb::venues::bsc_dex::{check::v2_fee_proof, quote::{pool_quote, quoter, quoter_calls}, math::v2,
//! pools::abi_v2v3}, tests/v2_fee_router_560 (запись).
//! Настройки теста: dex.v2_fee_pct [babydogeswap] = 0.3 и dex.quoter_max_diff_pct = 0.11 — значения живого бота.

use alloy::sol_types::SolCall;
use alloy_primitives::{Bytes, U256};
use rust_decimal::Decimal;
use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::v2_fee_proof::{Point, holds, interval, prove};
use arb::venues::bsc_dex::math::v2;
use arb::venues::bsc_dex::pools::abi_v2v3::IV2Pair;
use arb::venues::bsc_dex::quote::quoter::{self, Judged};
use arb::venues::bsc_dex::quote::{pool_quote, quoter_calls};

use super::{DEX, Pair, ctx, entry, fee, fixture};

/// Точки стороны пары записи: `zero_in` — вход token0 («покупка» теста). Ошибок нет.
fn points(p: &Pair, zero_in: bool) -> Vec<Point> {
    let (r_in, r_out) = if zero_in {
        (p.reserves[0], p.reserves[1])
    } else {
        (p.reserves[1], p.reserves[0])
    };
    p.quotes
        .iter()
        .filter(|q| (q.token_in == p.tokens[0]) == zero_in)
        .map(|q| Point {
            x: q.amount,
            o: q.out,
            r_in,
            r_out,
        })
        .collect()
}

#[test]
fn every_recorded_point_fits_exactly_the_router_fee() {
    let f = fixture();
    let mut seen = 0;
    for p in &f.pairs {
        for (zero_in, keep) in [(true, p.keep[0]), (false, p.keep[1])] {
            for pt in points(p, zero_in) {
                assert_eq!(interval(&pt), Some((keep, keep)), "{}", p.name);
                seen += 1;
            }
        }
        assert_eq!(prove(&points(p, true), &points(p, false)), Ok(fee(p)));
    }
    assert_eq!(seen, 18);
}

#[test]
fn fee_of_one_pair_does_not_fit_another() {
    let f = fixture();
    let mut wrong = 0;
    for a in &f.pairs {
        for b in &f.pairs {
            let all: Vec<Point> = [points(b, true), points(b, false)].concat();
            if a.name == b.name {
                assert!(holds(fee(a), &all), "{}: своя комиссия проходит", a.name);
            } else {
                assert!(!holds(fee(a), &all), "{} на точках {}", a.name, b.name);
                wrong += 1;
            }
        }
    }
    assert_eq!(wrong, 6);
}

/// Это две записанные стороны РАЗНЫХ пар: token0 → token1 пары BABYDOGE/BNB (комиссия 3000) и token1 → token0 пары
/// ETH/BNB (комиссия 500); каждая точка целиком как записана. Функция работает над точками и про пары не знает.
#[test]
fn different_fee_by_sides_is_not_a_proof() {
    let f = fixture();
    let of = |name: &str| f.pairs.iter().find(|p| p.name == name).unwrap();
    let (buy, sell) = (points(of("BABYDOGE/BNB"), true), points(of("ETH/BNB"), false));
    let why = prove(&buy, &sell).unwrap_err();
    assert_eq!(
        why,
        "комиссия разная по сторонам: покупка 3000…3000, продажа 500…500 из 1e6"
    );
}

#[tokio::test]
async fn hot_path_with_found_fee_equals_router_on_every_point() {
    let f = fixture();
    let c = ctx("v2fee560-hot", &f).await;
    for (name, scope, v) in [
        ("dex.v2_fee_pct", Scope::Dex(DEX.into()), json!("0.3")),
        (
            "dex.quoter_max_diff_pct",
            Scope::Venue("bsc_dex".into()),
            json!("0.11"),
        ),
    ] {
        c.settings.set(name, scope, Some(v), "тест").await.unwrap();
    }
    for p in &f.pairs {
        let mut e = entry(p, "v2_fork", f.block);
        e.pool.fee_pips = Some(fee(p));
        for q in &p.quotes {
            let got = pool_quote::swap(&c, &e, q.token_in, true, q.amount).unwrap();
            assert!(got.complete);
            assert_eq!(got.amount_out, q.out, "{}", p.name);
        }
    }
    // Без найденной комиссии расчёт идёт по общей комиссии DEX 0,3 %: у пары с комиссией 0 — расхождение выше допуска.
    let p = f.pairs.iter().find(|p| p.name == "BABYDOGE/USDT").unwrap();
    let e = entry(p, "v2_fork", f.block);
    for q in &p.quotes {
        let local = pool_quote::swap(&c, &e, q.token_in, true, q.amount).unwrap();
        let j = quoter::judge(&c, local.amount_out, q.out, Decimal::ZERO).unwrap();
        let Judged::Diff { local, remote, .. } = j else {
            panic!("ждали расхождение: {j:?}");
        };
        assert!(local < remote && remote == q.out);
    }
}

#[tokio::test]
async fn recorded_requests_and_answers_are_what_the_bot_sends_and_reads() {
    let f = fixture();
    let c = ctx("v2fee560-request", &f).await;
    assert_eq!(f.pairs.len(), 3);
    let reserves = Bytes::from(IV2Pair::getReservesCall {}.abi_encode());
    for p in &f.pairs {
        let e = entry(p, "v2_fork", f.block);
        assert_eq!(p.quotes.len(), 6, "{}: три суммы в обе стороны", p.name);
        let key = (format!("{:#x}", p.addr), reserves.to_string());
        assert!(f.calls.contains_key(&key), "{}: getReserves", p.name);
        for q in &p.quotes {
            let (to, data) = quoter_calls::request(&c, &e, q.token_in, q.amount).unwrap();
            assert_eq!((to, data.to_string()), (f.router, q.data.to_lowercase()));
            let raw: Bytes = q.result.parse().unwrap();
            let got = quoter_calls::decode_input(&e, &raw, q.token_in, q.amount);
            assert_eq!(got, Some(q.out), "{}", p.name);
        }
        // Дробь бота из комиссии в долях 1e-6 равна (1e6 − p) / 1e6 — перекрёстным умножением.
        let pips = fee(p);
        let (n, d) = v2::fee_ratio(Decimal::from(pips) / Decimal::from(10_000u32)).unwrap();
        assert_eq!(
            n * U256::from(1_000_000u32),
            d * U256::from(1_000_000 - pips)
        );
    }
    let fees: Vec<u32> = f.pairs.iter().map(fee).collect();
    assert_eq!(fees, [0, 500, 3000], "BABYDOGE/USDT, ETH/BNB, BABYDOGE/BNB");
}
