//! Файл: tests/bsc_dex_feed_order.rs
//! Что делает: решение арбитра 29.11.2026 (ветка claude/settle-base-feed, пункт A) — новый разбор канала сессии пачки
//! не меняет ни порядок событий каждого пула, ни итоговое состояние. Запись: РЕАЛЬНЫЕ логи своего узла
//! tests/data/arbitrum_kyber_elastic_v1_2026-11-20/logs.json (254 лога: Swap ABI Uniswap V3 восьми пулов вперемешку и
//! переводы токенов) в порядке узла. Эталон — разбор по одному в порядке прихода (как до правки). Новый разбор:
//! • приём новых пулов (pools/session_admit.rs): половина пулов — «старые» в индексе пачки, вторая — «новые»; логи,
//!   которые session_admit::immediate пускает сразу, применяются первыми, отложенные — после приёма по порядку; один
//!   старый пул — мелкий (пробуждение — в отложенные), один — пара многомонетного контракта (sites — в отложенные);
//! • разбор уже принятых до чтения блока (session_take.rs drain_queued) — тот же канал по порядку (FIFO), порядок не
//!   меняется по построению; здесь же — что после разбора «в пути ли логи блока отметки» (решение 357, settle_close.rs
//!   in_transit) отвечает так же, как отвечал бы разбор по одному: канал пуст или принят лог более позднего блока.
//! Проверяется: последовательность применённых (блок, logIndex) каждого пула и состояние каждого пула — те же, что у
//! эталона; лог, отменённый реоргом (removed — копия записанного лога с флагом), идёт тем же путём, что сам лог.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::{session_admit, admit, group, events, registry, families, settle_close}.

use std::collections::{BTreeMap, HashSet};

use alloy::rpc::types::Log;
use alloy_primitives::{Address, U256};
use chrono::Utc;
use serde_json::Value;

use arb::core::types::{Pool, PoolRef, PoolState, VenueId};
use arb::venues::bsc_dex::pools::admit::Members;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::events::{self, Applied};
use arb::venues::bsc_dex::pools::families::{self, Family};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{group, session_admit, settle_close};

/// Записанные логи в порядке узла.
fn logs() -> Vec<Log> {
    let raw = std::fs::read_to_string("tests/data/arbitrum_kyber_elastic_v1_2026-11-20/logs.json")
        .unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    let mut out: Vec<Log> = serde_json::from_value(v["logs"].clone()).expect("логи в формате узла");
    out.sort_by_key(|l| (l.block_number, l.log_index));
    out
}

/// Пулы записи — адреса с событием Swap (topic0 IUniswapV3Pool.Swap), по возрастанию.
fn pools(logs: &[Log], fam: &'static Family) -> Vec<Address> {
    let swap = events::topics(fam)[0];
    let set: HashSet<Address> = logs
        .iter()
        .filter(|l| l.topic0() == Some(&swap))
        .map(|l| l.address())
        .collect();
    let mut v: Vec<Address> = set.into_iter().collect();
    v.sort();
    v
}

/// Запись пула V3 до первого лога записи (состояние заменяет первый Swap). Ошибок нет.
fn entry(fam: &'static Family, a: Address, block: u64) -> Entry {
    Entry {
        family: fam,
        pool: Pool {
            venue: VenueId("arb_dex".into()),
            family: fam.id.into(),
            kind: fam.kind,
            reference: PoolRef::Contract(a),
            token0: Address::ZERO,
            token1: a,
            fee_pips: Some(3000),
            tick_spacing: Some(60),
            bin_step: None,
            hooks: None,
            state: PoolState::V3 {
                sqrt_price_x96: U256::from(1u8),
                liquidity: 1,
                tick: 0,
            },
            block,
            received_at: Utc::now(),
        },
        ticker: "X".into(),
        coin: a,
        usdt: Address::ZERO,
        key: None,
        ticks: None,
        bins: None,
        synced_block: block,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    }
}

fn found(fam: &'static Family, a: Address) -> (Found, String) {
    let f = Found {
        family: fam,
        reference: PoolRef::Contract(a),
        token0: Address::ZERO,
        token1: a,
        coin: a,
        fee_pips: Some(3000),
        tick_spacing: Some(60),
        bin_step: None,
        key: None,
        hooks: None,
    };
    (f, "X".into())
}

