//! Файл: venues/bsc_dex/wallet/events_ready_tests.rs
//! Что делает: тесты решения 576 (бывш. 517 release-1216) (events_ready.rs) на записях живого узла BSC 11.12.2026
//! (tests/data/wallet_flush_2026-12-11/ws_receipt_head.jsonl, происхождение — README там же): три лога Transfer USDT
//! из подписки WS, квитанции (blockHash) и eth_blockNumber в момент готовности квитанции.
//! Кто вызывает: cargo test (модуль tests в events_ready.rs).
//! От чего зависит: events_ready.rs, events_log.rs (Move), node/req_trail.rs (Trail).

use alloy_primitives::{Address, B256, U256};
use serde_json::Value;

use super::super::super::node::req_trail::Trail;
use super::*;

const DATA: &str = include_str!("../../../../tests/data/wallet_flush_2026-12-11/ws_receipt_head.jsonl");

/// Записанное событие: перевод (как его разобрал бы events_log::parse) и голова в момент готовности квитанции.
struct Rec {
    mv: Move,
    head_at_ready: u64,
}

/// Строка «value»: целое больше u64 — берётся из текста строки, не через f64. Ошибок нет (паника — данные испорчены).
fn value_of(line: &str) -> U256 {
    let rest = &line[line.find("\"value\": ").unwrap() + 9..];
    rest[..rest.find(',').unwrap()].parse().unwrap()
}

