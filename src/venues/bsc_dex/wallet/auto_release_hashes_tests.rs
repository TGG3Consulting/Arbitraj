//! Файл: venues/bsc_dex/wallet/auto_release_hashes_tests.rs
//! Что делает: тесты решения самоснятия по всем нашим хешам nonce (wallet/auto_release_hashes.rs) на записях инцидента
//! 04.12.2026 — tests/data/bsc_queue_incident_2026-12-04: channels.txt (какие отмены ушли за какой транзакцией) и
//! txs.jsonl (что узел ответил по каждому хешу: транзакция, блок, отправитель). Моков нет: квитанции собираются из
//! записанных ответов узла.
//! Кто вызывает: cargo test (модуль tests файла wallet/auto_release_hashes.rs).
//! От чего зависит: wallet/auto_release_hashes.rs, wallet/queue_store.rs (Cancels), serde_json.

use std::str::FromStr;

use super::*;

const CHANNELS: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/channels.txt");
const TXS: &str = include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/txs.jsonl");

/// Хеш по началу (как в записях разбора).
fn full(prefix: &str) -> B256 {
    let rows = TXS
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
    let hit = rows
        .filter_map(|r| r["hash"].as_str().map(str::to_string))
        .find(|h| h.starts_with(prefix))
        .unwrap();
    B256::from_str(&hit).unwrap()
}

/// Отмены транзакции по журналу: «<исходная> не попала … — отмена <хеш> (nonce N, …)».
fn cancels(orig: B256, nonce: u64) -> Vec<B256> {
    let tag = format!("(nonce {nonce}, ");
    CHANNELS
        .lines()
        .filter(|l| {
            l.contains("send.tx_not_included")
                && l.contains(&format!("{orig:#x}"))
                && l.contains(&tag)
        })
        .map(|l| {
            let h = l
                .split("отмена ")
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap();
            B256::from_str(h).unwrap()
        })
        .collect()
}

/// Квитанции по хешам, как их отдал узел в записи (нет блока — квитанции нет).
fn found(hashes: &[B256]) -> Vec<(B256, Mined)> {
    let mut out = vec![];
    for l in TXS.lines() {
        let r: serde_json::Value = serde_json::from_str(l).unwrap();
        let h = B256::from_str(r["hash"].as_str().unwrap()).unwrap();
        let (Some(from), Some(block)) = (
            r["tx"]["from"].as_str(),
            r["квитанция"]["blockNumber"].as_u64(),
        ) else {
            continue;
        };
        if hashes.contains(&h) {
            let m = Mined {
                transaction_hash: h,
                from: Address::from_str(from).unwrap(),
                block_number: U64::from(block),
            };
            out.push((h, m));
        }
    }
    out
}

/// Кошелёк транзакции по записи узла.
fn wallet(prefix: &str) -> Address {
    let r = TXS
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|r| r["hash"].as_str().unwrap().starts_with(prefix))
        .unwrap();
    Address::from_str(r["tx"]["from"].as_str().unwrap()).unwrap()
}

/// Nonce 5473: исходная 0xa103fc1f… не вошла, вошла третья отмена 0x857881d9… (блок 137460756). Со строкой отмен —
/// «наша», очередь снимается; без строки (как было в инциденте) — квитанций нет, очередь стоит.
#[test]
fn nonce_5473_released_by_third_cancel() {
    let orig = full("0xa103fc1f");
    let list = cancels(orig, 5473);
    assert_eq!(list.len(), 3);
    let from = wallet("0x857881d9");
    let all = merged(
        orig,
        Cancels::of(
            Some(Cancels {
                nonce: 5473,
                hash: orig,
                cancels: list.clone(),
                prior: vec![],
                subs: vec![],
                raw: None,
            first_block: None,
            deal: None,
            req: None,
            pend: None,
            }),
            5473,
            orig,
        ),
        vec![],
    );
    assert_eq!(all.len(), 4);
    assert_eq!(
        decide(from, &found(&all)),
        Decision::Ours(full("0x857881d9"), 137_460_756)
    );
    let alone = merged(orig, Cancels::of(None, 5473, orig), vec![]);
    assert_eq!(decide(from, &found(&alone)), Decision::Absent);
    // Строка другого nonce или другой исходной транзакции не используется.
    let stale = Some(Cancels {
        nonce: 5472,
        hash: orig,
        cancels: list.clone(),
        prior: vec![],
        subs: vec![],
        raw: None,
            first_block: None,
            deal: None,
            req: None,
            pend: None,
    });
    assert!(Cancels::of(stale, 5473, orig).is_empty());
    let other = Some(Cancels {
        nonce: 5473,
        hash: full("0x70450e5d"),
        cancels: list,
        prior: vec![],
        subs: vec![],
        raw: None,
            first_block: None,
            deal: None,
            req: None,
            pend: None,
    });
    assert!(Cancels::of(other, 5473, orig).is_empty());
}