/// Применённые (блок, logIndex) по пулу и записи пулов.
type Run = (BTreeMap<Address, Vec<(u64, u64)>>, BTreeMap<Address, Entry>);

/// Разбор лога, как listen_log::on_log: учтённое отбрасывается, новое применяется. Ошибок нет.
fn apply(run: &mut Run, log: &Log) {
    let Some(e) = run.1.get_mut(&log.address()) else {
        return;
    };
    let (b, i) = (log.block_number.unwrap(), log.log_index.unwrap());
    if e.has_applied(b, i) {
        return;
    }
    if events::apply(e, log) == Applied::Updated {
        run.0.entry(log.address()).or_default().push((b, i));
    }
}

#[test]
fn new_feed_keeps_order_and_state() {
    let fam = families::make("uniswap-v3-arb", "uniswap_v3").unwrap();
    let all = logs();
    let addrs = pools(&all, fam);
    assert!(
        addrs.len() >= 6,
        "в записи несколько пулов: {}",
        addrs.len()
    );
    let start = all[0].block_number.unwrap() - 1;
    let fresh = || -> Run {
        (
            BTreeMap::new(),
            addrs.iter().map(|a| (*a, entry(fam, *a, start))).collect(),
        )
    };

    // Эталон: по одному в порядке прихода.
    let mut want = fresh();
    for l in &all {
        apply(&mut want, l);
    }
    assert!(
        want.0.values().map(Vec::len).sum::<usize>() > 100,
        "событий записи хватает"
    );

    // Пачка: старые — первая половина (в индексе), новые — вторая (добавлены, индекс ещё прежний).
    let half = addrs.len() / 2;
    let mut m = Members {
        pools: addrs[..half].iter().map(|a| found(fam, *a)).collect(),
        deep: vec![true; half],
        missing: Vec::new(),
        abandoned: Vec::new(),
        loaded: true,
    };
    let idx = group::index(&m.pools);
    m.pools.extend(addrs[half..].iter().map(|a| found(fam, *a)));
    m.deep.resize(m.pools.len(), true);
    m.deep[0] = false; // старый мелкий — пробуждение
    let sites: HashSet<Address> = [addrs[1]].into_iter().collect(); // старая пара Multi
    let keys = (&idx, &sites);

    let (now, later): (Vec<&Log>, Vec<&Log>) = all
        .iter()
        .partition(|l| session_admit::immediate(&m, keys, l));
    for l in &now {
        let a = l.address();
        assert!(
            addrs[2..half].contains(&a),
            "сразу — только глубокие старые пулы, не Multi: {a}"
        );
    }
    for l in &later {
        let a = l.address();
        assert!(
            !addrs[2..half].contains(&a),
            "старый глубокий пул не откладывается: {a}"
        );
    }
    // Отменённый реоргом — тем же путём, что сам лог.
    for l in all.iter().take(40) {
        let mut r = l.clone();
        r.removed = true;
        assert_eq!(
            session_admit::immediate(&m, keys, &r),
            session_admit::immediate(&m, keys, l)
        );
    }

    let mut got = fresh();
    for l in now.iter().chain(later.iter()) {
        apply(&mut got, l);
    }
    assert_eq!(got.0, want.0, "порядок событий каждого пула прежний");
    for a in &addrs {
        assert_eq!(
            got.1[a].pool.state, want.1[a].pool.state,
            "состояние пула {a}"
        );
        assert_eq!(
            (got.1[a].synced_block, got.1[a].synced_log),
            (want.1[a].synced_block, want.1[a].synced_log)
        );
    }

    // Решение 357 / settle_close: после разбора уже принятых (канал пуст, seen — самый поздний блок разобранных логов
    // глубоких пулов) отметка блока B «в пути» не держится, пока B < seen, и держится, пока в полосе пула есть события.
    let seen = now.iter().filter_map(|l| l.block_number).max().unwrap();
    assert!(!settle_close::in_transit(0, 0, seen, seen - 1));
    assert!(
        settle_close::in_transit(1, 0, seen, seen - 1),
        "в полосе есть события — в пути"
    );
    assert!(
        settle_close::in_transit(0, 3, seen, seen),
        "в канале остались логи, а позже B ничего не принято"
    );
}
