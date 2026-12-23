//! Файл: tests/qpause_581_order.rs
//! Что делает: решение 581 (Б1, правило владельца «перед ордером ни одного нового запроса») на записях двух блоков
//! Ethereum (tests/data/qpause_581_order: фоновый N и блок перед сделкой H) — настоящие загрузчики через локальный узел,
//! который отвечает только записью (tests/qpause_581_order/node.rs) и считает запросы и последовательные шаги:
//! - три пути — цикл (quote/cycle_legs.rs fresh_at), перечитывание (pools/order_read.rs refresh — его зовёт
//!   exec/quoter_refetch.rs), твёрдая котировка YieldBasis (pools/yield_basis_quotes.rs firm) — не больше BASE;
//! - BASE — запросы и шаги загрузчика вида до решения 581 (8f4cb0e8b, посчитано по коду: заголовок, привязка рынка, две
//!   лесенки; код контрактов сверен раньше на этом же блоке); режим без формулы (order_read::off) — тот же счёт;
//! - формула перед сделкой доказана на тех же сторонах и точках, что фоновым чтением на H;
//! - малая dex.load_batch, пустой фон и сменившийся адрес — запросов столько же, лесенка та же, потеря — в журнале.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{pools, quote::cycle_legs, parts}, config/first_run_dex.json (настройки DEX).
//! Настройки (задаёт stand): узел — петля; dex.* видов — из config/first_run_dex.json, dex.pmm_ladder_counter = нет.

mod route_common;
#[path = "qpause_581_order/node.rs"]
mod node;
#[path = "qpause_581_order/stand.rs"]
mod stand;

use std::sync::Arc;

use alloy_primitives::{Address, U256};
use arb::core::types::yield_basis_crypto::Fee;
use arb::core::types::{DexCycle, LadderPoint, PoolState, VenueId};
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::pools::yield_basis_quotes;
use arb::venues::bsc_dex::quote::cycle_legs;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use stand::stand;

/// До решения 581 (8f4cb0e8b): (запросов, шагов) чтения пула вида.
const BASE: [(&str, (usize, usize)); 4] =
    [("ambient", (4, 4)), ("fluid", (5, 4)), ("llamma", (6, 5)), ("yb-crypto", (6, 5))];
const VIRTUAL: (usize, usize) = (7, 6);

fn base(title: &str) -> (usize, usize) {
    BASE.iter().find(|(k, _)| title.starts_with(k)).map_or(VIRTUAL, |b| b.1)
}

type Seen = ([Vec<LadderPoint>; 2], [bool; 2], [usize; 2]);
/// Лесенка, доказанность и число доказанных точек состояния.
fn seen(e: &Entry) -> Seen {
    let (levels, exact, proven) = match &e.pool.state {
        PoolState::Ambient(s) => (s.levels.clone(), s.exact, s.proven),
        PoolState::Llamma(s) => (s.levels.clone(), s.exact, s.proven),
        PoolState::FluidDexLite(s) => (s.levels.clone(), s.exact, [0; 2]),
        PoolState::YieldBasisPool(s) => (s.levels.clone(), s.exact, [0; 2]),
        _ => panic!("вид без формулы"),
    };
    (levels, exact, [0, 1].map(|i| if exact[i] { proven[i] } else { 0 }))
}

/// Фон, с которого сменилось то, что перед сделкой только сверяется, и причина в журнале: политика, контракт цены центра,
/// код AMM. None — у вида такого нет.
fn moved(mut e: Entry) -> Option<(Entry, &'static str)> {
    let why = match &mut e.pool.state {
        PoolState::YieldBasisPool(s) => {
            let Fee::V3(set) = &mut s.crypto.as_mut()?.fee else {
                return None;
            };
            set.take()?;
            "код новой политики"
        }
        PoolState::FluidDexLite(s) => {
            s.formula.as_mut()?.dex_variables ^= U256::ONE << 63usize;
            "контракт внешней цены центра"
        }
        PoolState::Llamma(s) => {
            s.runtime.0[0] ^= 1;
            "код AMM"
        }
        _ => return None,
    };
    Some((e, why))
}

fn signal() -> DexCycle {
    let zero = Decimal::ZERO;
    DexCycle {
        venue: VenueId("eth_dex".into()), base: Address::ZERO, base_ticker: "USDT".into(), input: zero, output: zero,
        gross_profit: zero, gas_units: 0, gas_bnb: zero, tip_bnb: zero, bnb_cost: zero, bnb_cost_in_base: None,
        net_profit: None, hops: vec![], executable: true, exec_note: None, block: 0, flash: None,
    }
}

async fn case(rec: Arc<Value>, c: Value) {
    let t = c["title"].as_str().unwrap();
    let s = stand(&rec, &c, 200).await;
    assert!(seen(&s.bg).1.contains(&true), "{t}: в фоне нет формулы");
    let off = s.off().await;
    assert_eq!(s.node.take(), base(t), "{t}: до 581");
    let full = s.full().await;
    let was = s.node.take();
    let order = s.order().await;
    let now = s.node.take();
    println!("{t}: до 581 {:?}, фоном и раньше перед сделкой {was:?}, теперь перед сделкой {now:?}, {:?}", base(t), seen(&order).1);
    assert_eq!(now, base(t), "{t}: перечитывание");
    assert_eq!(seen(&order), seen(&full), "{t}: формула перед сделкой = фоновой на том же блоке");
    assert_eq!(seen(&off), (seen(&full).0, [false; 2], [0; 2]), "{t}");
    let q = s.p.quoting();
    cycle_legs::fresh_at(&q, &signal(), vec![s.bg.clone()], s.h).await.unwrap();
    assert_eq!(s.node.take(), base(t), "{t}: цикл");
    if t.starts_with("yb") {
        let at = json!({"blockHash": rec["blocks"][s.h.to_string()]["header"]["hash"], "requireCanonical": true});
        let st = yield_basis_quotes::firm(&q.ctx, &q.tokens, &q.reg, &s.bg, &at).await.unwrap();
        assert!(matches!(st, PoolState::YieldBasisPool(p) if p.crypto.is_none() && p.virtual_pool.is_none()));
        assert_eq!(s.node.take(), (base(t).0 - 1, base(t).1 - 1), "{t}: твёрдая котировка (заголовок — у вызывающего)");
    }
    let empty = Registry::default();
    assert_eq!(seen(&s.order_in(&empty).await).1, [false; 2], "{t}: фона нет");
    assert_eq!(s.node.take(), base(t), "{t}: фона нет");
    if let Some((other, why)) = moved(s.bg.clone()) {
        empty.put(other);
        assert_eq!(seen(&s.order_in(&empty).await).1, [false; 2], "{t}: {why}");
        assert_eq!(s.node.take(), base(t), "{t}: {why}");
        assert!(s.journaled(why).await, "{t}: в журнале нет причины «{why}»");
    }
    let narrow = stand(&rec, &c, 12).await;
    let off = narrow.off().await;
    let want = narrow.node.take();
    assert_eq!(seen(&narrow.order().await).0, seen(&off).0, "{t}: малая пачка");
    assert_eq!(narrow.node.take(), want, "{t}: малая пачка");
}

#[tokio::test]
async fn order_reads_are_not_more_than_before_581() {
    for name in [
        "order_live_26693769_26693773.json.gz",
        "order_ambient_26587996_26588000.json.gz",
        "order_fluid_25928915_25928919.json.gz",
    ] {
        let rec = Arc::new(node::record(name));
        for c in rec["cases"].as_array().unwrap() {
            case(rec.clone(), c.clone()).await;
        }
    }
}
