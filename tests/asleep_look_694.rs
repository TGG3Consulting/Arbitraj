//! Файл: tests/asleep_look_694.rs
//! Что проверяет: решение 694, П2 — спящий пул, который пачка и так читает каждым блоком, назван на пробуждение сразу, как у него
//! появились цена или ликвидность (pools/asleep_judge.rs look), без запросов к узлу; без цены, на паузе и без курса встречной монеты —
//! не назван. Lista проходит путь целиком: чтение блока → пересмотр пачки → одно чтение после подписки → бодрствует.
//!
//! Записи: Metric WBNB/USDT — tests/data/metric_2026-11-15, ElfomoFi и Lista — market_asleep_2026-12, CAKE/WBNB — routes_2026-10-29.
//! Составлено: «до» у Metric — та же запись без цены, как отвечает откат провайдера; у Lista «снята пауза» — ответ paused() = 0 вместо
//! записанной единицы. Кто вызывает: cargo test. От чего зависит: tests/asleep_common.

mod asleep_common;
mod route_common;

use alloy_primitives::{Address, U256};
use serde_json::Value;

use arb::core::types::{LadderPoint, OraclePmmData, PoolRef, PoolState};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{asleep_judge, load_metric, per_block};
use asleep_common::{HEAD, Stand, USDT, answers, file, sleeping, stand, text, with};
use route_common::{CAKE_WBNB_PCS, WBNB_USDT_V2, parts};

const WBNB: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";

fn word(v: &str, i: usize) -> U256 {
    U256::from_str_radix(&v[2 + 64 * i..66 + 64 * i], 16).unwrap()
}

/// Пачка из одного спящего пула прочитана на голове в состоянии `state`. Возвращает: назван ли пул.
async fn named(s: &Stand, e: &Entry, state: PoolState) -> bool {
    let (_g, m, _r) = s.batch(std::slice::from_ref(e)).await;
    let r = &e.pool.reference;
    s.p.reg.update(r, |x| (x.pool.state, x.synced_block) = (state, HEAD)).unwrap();
    s.net.asked();
    asleep_judge::look(&s.p, &m, HEAD).await;
    assert!(s.net.asked().is_empty(), "проверка спросила узел");
    assert!(s.entry(r).asleep, "пул будит только пересмотр пачки");
    !s.p.reg.depth().held().risen().take([r].into_iter()).is_empty()
}

