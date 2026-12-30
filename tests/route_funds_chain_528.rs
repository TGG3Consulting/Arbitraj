//! Файл: tests/route_funds_chain_528.rs
//! Что проверяет: решение 528, Т2 (владелец 18.12.2026, перенос в линию 1218) — «Старт <сеть>» снимает паузы «ждёт
//! пополнения» только направлений своей сети (route_funds::clear_chain): две сети (Base и Ethereum), паузы на одной
//! бирже в обеих сетях и на второй бирже; «Старт ethereum» снимает обе паузы Ethereum, пауза Base остаётся;
//! направление, сеть которого не определилась (монета без сети, площадок DEX нет), остаётся на паузе (строже); счётчик
//! пополнений биржи сдвинут (Н11) — отказ покупки, начатый до старта, паузу не ставит. Механизм (направления из кода,
//! не из записи): проверено только тестами, теоретически.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::route_funds, tests/usdt_return_common (ядро на SQLite без площадок). Моков нет.

mod usdt_return_common;

use arb::core::route_funds as rf;
use arb::core::types::{Asset, ChainId, Direction, VenueId};
use usdt_return_common::{dir, start};

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn way(chain: Option<&str>, buy: &str, sell: &str) -> Direction {
    Direction {
        asset: Asset { ticker: "T2".into(), chain: chain.map(|c| ChainId(c.into())), contract: None },
        buy_on: v(buy),
        sell_on: v(sell),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}

#[tokio::test]
async fn start_of_one_net_releases_only_its_waits() {
    let (core, _) = start(&dir("t2-528"), None).await;
    let now = chrono::Utc::now();
    let base = way(Some("base"), "t2_kucoin", "base_dex");
    let eth = way(Some("ethereum"), "t2_kucoin", "eth_dex");
    let eth_okx = way(Some("ethereum"), "t2_okx", "eth_dex");
    let unknown = way(None, "t2_okx", "t2_dex");
    for d in [&base, &eth, &eth_okx, &unknown] {
        assert!(rf::hold(d, rf::epoch(&d.buy_on, &d.buy_cash), now));
    }
    let before = rf::epoch(&v("t2_kucoin"), &base.buy_cash);
    assert_eq!(rf::clear_chain(&core, "ethereum"), 2);
    assert!(rf::waiting(&eth).is_none() && rf::waiting(&eth_okx).is_none());
    assert_eq!(rf::waiting(&base).map(|w| w.0), Some(v("t2_kucoin")), "пауза другой сети остаётся");
    assert!(rf::waiting(&unknown).is_some(), "сеть не определилась — пауза остаётся");
    // Н11: отказ покупки, начатый до «Старт <сеть>» (счётчик прочитан раньше), паузу не ставит.
    assert!(!rf::hold(&eth, before, now));
    assert_eq!(rf::clear_chain(&core, "ethereum"), 0, "повторный старт — снимать нечего");
}