/// Ответ узла как текст (hex результата). Ошибок нет.
fn result_hex(resp: &str) -> u64 {
    let v: Value = serde_json::from_str(resp).unwrap();
    u64::from_str_radix(v["result"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

/// Разбор записей по порядку: log → receipt (blockHash; ответ обрезан записью до 300 символов) → bn_at_ready.
fn records() -> Vec<Rec> {
    let lines: Vec<(&str, Value)> = DATA.lines().map(|l| (l, serde_json::from_str(l).unwrap())).collect();
    let token: Address = lines.iter().find(|(_, v)| v["tag"] == "balN#1").unwrap().1["params"][0]
        .as_str().unwrap().parse().unwrap();
    let mut out = Vec::new();
    let mut ev: u64 = 0;
    for (i, (line, v)) in lines.iter().enumerate() {
        if v["k"] != "log" {
            continue;
        }
        ev += 1;
        let of = |tag: &str| lines[i..].iter().find(|(_, r)| r["ev"] == ev && r["tag"] == tag).unwrap().1.clone();
        let receipt = of("receipt")["resp"].as_str().unwrap().to_string();
        let at = receipt.find("\"blockHash\": \"").unwrap() + 14;
        let block_hash: B256 = receipt[at..at + 66].parse().unwrap();
        let tx: B256 = v["tx"].as_str().unwrap().parse().unwrap();
        let index = u64::from_str_radix(v["logIndex"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
        out.push(Rec {
            mv: Move {
                token,
                inbound: true,
                units: value_of(line),
                tx,
                block: v["block"].as_u64().unwrap(),
                block_hash: Some(block_hash),
                key: (tx, index),
                removed: v["removed"].as_bool().unwrap(),
            },
            head_at_ready: result_hex(of("bn_at_ready")["resp"].as_str().unwrap()),
        });
    }
    out
}

fn waiting(mv: &Move) -> Waiting {
    Waiting { mv: mv.clone(), own: false, head_seen: None, t_own: (0, 0), t_push: 0, lifted: None, trail: Trail::default() }
}

/// Порядок A записи: к готовности квитанции голова узла уже = N (у всех трёх событий) — выпуск в ветке лога сразу,
/// при любом send.deposit_confirmations по голове; подтверждения не ослабляются (выпуск только при N ≤ голова − need).
#[test]
fn rx_releases_when_head_reached_block() {
    let recs = records();
    assert_eq!(recs.len(), 3);
    for r in &recs {
        assert_eq!(r.head_at_ready, r.mv.block, "запись: голова = блок к готовности квитанции");
        for need in [0, 1] {
            // Перенос 576: голова не ниже блока — выпуск сразу при любом send.deposit_head_lift.
            for lift in [true, false] {
                assert_eq!(rx_step(Some(r.head_at_ready), r.mv.block, need, lift), Rx::Flush(r.head_at_ready));
            }
            let mut pending = vec![waiting(&r.mv)];
            let ready = take_ready(&mut pending, r.head_at_ready - need);
            assert_eq!(ready.len() + pending.len(), 1);
            assert_eq!(ready.len(), usize::from(need == 0), "need={need}: N+need ≤ голова только при need=0");
        }
    }
}

/// Голова ниже блока (записанная голова предыдущего события): при need = 0 — подъём по блоку, при need > 0 — ждать
/// (голова никогда не поднимается выше доказанного квитанцией N). Головы нет вовсе — так же.
#[test]
fn rx_below_head_lifts_only_without_confirmations() {
    let recs = records();
    for pair in recs.windows(2) {
        let (before, r) = (pair[0].head_at_ready, &pair[1].mv);
        assert!(before < r.block);
        assert_eq!(rx_step(Some(before), r.block, 0, true), Rx::Lift);
        assert_eq!(rx_step(Some(before), r.block, 1, true), Rx::Wait);
    }
    assert_eq!(rx_step(None, recs[0].mv.block, 0, true), Rx::Lift);
    assert_eq!(rx_step(None, recs[0].mv.block, 1, true), Rx::Wait);
}

/// Перенос 576 (Т1): send.deposit_head_lift = нет — при need = 0 и голове ниже блока подъёма нет, перевод ждёт опроса
/// головы (как до 576); голова дошла до блока — выпуск. Записи 11.12.2026 (узел BSC); для других сетей — проверено
/// только тестами, теоретически.
#[test]
fn rx_without_lift_waits_for_head_poll() {
    let recs = records();
    for pair in recs.windows(2) {
        let (before, r) = (pair[0].head_at_ready, &pair[1].mv);
        assert_eq!(rx_step(Some(before), r.block, 0, false), Rx::Wait);
        assert_eq!(rx_step(Some(r.block), r.block, 0, false), Rx::Flush(r.block));
    }
    assert_eq!(rx_step(None, recs[0].mv.block, 0, false), Rx::Wait);
}

/// take_ready на трёх записанных переводах: готовы ровно те, чей блок ≤ done; объединение = вход, порядок сохранён.
#[test]
fn take_ready_partitions_by_block() {
    let recs = records();
    let mut pending: Vec<Waiting> = recs.iter().map(|r| waiting(&r.mv)).collect();
    let done = recs[1].head_at_ready;
    let ready = take_ready(&mut pending, done);
    let got: Vec<_> = ready.iter().map(|w| w.mv.tx).collect();
    assert_eq!(got, vec![recs[0].mv.tx, recs[1].mv.tx]);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].mv.tx, recs[2].mv.tx);
}

/// Окно повторов: ключ с хешем блока; другая версия блока — другой ключ; очистка оставляет блоки не глубже
/// top − need и транзакции, ещё ждущие выпуска.
#[test]
fn emitted_window() {
    let recs = records();
    let mut e = Emitted::default();
    for r in &recs {
        e.add(key(&r.mv), r.mv.block);
    }
    let first = key(&recs[0].mv);
    assert!(e.has(&first));
    assert!(!e.has(&(first.0, first.1, key(&recs[1].mv).2)), "другой blockHash — другой ключ");
    let top = recs[2].head_at_ready;
    e.keep(&[recs[0].mv.tx], top, 0);
    assert!(e.has(&first), "ждущая транзакция остаётся");
    assert!(!e.has(&key(&recs[1].mv)));
    assert!(e.has(&key(&recs[2].mv)));
    e.remove(&first);
    assert!(!e.has(&first));
}
