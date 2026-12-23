//! Б1 критики 23.12.2026: выплата засчитывается только в транзакции, погасившей nonce ордера. Записанные исполнения
//! Arbitrum (fills_tests.rs): квитанции, input и слова nonceBitmap вокруг блока. Случай «списан без выплаты» с
//! выплатой соседу — та же запись без строки выплаты первого ордера. Моков нет.
use super::{
    fills_tests::{Fill, fills},
    settle::{Verdict, candidates, carries, direct, first, payment, verdict},
};
use alloy::rpc::types::Log;
use alloy_primitives::{B256, U256};

fn debit(f: &Fill) -> (alloy_primitives::Address, alloy_primitives::Address, alloy_primitives::Address, U256) {
    (f.order.q.src, f.order.owner, f.order.q.router, f.order.amount)
}

/// Транзакция ордера среди логов нескольких транзакций и сумма, зачтённая ордеру, — как chain.rs и recovery.rs.
fn settle(f: &Fill, all: &[&Fill], logs: &[Log]) -> (B256, Option<(U256, U256)>) {
    let input = |tx: &B256| all.iter().find(|x| x.hash == *tx).unwrap().input.clone();
    let tx = candidates(logs, debit(f)).into_iter().find(|tx| carries(&input(tx), f.order.nonce)).unwrap();
    let own: Vec<Log> = logs.iter().filter(|l| l.transaction_hash == Some(tx)).cloned().collect();
    (tx, payment(&own, (f.order.q.src, f.order.q.dst), f.order.owner))
}

fn judge(f: &Fill, paid: Option<(U256, U256)>) -> Verdict {
    verdict((false, false), paid, (f.order.amount, f.order.q.min_quantity))
}

#[test]
fn two_orders_of_one_filler_get_only_their_own_payouts() {
    let all = fills();
    let (a, b) = (&all[0], &all[1]);
    assert_eq!((a.order.owner, a.order.q.filler, a.order.q.dst), (b.order.owner, b.order.q.filler, b.order.q.dst));
    let logs: Vec<Log> = a.logs.iter().chain(&b.logs).cloned().collect();
    for (f, got) in [(a, 4_984_693u64), (b, 5_084_875)] {
        let (tx, paid) = settle(f, &[a, b], &logs);
        assert_eq!((tx, paid), (f.hash, Some((f.order.amount, U256::from(got)))));
        assert_eq!(judge(f, paid), Verdict::Filled(U256::from(got)));
    }
}

#[test]
fn debit_without_payout_goes_to_a_human_even_when_the_neighbour_is_paid() {
    let all = fills();
    let (a, b) = (&all[0], &all[1]);
    let me = a.order.owner.into_word();
    let paid_line = |l: &&Log| !(l.address() == a.order.q.dst && l.topics().get(2) == Some(&me));
    let logs: Vec<Log> = a.logs.iter().filter(paid_line).chain(&b.logs).cloned().collect();
    let (tx, paid) = settle(a, &[a, b], &logs);
    assert_eq!((tx, judge(a, paid)), (a.hash, Verdict::NoPayout));
    assert_eq!(judge(b, settle(b, &[a, b], &logs).1), Verdict::Filled(U256::from(5_084_875u64)));
    // Настоящее списание без выплаты в той же транзакции: ордер CROSS (выплата в другой сети).
    let cross = &all[3];
    assert_eq!(cross.order.q.order_type, "CROSS");
    assert_eq!(judge(cross, settle(cross, &[cross], &cross.logs).1), Verdict::NoPayout);
}

#[test]
fn equal_debits_of_one_coin_are_told_apart_by_the_order_nonce() {
    let all = fills();
    let (a, b) = (&all[2], &all[3]);
    assert_eq!(debit(a), debit(b));
    let logs: Vec<Log> = a.logs.iter().chain(&b.logs).cloned().collect();
    assert_eq!(candidates(&logs, debit(a)), vec![a.hash, b.hash]);
    assert_eq!(settle(a, &[a, b], &logs).0, a.hash);
    assert_eq!(settle(b, &[a, b], &logs).0, b.hash);
    assert!(!carries(&a.input, b.order.nonce));
}

#[tokio::test]
async fn nonce_bit_flips_in_the_block_of_the_fill() {
    for f in fills() {
        let bit = (f.order.nonce & U256::from(255)).to::<usize>();
        let used = |n: u64| std::future::ready(f.bitmaps.get(&n).map(|w| w.bit(bit)).ok_or(n));
        let (lo, hi) = (*f.bitmaps.keys().next().unwrap(), *f.bitmaps.keys().last().unwrap());
        assert_eq!((used(lo).await, used(hi).await), (Ok(false), Ok(true)));
        assert_eq!(first(lo, hi, used).await, Ok(f.block), "{}", f.hash);
    }
}

/// В9: выручка транзакции — вся наша, только если филлер сам вызвал роутер; контракт-посредник мог исполнить в ней два
/// наших ордера.
#[test]
fn recorded_fills_are_direct_calls_and_a_middleman_is_not() {
    for f in fills() {
        let q = &f.order.q;
        assert!(direct(f.call, (q.filler, q.router)), "{}", f.hash);
        assert!(!direct((f.call.0, Some(q.filler)), (q.filler, q.router)), "вызван не роутер");
        assert!(!direct((f.order.owner, f.call.1), (q.filler, q.router)), "вызвал не филлер");
        assert!(!direct((f.call.0, None), (q.filler, q.router)));
    }
}

#[test]
fn verdict_by_nonce_deadline_and_sums() {
    let (n, sums) = (U256::from, (U256::from(100u64), U256::from(290u64)));
    // До срока ждём; после срока без списания — «не исполнен», и когда nonce погасил сам владелец (М4).
    assert_eq!(verdict((false, false), None, sums), Verdict::Wait);
    assert_eq!(verdict((false, true), None, sums), Verdict::Wait);
    assert_eq!(verdict((true, false), None, sums), Verdict::NotFilled);
    assert_eq!(verdict((true, true), None, sums), Verdict::Stray);
    assert_eq!(verdict((false, false), Some((n(100u64), n(289u64))), sums), Verdict::Short(n(289u64)));
    assert_eq!(verdict((true, false), Some((n(99u64), n(500u64))), sums), Verdict::OtherDebit(n(99u64)));
}
