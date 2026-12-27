//! Файл: tests/asleep_wake_694.rs
//! Что проверяет: решение 694, П1 — спящему пулу добавили ликвидность, а чтение не удалось (pools/admit.rs wake). Раньше пул спал дальше,
//! хотя событие уже прошло. Теперь: второе чтение прошло — пул бодрствует; упали оба — недостоверен, стоит в очереди повтора с
//! растущей паузой и возвращается сам, когда узел ожил. Без сбоя мелкий пул спит, как раньше.
//!
//! Пул — DODO DPP SIX/USDT записи tests/data/market_asleep_2026-12. Условное: прежнее состояние (остатков нет), отказ узла
//! «internal error» на заданное число запросов, пороги. Кто вызывает: cargo test. От чего зависит: tests/asleep_common.

mod asleep_common;
mod route_common;

use std::time::Duration;

use serde_json::json;

use arb::venues::bsc_dex::pools::admit::{self, Members};
use arb::venues::bsc_dex::pools::group::Group;
use arb::venues::bsc_dex::pools::reload;
use arb::venues::bsc_dex::pools::registry::Entry;
use asleep_common::{HEAD, Stand, dpp, drained, stand};

const SIX: usize = 1;

/// Пул с деньгами на узле, а у бота — спит пустым.
async fn scene() -> (Stand, Entry, Group, Members) {
    let s = stand().await;
    let fresh = dpp(SIX);
    let old = drained(fresh.clone());
    s.p.reg.put(old.clone());
    let (g, m, _) = s.batch(&[old]).await;
    s.net.asked();
    (s, fresh, g, m)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_read_wakes_the_pool_after_the_first_failed() {
    let (s, fresh, mut g, mut m) = scene().await;
    s.net.refuse(1);
    assert!(admit::wake(&s.p, &mut g, &mut m, 0, HEAD).await.is_ok());
    let e = s.entry(&fresh.pool.reference);
    assert!(m.deep[0] && !e.asleep && e.valid, "пул спит после одного сбоя");
    assert_eq!(e.pool.state, fresh.pool.state, "состояние не с узла");
    assert_eq!(g.full.as_ref().map(|x| x.1.clone()), Some(vec![0]), "подписка не полная");
    assert!(m.missing.is_empty());
    assert_eq!(s.journal("пул не прочитан при добавлении ликвидности").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_reads_failed_and_the_pool_waits_in_the_retry_queue() {
    let (s, fresh, mut g, mut m) = scene().await;
    s.set("dex.pool_fail_pause_ms", json!(300)).await;
    s.set("dex.pool_fail_pause_max_ms", json!(5000)).await;
    let r = fresh.pool.reference.clone();
    s.net.refuse(usize::MAX);
    assert!(admit::wake(&s.p, &mut g, &mut m, 0, HEAD).await.is_ok());
    let e = s.entry(&r);
    assert!(m.deep[0] && !e.asleep && !e.valid, "непрочитанный пул — недостоверен и слушается полностью");
    assert_eq!(m.missing.iter().map(|x| x.i).collect::<Vec<_>>(), [0]);

    // Повторы: пауза после неудачи растёт, до её конца узел не спрашивают.
    let mut pauses = Vec::new();
    for _ in 0..2 {
        assert!(reload::retry(&s.p, &m.pools, &mut m.missing, &mut m.abandoned, HEAD).await.is_ok());
        let f = s.p.reg.fails().get(&r).expect("отметки неудачи нет");
        pauses.push(f.next.saturating_duration_since(std::time::Instant::now()));
        s.net.asked();
        assert!(reload::retry(&s.p, &m.pools, &mut m.missing, &mut m.abandoned, HEAD).await.is_ok());
        assert!(s.net.asked().is_empty(), "пул на паузе прочитан");
        tokio::time::sleep(pauses[pauses.len() - 1] + Duration::from_millis(20)).await;
    }
    assert!(pauses[1] > pauses[0], "пауза не растёт: {pauses:?}");
    s.net.refuse(0);
    assert!(reload::retry(&s.p, &m.pools, &mut m.missing, &mut m.abandoned, HEAD).await.is_ok());
    let e = s.entry(&r);
    assert!(e.valid && m.missing.is_empty(), "узел ожил, а пул не вернулся");
    assert_eq!(e.pool.state, fresh.pool.state);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pool_still_too_small_keeps_sleeping() {
    let (s, fresh, mut g, mut m) = scene().await;
    s.set("dex.min_pool_liquidity_usd", json!(1_000_000)).await;
    assert!(admit::wake(&s.p, &mut g, &mut m, 0, HEAD).await.is_ok());
    assert!(!m.deep[0] && s.entry(&fresh.pool.reference).asleep);
    assert!(g.full.is_none(), "мелкий пул подписан на все события");
}
