//! Файл: tests/universe_load_639.rs
//! Что делает: решение 639 — пул без курса встречного токена не стоит счёта и журнала на каждый вопрос (пулы
//! tests/data/routes_2026-10-29, настоящие Registry, Book и журнал):
//! - кривая считается один раз, сколько бы раз ни спросили глубину; курс появился — глубина есть, та же, что при расчёте с
//!   нуля, и кривая не пересчитана; состояние пула сменилось — кривая новая;
//! - «глубина не считается» — одна запись на причину, а не на токен; дальше — на 10-м, 100-м, 1000-м случае.
//!
//! Вход-фильтр проверок (сигнал «пул готов» не обходит весь реестр) — tests/dexdex_seed.rs; круги, ждущие проверки, —
//! tests/universe_select_wait_639.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, pools::{depth, progress, registry}, quote::rate}.

mod route_common;

use alloy_primitives::Address;

use arb::core::types::{PoolRef, PoolState};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::depth;
use arb::venues::bsc_dex::pools::depth_book::Depth;
use arb::venues::bsc_dex::pools::progress::Signals;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::quote::rate;
use route_common::*;

fn cake_wbnb() -> Entry {
    let got = load("tests/data/routes_2026-10-29");
    v3(&got, "CAKE-WBNB pcs_v3", true, 50, 2500, (-8, -2), CAKE_WBNB_PCS, CAKE, WBNB)
}

fn wbnb_usdt() -> Entry {
    v2(&load("tests/data/routes_2026-10-29"), "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT)
}

/// Глубина CAKE–WBNB по книге реестра.
fn ask(p: &Parts, reg: &Registry) -> Result<Depth, String> {
    let e = reg.entry(&PoolRef::Contract(CAKE_WBNB_PCS)).unwrap();
    reg.depth().depth(&p.ctx, reg, &p.tokens, &e, 18)
}

#[tokio::test]
async fn curve_of_an_unrated_pool_is_counted_once() {
    let p = parts().await;
    let reg = Registry::universe("bsc_dex", None);
    reg.put(cake_wbnb());
    for _ in 0..5 {
        assert!(ask(&p, &reg).unwrap_err().contains("нет достоверного неспящего пула"));
    }
    assert_eq!(reg.depth().calcs(), 1, "кривая — один раз на пять вопросов");
    // Курс появился: глубина — из той же кривой и равна расчёту с нуля.
    reg.put(wbnb_usdt());
    let got = ask(&p, &reg).expect("курс есть");
    assert_eq!(reg.depth().calcs(), 1, "кривая пересчитана, хотя пул не менялся");
    let clean = Registry::universe("bsc_dex", None);
    clean.put(wbnb_usdt());
    clean.put(cake_wbnb());
    assert_eq!(got, ask(&p, &clean).unwrap());
    // Курс ушёл, пул сменил состояние — прежняя кривая не годится.
    let rate = PoolRef::Contract(WBNB_USDT_V2);
    reg.update(&rate, |e| e.valid = false).unwrap();
    assert!(ask(&p, &reg).is_err());
    reg.update(&PoolRef::Contract(CAKE_WBNB_PCS), |e| match &mut e.pool.state {
        PoolState::V3 { liquidity, .. } => *liquidity /= 2,
        s => panic!("не V3: {s:?}"),
    })
    .unwrap();
    let before = reg.depth().calcs();
    assert!(ask(&p, &reg).is_err() && ask(&p, &reg).is_err());
    assert_eq!(reg.depth().calcs(), before + 1, "новое состояние — новая кривая, и тоже одна");
}

#[tokio::test]
async fn one_record_per_reason_not_per_token() {
    let p = parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    let mut pools = p.pools(tx);
    pools.reg = Registry::universe("bsc_dex", None);
    let got = load("tests/data/routes_2026-10-29");
    pools.reg.put(cake_wbnb());
    pools.reg.put(v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE));
    // Встречные токены разные (WBNB и CAKE), причина одна.
    for a in [CAKE_WBNB_PCS, CAKE_BTCB_UNI] {
        assert!(depth::deep(&pools, &PoolRef::Contract(a)).await, "без глубины пул слушается полностью");
    }
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    let said: Vec<&str> = all.iter().filter(|e| e.message.starts_with("Глубина пула не считается")).map(|e| e.message.as_str()).collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("встретилась 1 раз"), "{}", said[0]);
    // Тысяча токенов — четыре записи; другая причина — своя.
    let s = Signals::default();
    let why = |n: u32| rate::no_route(&p.ctx, Address::from_word(alloy_primitives::keccak256(n.to_be_bytes()))).message;
    let told: Vec<u64> = (0..1000).filter_map(|n| s.tenfold(&why(n))).collect();
    assert_eq!(told, [1, 10, 100, 1000]);
    assert_eq!(s.tenfold("не задана dex.depth_band_pct"), Some(1));
}
