//! Файл: venues/bsc_dex/wallet/nonce_find_tests.rs
//! Что делает: тесты поиска блока, где nonce занят (wallet/nonce_find.rs), на записях инцидента 04.12.2026
//! (crash1/deals.jsonl, REGRESSION-tips.md E — варианты с чаевыми, вошедшие в блок): DOS nonce 7842 — блок 137460773,
//! 10SET 565 — 137460861, TCOM 7844 — 137461422, IRYS 7848 — 137461459, 10SET 568 — 137461406, ETC 5493 — 137461459,
//! 10SET 573 — 137461459. Ответов eth_getTransactionCount по блокам в записи нет — счёт по блоку выводится из записанного
//! блока входа (занят с этого блока); проверяется, что поиск от головы находит ровно его. Вид — на записанной пустой
//! отмене 0x857881d9… (tests/data/bsc_queue_incident_2026-12-04/txs.jsonl: to = from, input 0x, nonce 5473).
//! Запасной путь (тела блоков): тел блоков инцидента в записях нет; выбор транзакции из тела — на записанной транзакции
//! Base (base_txs_nonce70_51.json, «nonce70_отмена3»: from = to = 0xa9c3…2817, nonce 0x46); hash и input в записи
//! обрезаны — в тесте хеш нулевой, input пуст (по виду записи «отмена»), это допущение теста, а не данные.
//! Кто вызывает: cargo test.
//! От чего зависит: wallet/nonce_find.rs.

use alloy_primitives::{Address, B256, Bytes, U64};

use super::*;

/// Поиск, где «занят» = блок ≥ записанного блока входа. Возвращает: найденный блок и число запросов.
fn run(head: u64, landed: u64) -> (u64, u32) {
    let mut s = Search::new(head);
    let mut asked = 0;
    while let Some(b) = s.next() {
        asked += 1;
        s.feed(b, b >= landed);
    }
    (s.first(), asked)
}

#[test]
fn finds_recorded_blocks() {
    // (nonce, блок входа) — записи 04.12; голова — блок с самым поздним входом из записи + 3 900 (глубина 5497, spec-Q
    // §2.19 п. 3).
    let rec = [
        (7842u64, 137460773u64),
        (565, 137460861),
        (7844, 137461422),
        (7848, 137461459),
        (568, 137461406),
        (5493, 137461459),
        (573, 137461459),
    ];
    let head = 137461459 + 3900;
    for (n, landed) in rec {
        let (b, asked) = run(head, landed);
        assert_eq!(b, landed, "nonce {n}");
        assert!(asked <= 30, "nonce {n}: запросов {asked}");
    }
    // Вошла на голове — запросов один (голова − 1 свободна).
    assert_eq!(run(head, head), (head, 1));
}

#[test]
fn recorded_empty_cancel() {
    let from: Address = "0x1c8f435a7a86a47490e9c9e15cd1af573985d94d"
        .parse()
        .unwrap();
    let hash: B256 = "0x857881d937c15a8ef883daea1c5bc60e2b396ce7285aaad21765d8ea5466adab"
        .parse()
        .unwrap();
    let tx = BlockTx {
        hash,
        from,
        to: Some(from),
        nonce: U64::from(5473u64),
        input: Bytes::new(),
    };
    assert_eq!(kind(&tx), Kind::EmptyCancel);
    let other = BlockTx {
        to: Some(Address::ZERO),
        ..tx
    };
    assert!(matches!(kind(&other), Kind::Other(..)));
}

#[test]
fn pick_from_block_body() {
    let me: Address = "0xa9c3cacff416e644dec51986dfd0e17cc2132817"
        .parse()
        .unwrap();
    let tx = |from: Address, nonce: u64| BlockTx {
        hash: B256::ZERO,
        from,
        to: Some(me),
        nonce: U64::from(nonce),
        input: Bytes::new(),
    };
    let body = vec![tx(Address::ZERO, 0x46), tx(me, 0x45), tx(me, 0x46)];
    let got = pick(body.clone(), me, 0x46).unwrap();
    assert_eq!((got.from, got.nonce.to::<u64>()), (me, 0x46));
    assert!(pick(body, me, 0x47).is_none());
}