/// Nonce 7851: разрешение 0x70450e5d… не вошло, вошла первая отмена 0x75169bb7… (блок 137461665); журнал отмен из
/// памяти трекера даёт тот же итог, что строка SQLite.
#[test]
fn nonce_7851_released_by_first_cancel() {
    let orig = full("0x70450e5d");
    let list = cancels(orig, 7851);
    assert_eq!(list.len(), 3);
    let from = wallet("0x75169bb7");
    let all = merged(orig, vec![], list);
    assert_eq!(
        decide(from, &found(&all)),
        Decision::Ours(full("0x75169bb7"), 137_461_665)
    );
    // Квитанция есть, но отправитель не наш кошелёк — снимает человек.
    assert_eq!(decide(Address::ZERO, &found(&all)), Decision::Foreign(0));
}

/// Строка отмен: добавление без повторов; другой nonce — строка начинается заново.
#[test]
fn cancels_row_binds_nonce_and_hash() {
    let (a, b) = (full("0xa103fc1f"), full("0x70450e5d"));
    let c = cancels(a, 5473);
    let row = Cancels::with(None, 5473, a, c[0], None);
    let row = Cancels::with(Some(row), 5473, a, c[0], None);
    let row = Cancels::with(Some(row), 5473, a, c[1], None);
    assert_eq!(row.cancels, c[..2]);
    let next = Cancels::with(Some(row), 7851, b, c[2], None);
    assert_eq!((next.nonce, next.hash, next.cancels.len()), (7851, b, 1));
}

/// Решение 497 (Q1) на записях: nonce 5497 кошелька w1 — исходная 0x92de6d92… и её отмены (channels.txt), nonce занят
/// транзакцией 0x1c4c90bb… (crash3/our_txs.jsonl → our_txs_5497.jsonl). Строка для операции 0x1c4c90bb… на том же
/// nonce переносит старые хеши в prior: ours содержит все старые хеши и новую. Обратного случая (вошла старая отмена
/// при новой операции) в записях нет; 7851 — ours = исходная + три отмены.
#[test]
fn prior_hashes_of_same_nonce_stay_ours() {
    let old = full("0x92de6d92");
    let list = cancels(old, 5497);
    assert!(!list.is_empty());
    let mut row = None;
    for c in &list {
        row = Some(Cancels::with(row, 5497, old, *c, None));
    }
    let line = include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/our_txs_5497.jsonl");
    let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    let next = B256::from_str(v["hash"].as_str().unwrap()).unwrap();
    let row = Cancels::restart(row, 5497, next);
    let ours = Cancels::ours(Some(&row), 5497);
    assert!(ours.contains(&old) && ours.contains(&next));
    assert!(list.iter().all(|c| ours.contains(c)));
    assert!(Cancels::ours(Some(&row), 5498).is_empty());
    let o = full("0x70450e5d");
    let l = cancels(o, 7851);
    let mut r = None;
    for c in &l {
        r = Some(Cancels::with(r, 7851, o, *c, None));
    }
    assert_eq!(Cancels::ours(r.as_ref(), 7851).len(), 1 + l.len());
}
