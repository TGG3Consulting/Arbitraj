//! Файл: tests/dexdex_shared_feed.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX, Б1 п. 2 и Г-11 проекта: «в экземпляре с биржами лента квитанций и
//! голова — общие с рынком, своих не заводить; без рынка — свои») на ЖИВОЙ записи квитанций узла BNB Chain
//! (tests/data/receipts_2026-10-25, рекордер tests/recorders/record_receipts.js; блок 129702218 — создание пары
//! PancakeSwap V2, окно 129702236–129702239 — события пулов CAKE):
//! (1) связь с рынком (universe_link.rs LinkCell): подписка на рынок публикует свою ленту и голову — Pools вселенной
//!     (universe_pools.rs build) получают ту же ленту: фильтр вселенной «события создания фабрики, любая пара»
//!     (universe_watch.rs) получает лог PairCreated из той же раздачи блока, что и подписки пулов рынка — свои логи;
//!     одна лента на процесс (раздаёт рынок, вселенная только добавила фильтр);
//! (2) разбор лога вселенной (universe_tail.rs parse) — пара и адрес пула из события без условия «встречный — USDT»;
//! (3) рынок остановлен (clear) — связи нет: Pools вселенной со своей лентой; раздача рыночной ленты им не приходит;
//! (4) суд по review-2b, Б1: пропуск блока между записанными блоками окна — «сброс» рынка снимается, когда перечитали
//!     пачки РЫНКА, при любом числе «соединений» вселенной (они в последователе, node/receipts_follow.rs); у вселенной
//!     свой «сброс» — снимается, когда перечитали её пачки;
//! (5) суд «Перепроверка 2б» (а): момент получения логов подписками рынка (от входа в раздачу до последнего лога блока у
//!     задачи-читателя) без последователя и с ним (30 пачек вселенной как в коде), с паузой между блоками и на догоне,
//!     прогоны чередуются: медиана не хуже × 1,10 + 30 мкс, p99 — × 1,5 + 300 мкс (шум раннера); цифры — строка
//!     «раздача рынку замер» в журнале прогона.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/receipts_common, tests/route_common (окружение Parts), arb::venues::bsc_dex::{universe_link,
//! pools::{universe_pools, universe_tail, families}, node::{receipts_chain, log_filter}}.

mod receipts_common;
mod route_common;

use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256};
use serde_json::{Value, json};

use arb::venues::bsc_dex::node::events_lag::EventsLag;
use arb::venues::bsc_dex::node::log_filter::Filter;
use arb::venues::bsc_dex::node::receipts::Feed;
use arb::venues::bsc_dex::node::receipts_chain::{logs_of, route};
use arb::venues::bsc_dex::pools::group::{Topics, filter};
use arb::venues::bsc_dex::pools::{families, universe_pools, universe_tail};
use receipts_common::{filters, load, our_pools, result};

/// Логи блока создания пары из записи и тема PairCreated. Ошибок нет.
fn created_block() -> (u64, Vec<Value>, B256) {
    let rec = load("responses.json");
    let calls = load("calls.json");
    let n = rec["created"].as_u64().unwrap();
    let logs = logs_of(result(&rec, &format!("receipts {n}")).as_array().unwrap());
    let topic: B256 = calls["created_topics"]["PairCreated"].as_str().unwrap().parse().unwrap();
    (n, logs, topic)
}