/// Metric WBNB/USDT: цена и ответы пула в обе стороны — записанные; `priced` = false — цены нет.
fn metric(priced: bool) -> PoolState {
    let rec = |n: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(format!("tests/data/metric_2026-11-15/{n}")).unwrap()).unwrap()
    };
    let (sim, wbnb): (Value, Address) = (rec("exec_sim.json"), WBNB.parse().unwrap());
    let points = |zero_for_one: bool| -> Vec<LadderPoint> {
        let l = sim["quoteMetric"].as_array().unwrap().iter();
        let mine = l.filter(|q| text(&q["pool"]).starts_with("0xf3eb") && q["zeroForOne"] == zero_for_one);
        mine.map(|q| LadderPoint { amount_in: text(&q["amountIn"]).parse().unwrap(), amount_out: text(&q["out"]).parse().unwrap() }).collect()
    };
    let price: u128 = text(&rec("probe.json")["pools"][0]["prices"][0]).parse().unwrap();
    let pair = (USDT.min(wbnb), USDT.max(wbnb));
    match priced {
        true => load_metric::state(pair, wbnb, wbnb, Some(price), points(false), points(true)),
        false => load_metric::state(pair, wbnb, wbnb, None, Vec::new(), Vec::new()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metric_is_named_when_its_price_returns() {
    let s = stand().await;
    let pool: Address = "0xf3eb104c0773d79f69cabf1da938153ce0efafd6".parse().unwrap();
    let e = sleeping("metric_omm", None, PoolRef::Contract(pool), WBNB, metric(false));
    s.p.reg.put(e.clone());
    assert!(!named(&s, &e, metric(false)).await, "без цены будить некого");
    assert!(named(&s, &e, metric(true)).await, "цена вернулась, а пул не назван");
}

/// Лесенки ElfomoFi пары № `i` записи: нулевой ответ точкой не считается, как у бота (elfomo/ladder.rs).
fn elfomo(i: usize) -> (Entry, PoolState) {
    let (x, book) = (file("pools.json")["elfomo"][i].clone(), answers());
    let (contract, coin): (Address, Address) = (text(&x["contract"]).parse().unwrap(), text(&x["coin"]).parse().unwrap());
    let (mut buy, mut sell) = (Vec::new(), Vec::new());
    for (k, v) in book.iter().filter(|(k, _)| k.starts_with(&format!("{contract:#x}:0x4aa06652"))) {
        let (data, out) = (&k[k.len() - 194..], word(v.as_ref().unwrap(), 0));
        let from: Address = format!("0x{}", &data[26..66]).parse().unwrap();
        let to: Address = format!("0x{}", &data[90..130]).parse().unwrap();
        let p = LadderPoint { amount_in: U256::from_str_radix(&data[130..194], 16).unwrap(), amount_out: out };
        match (from == USDT && to == coin, from == coin && to == USDT) {
            _ if out.is_zero() => {}
            (true, _) => buy.push(p),
            (_, true) => sell.push(p),
            _ => {}
        }
    }
    buy.sort_by_key(|p| p.amount_in);
    sell.sort_by_key(|p| p.amount_in);
    let state = PoolState::OraclePmm(Box::new(OraclePmmData {
        feasible: !buy.is_empty() || !sell.is_empty(),
        base_is_token0: coin < USDT,
        ladder_quote_in: buy,
        ladder_base_in: sell,
        ..Default::default()
    }));
    (sleeping("elfomofi", None, PoolRef::Member { contract, coin }, text(&x["coin"]), state.clone()), state)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn elfomo_is_named_only_when_it_quotes() {
    let s = stand().await;
    for (i, want) in [(0, false), (1, true)] {
        let (e, state) = elfomo(i);
        s.p.reg.put(e.clone());
        assert_eq!(named(&s, &e, state).await, want, "пара записи № {i}");
    }
}

/// Чтение блока в отладочной сборке глубже 2 МиБ — стек потоков, как у бота (src/runtime.rs).
#[test]
fn lista_wakes_on_the_block_its_pause_ends() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().thread_stack_size(4 << 20).build().unwrap();
    rt.block_on(async { tokio::spawn(Box::pin(lista())).await.unwrap() });
}

async fn lista() {
    let s = stand().await;
    let x = file("pools.json")["lista"][0].clone();
    let r = PoolRef::Contract(text(&x["pool"]).parse().unwrap());
    let unread = PoolState::V2 { reserve0: U256::ZERO, reserve1: U256::ZERO };
    let e = sleeping("lista_stableswap", None, r.clone(), text(&x["coin"]), unread);
    s.p.reg.put(e.clone());
    let (mut g, mut m, mut review) = s.batch(&[e]).await;

    // На паузе: блок прочитан, пул спит, пересмотра нет.
    assert!(per_block::on_head(&s.p, &m.pools, HEAD).await.is_ok());
    asleep_judge::look(&s.p, &m, HEAD).await;
    assert!(s.entry(&r).valid, "пул не прочитан: {:?}", s.net.missing());
    assert!(!s.review((&mut g, &mut m, &mut review)).await, "на паузе будить некого");

    s.net.put(format!("{:#x}:0x5c975abb", r.address()), Some(format!("0x{:064x}", 0)));
    s.head(HEAD + 1);
    assert!(per_block::on_head(&s.p, &m.pools, HEAD + 1).await.is_ok());
    asleep_judge::look(&s.p, &m, HEAD + 1).await;
    s.net.asked();
    assert!(s.review((&mut g, &mut m, &mut review)).await, "паузу сняли, а сигнала нет");
    assert!(m.deep[0] && !s.entry(&r).asleep, "пул спит");
    assert_eq!(s.net.asked().len(), 1, "память на голове: нужно только чтение после подписки");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_rate_wakes_nobody() {
    let s = with(parts().await, Default::default()).await;
    let r = PoolRef::Contract(CAKE_WBNB_PCS);
    let rate = PoolRef::Contract(WBNB_USDT_V2);
    let mut e = s.entry(&r);
    e.asleep = true;
    let state = e.pool.state.clone();
    s.p.reg.put(e.clone());
    s.p.reg.update(&rate, |x| x.valid = false).unwrap();
    assert!(!named(&s, &e, state.clone()).await, "курса WBNB нет, а пул назван");
    s.p.reg.update(&rate, |x| x.valid = true).unwrap();
    assert!(named(&s, &e, state).await, "курс вернулся, а пул не назван");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pool_not_read_on_this_block_is_not_judged() {
    let s = stand().await;
    let e = asleep_common::dpp(1);
    s.p.reg.put(e.clone());
    let (_g, m, _r) = s.batch(&[e]).await;
    asleep_judge::look(&s.p, &m, HEAD).await;
    assert!(s.p.reg.depth().held().risen().take(m.pools.iter().map(|x| &x.0.reference)).is_empty());
}
