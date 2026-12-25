//! Файл: tests/return_foreign_681.rs
//! Что проверяет: решение 681, повторный выбор выхода с DEX (core/return_again.rs ours) — на живом ядре стенда return_dex_681_common:
//! - на кошельке лежат и монеты другой сделки: недостача видна, едет и продаётся только своё;
//! - на кошельке всё чужое или кошелёк не прочитан: сделка остановлена, ни вывода, ни ордера.
//!
//! До остановки кошелёк прочитан один раз. Проверка механизма, не запись. Пустой кошелёк — tests/return_dex_681.rs, прежняя закрытая
//! продажа — src/core/closed_repeat_tests.rs. Кто вызывает: cargo test. От чего зависит: tests/{deod_661_common, return_dex_681_common}.
mod deod_661_common;
mod return_dex_681_common;

use arb::core::deal::Step;
use deod_661_common::shop::Shop;
use deod_661_common::*;
use return_dex_681_common::*;
use rust_decimal::Decimal;

/// Количества ордеров на площадке.
fn sold(shop: &Shop) -> Vec<Decimal> {
    shop.0.orders.lock().unwrap().iter().map(|(r, _)| r.qty).collect()
}

/// На том же кошельке — монеты другой сделки, `qty`.
async fn other(h: &Home, qty: &str) {
    let mut x = deal("681-ЧУЖАЯ", qty, "11");
    (x.at, x.step) = (v("bsc_dex"), Step::Halted);
    arb::core::ledger::save(&h.s.core, &x).await;
}

/// Сколько раз прочитан кошелёк DEX.
fn wallet_reads(h: &Home) -> usize {
    h.way.reads.lock().unwrap().len() - 1
}

#[test]
fn coins_of_another_deal_stay_in_the_wallet() {
    alone(async {
        // Всего на кошельке — ровно учёт сделки, но 1 345,47 из них чужие.
        let h = home("foreign", LEFT, "0.0078", "0.0085", 1).await;
        other(&h, "1345.47").await;
        *h.way.clears.lock().unwrap() = true;
        let t = relay(&h).await;
        assert_eq!(*h.way.sent.lock().unwrap(), vec![d("30000")], "{t:#?}");
        assert_eq!((sold(&h.s.dex), sold(&h.mexc)), (vec![], vec![d("30000")]), "{t:#?}");
        assert_eq!(*h.s.dex.0.coin.lock().unwrap(), d("1345.47"), "чужое на месте");
        assert!(t.iter().any(|l| l.contains("чужие 1345.47")), "{t:#?}");
        assert_eq!(h.s.saved(REST).step, Step::Closed, "{t:#?}");
    });
}

#[test]
fn a_wallet_with_nothing_of_ours_or_unread_halts_the_deal() {
    alone(async {
        for (name, foreign, text) in [("all-foreign", true, "своих нет"), ("unread", false, "узел не отвечает")] {
            let h = home(name, LEFT, "0.0078", "0.0085", 1).await;
            if foreign {
                other(&h, LEFT).await;
            }
            *h.way.mute.lock().unwrap() = !foreign;
            let t = relay(&h).await;
            let x = h.s.saved(REST);
            assert_eq!((x.step, x.qty, wallet_reads(&h)), (Step::Halted, d(LEFT), 1), "{name}: {t:#?}");
            assert!(t.iter().any(|l| l.contains(text)), "{name}: {t:#?}");
            assert!(h.way.sent.lock().unwrap().is_empty() && sold(&h.s.dex).is_empty() && sold(&h.mexc).is_empty(), "{name}");
        }
    });
}