#[tokio::test]
async fn universe_shares_market_feed_and_gets_its_own_logs() {
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    let market = p.pools(tx);
    assert!(p.market_link.get().is_none(), "до подписки на рынок связи нет");
    p.market_link.publish(&market);
    let link = p.market_link.get().expect("связь опубликована");
    let u = p.universe();
    let (utx, _urx) = tokio::sync::mpsc::channel(64);
    let uni = universe_pools::build(&p, &u, utx, Some(&link));
    let (n, logs, topic) = created_block();
    let factory: Address = logs
        .iter()
        .find(|l| l["topics"][0].as_str().and_then(|s| s.parse::<B256>().ok()) == Some(topic))
        .expect("в записанном блоке есть PairCreated")["address"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // Рынок: подписки пулов CAKE (как pools/group.rs); вселенная: события создания фабрики, любая пара.
    let pools = our_pools();
    let market_conn = market.feed.open_idle();
    let mut by: std::collections::HashMap<&str, Vec<_>> = std::collections::HashMap::new();
    for f in &pools {
        by.entry(f.family.id).or_default().push(f);
    }
    let mut market_subs: Vec<_> = by
        .values()
        .map(|v| market_conn.subscribe(&json!(["logs", filter(v, Topics::Full)])).unwrap())
        .collect();
    let uni_conn = uni.feed.open_idle();
    let mut uni_sub = uni_conn.subscribe(&json!(["logs", { "address": [factory], "topics": [[topic]] }])).unwrap();
    // Раздаёт ОДНА лента — рыночная: рынку, затем последователю вселенной (своей задачей — ждём её).
    market.feed.deliver_then_follow(logs.clone(), n);
    let mut got: Vec<Log> = Vec::new();
    for _ in 0..200 {
        while let Ok(raw) = uni_sub.rx.try_recv() {
            got.push(serde_json::from_str(raw.get()).unwrap());
        }
        if !got.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let want = logs.iter().filter(|l| Filter::new(&json!({ "address": [factory], "topics": [[topic]] })).matches(l)).count();
    assert!(want > 0 && got.len() == want, "фильтр вселенной получил {} из {want} своих логов", got.len());
    // Рынок получил ровно свои логи (тот же расчёт, что у раздачи).
    let fs = filters(&pools);
    let refs: Vec<&Filter> = fs.iter().collect();
    let mine = route(&refs, &logs).1.len();
    let mut m = 0;
    for s in &mut market_subs {
        while s.rx.try_recv().is_ok() {
            m += 1;
        }
    }
    assert_eq!(m, mine, "подписки рынка получили не свои логи");
    // Разбор вселенной: пара и пул — из события, любая пара (нет условия «встречный — USDT»).
    let src = universe_tail::Source {
        address: factory,
        topic,
        v4: false,
        family: families::make("pancakeswap_v2", "pancakeswap_v2").unwrap(),
    };
    let found = universe_tail::parse(&p.ctx, std::slice::from_ref(&src), &got);
    assert_eq!(found.len(), got.len(), "разбор вселенной потерял событие создания");
    assert!(found.iter().all(|x| x.token0 < x.token1 && !x.address.is_zero() && x.id.is_none()));
}

#[tokio::test]
async fn without_market_universe_has_own_feed() {
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    let market = p.pools(tx);
    p.market_link.publish(&market);
    p.market_link.clear();
    assert!(p.market_link.get().is_none(), "остановка рынка не сняла связь");
    let u = p.universe();
    let (utx, _urx) = tokio::sync::mpsc::channel(64);
    let uni = universe_pools::build(&p, &u, utx, None);
    let (n, logs, topic) = created_block();
    let conn = uni.feed.open_idle();
    let mut sub = conn.subscribe(&json!(["logs", { "topics": [[topic]] }])).unwrap();
    market.feed.deliver_then_follow(logs.clone(), n);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(sub.rx.try_recv().is_err(), "своя лента вселенной получила раздачу рыночной");
    // Своя лента раздаёт сама.
    uni.feed.deliver(&logs, n);
    assert!(sub.rx.try_recv().is_ok());
}

/// Б1: пропуск блока — рынок снимает «сброс» по своим пачкам, вселенная — по своим.
#[tokio::test]
async fn market_resync_does_not_wait_for_universe_links() {
    let rec = load("responses.json");
    let w: Vec<u64> = rec["window"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).collect();
    let block = |n: u64| logs_of(result(&rec, &format!("receipts {n}")).as_array().unwrap());
    let market_lag = EventsLag::default();
    let uni_lag = EventsLag::default();
    let feed = Feed::with_lag(market_lag.clone());
    let follower = feed.follower(uni_lag.clone(), None);
    let market = feed.open_idle();
    let uni: Vec<_> = (0..200).map(|_| follower.open_idle()).collect();
    feed.deliver_then_follow(block(w[0]), w[0]);
    // Пропуск блока w[1] (как skip_to_head ленты): пересинхрон, затем раздача w[2].
    feed.request_resync();
    feed.deliver_then_follow(block(w[2]), w[2]);
    assert!(market_lag.held(), "пропуск блока не поставил «сброс» рынка");
    for _ in 0..200 {
        if uni_lag.held() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(uni_lag.held(), "пропуск блока не поставил «сброс» вселенной — она котировала бы по старым данным");
    // Пачка рынка перечитала пулы — «сброс» рынка снят, хотя 200 «соединений» вселенной ещё не перечитали.
    market.resynced(market.resync_epoch());
    assert!(!market_lag.held(), "«сброс» рынка ждёт перечитывания пулов вселенной (Б1)");
    assert!(uni_lag.held(), "«сброс» вселенной снят до перечитывания её пачек");
    for h in &uni {
        h.resynced(h.resync_epoch());
    }
    assert!(!uni_lag.held(), "«сброс» вселенной не снят после перечитывания её пачек");
}

/// Один прогон раздачи блоков записи: задержка «вход в раздачу → последний лог блока получен задачей-читателем подписки
/// рынка» по каждому блоку (мкс). `follow` — последователь вселенной (настройки предела счёта, число пачек вселенной);
/// `pause` — пауза между блоками (None — догон: блоки подряд). Ошибок нет.
async fn round(
    blocks: &[(u64, Vec<Value>)],
    market: &[Value],
    universe: &[Value],
    follow: Option<(&arb::settings::store::Store, usize)>,
    pause: Option<std::time::Duration>,
) -> Vec<u128> {
    use std::time::Instant;
    let feed = Feed::with_lag(EventsLag::default());
    let conn = feed.open_idle();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, Instant)>();
    for fv in market {
        let mut sub = conn.subscribe(&json!(["logs", fv])).unwrap();
        let tx = tx.clone();
        tokio::spawn(async move {
            while let Some(raw) = sub.rx.recv().await {
                let at = Instant::now();
                let v: Value = serde_json::from_str(raw.get()).unwrap();
                let n = u64::from_str_radix(v["blockNumber"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
                let _ = tx.send((n, at));
            }
        });
    }
    // Подписки вселенной как в коде: пачки пулов (фильтры pools/group.rs) и наблюдатель событий создания; их приёмники
    // живы, но не читаются (раздача последователя идёт полностью).
    let mut keep = Vec::new();
    if let Some((store, batches)) = follow {
        let f = feed.follower(EventsLag::default(), Some(store.clone()));
        for _ in 0..batches {
            let h = f.open_idle();
            let subs: Vec<_> = universe.iter().map(|fv| h.subscribe(&json!(["logs", fv])).unwrap()).collect();
            keep.push((h, subs));
        }
    }
    let want: Vec<usize> = blocks
        .iter()
        .map(|(_, l)| market.iter().map(|fv| l.iter().filter(|x| Filter::new(fv).matches(x)).count()).sum())
        .collect();
    let mut t0 = std::collections::HashMap::new();
    let mut last: std::collections::HashMap<u64, (usize, Instant)> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for ((n, l), w) in blocks.iter().zip(&want) {
        let copy = l.clone();
        let t = Instant::now();
        feed.deliver_then_follow(copy, *n);
        t0.insert(*n, (t, *w));
        if let Some(p) = pause
            && *w > 0
        {
            while last.get(n).map_or(0, |x| x.0) < *w {
                let (b, at) = rx.recv().await.unwrap();
                let e = last.entry(b).or_insert((0, at));
                e.0 += 1;
                e.1 = e.1.max(at);
            }
            tokio::time::sleep(p).await;
        }
    }
    for (n, (_, w)) in &t0 {
        while last.get(n).map_or(0, |x| x.0) < *w {
            let (b, at) = rx.recv().await.unwrap();
            let e = last.entry(b).or_insert((0, at));
            e.0 += 1;
            e.1 = e.1.max(at);
        }
    }
    for (n, (t, w)) in &t0 {
        if *w > 0 {
            out.push(last[n].1.duration_since(*t).as_micros());
        }
    }
    drop(keep);
    out
}

/// Медиана и p99 (мкс). Ошибок нет.
fn stats(mut v: Vec<u128>) -> (u128, u128) {
    v.sort_unstable();
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.99))
}

/// Суд «Перепроверка 2б» (а): момент получения логов подписками рынка — от входа в раздачу до получения последнего лога
/// блока задачей-читателем, без последователя и с ним (подписки вселенной как в коде), с паузой между блоками и на
/// догоне; прогоны чередуются; медиана и p99 — «не хуже» с допуском на шум. Цифры — в журнал прогона.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn market_receives_logs_no_later_with_universe_follower() {
    use std::io::Write;
    let rec = load("responses.json");
    let calls = load("calls.json");
    let w: Vec<u64> = rec["window"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).collect();
    let blocks: Vec<(u64, Vec<Value>)> =
        w.iter().map(|n| (*n, logs_of(result(&rec, &format!("receipts {n}")).as_array().unwrap()))).collect();
    let pools = our_pools();
    let mut by: std::collections::HashMap<&str, Vec<_>> = std::collections::HashMap::new();
    for f in &pools {
        by.entry(f.family.id).or_default().push(f);
    }
    let market: Vec<Value> = by.values().map(|v| filter(v, Topics::Full)).collect();
    // Вселенная: те же фильтры пулов пачками (настоящая работа разбора) + наблюдатель созданий (адреса фабрик и темы).
    let created: Vec<Value> = calls["created_topics"].as_object().unwrap().values().cloned().collect();
    let mut universe = market.clone();
    universe.push(json!({ "topics": [created] }));
    let c = route_common::ctx().await;
    c.settings
        .set("cpu.threads_max", arb::settings::scope::Scope::Global, Some(json!(2)), "тест")
        .await
        .unwrap();
    let pause = Some(std::time::Duration::from_millis(20));
    let (mut a, mut b, mut ca, mut cb) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for _ in 0..15 {
        a.extend(round(&blocks, &market, &universe, None, pause).await);
        b.extend(round(&blocks, &market, &universe, Some((&c.settings, 30)), pause).await);
        ca.extend(round(&blocks, &market, &universe, None, None).await);
        cb.extend(round(&blocks, &market, &universe, Some((&c.settings, 30)), None).await);
    }
    let (am, ap) = stats(a);
    let (bm, bp) = stats(b);
    let (cam, cap) = stats(ca);
    let (cbm, cbp) = stats(cb);
    let _ = writeln!(
        std::io::stderr(),
        "раздача рынку замер (момент получения, мкс): с паузой 20 мс — без вселенной медиана {am} p99 {ap}, с \
         последователем (30 пачек вселенной) медиана {bm} p99 {bp}; догон — без {cam}/{cap}, с {cbm}/{cbp}"
    );
    let ok = |m0: u128, m1: u128, p0: u128, p1: u128| m1 * 100 <= m0 * 110 + 3000 && p1 * 100 <= p0 * 150 + 30_000;
    assert!(ok(am, bm, ap, bp), "с паузой рынок получает логи позже с вселенной: {am}/{ap} → {bm}/{bp} мкс");
    assert!(ok(cam, cbm, cap, cbp), "на догоне рынок получает логи позже с вселенной: {cam}/{cap} → {cbm}/{cbp} мкс");
}
