//! Файл: tests/multicur_swap_pair_770.rs
//! Что проверяет: решение 770, С1 — запись о паре обмена у настоящих адаптеров 13 бирж (gateway/by_pair.rs missing_main): ядро подписывает её в
//! обе стороны, у биржи обычно есть одна. Отдельным файлом: подключений много, а у Kraken одна попытка в 4 с на весь процесс.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_pairs_common.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use multicur_pairs_common::{BASE, MULTI, coin, listing, named, pair, row, shop};
use serde_json::json;

/// Пара обмена подписана в обе стороны, у биржи есть одна — ни слова: основная USDC (пары «USDT к USDC» почти нигде нет) и Poloniex, где пара
/// перевёрнута. Нет ни одной стороны — предупреждение.
#[tokio::test]
async fn one_side_of_swap_is_enough() {
    use arb::storage::journal::Level;
    for v in MULTI {
        for (main, other) in [("USDC", "USDT"), ("USDT", "USDC")] {
            for exists in [true, false] {
                let s = shop(&format!("swap-{main}-{exists}"), v).await;
                s.set("venue.quote_asset", json!(main)).await;
                if !exists {
                    listing(&s.e, v, vec![row(v, coin(v), "USDT"), row(v, coin(v), "USDC")]);
                }
                let pairs = vec![pair(other, BASE), pair(main, named(other)), pair(coin(v), BASE), pair(coin(v), named(other))];
                let _rx = s.subscribe(pairs, &[other]).await;
                s.e.journal.flushed().await;
                let all = s.e.journal.list(500, None).await.unwrap();
                let warn: Vec<_> = all.iter().filter(|e| e.kind == "venue.subscribe" && e.level == Level::Warn).map(|e| e.message.as_str()).collect();
                let want = ["подписка: у биржи нет пары обмена между валютами ни в одну сторону: USDC и USDT"];
                assert_eq!(warn, if exists { &[][..] } else { &want[..] }, "{v}, основная {main}");
                assert!(!all.iter().any(|e| e.message.contains("к другой валюте списка")), "{v}, основная {main}");
            }
        }
    }
}
