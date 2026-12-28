//! Файл: core/private_miss_tests.rs
//! Что проверяет: решение 627 в ядре на записанной сделке (tests/data/restart_filled_2026-12-04/deal_DOS.json, площадки
//! подставлены): пауза круга, закрытого и открытого канала (641), после невходов подряд при signal.route_cooldown_s = 0; монета под coin.late_buy или на
//! паузе невходов отсеивается до расчёта — только у своего кошелька, только покупка в Ethereum; решение 670: без готового строителя
//! блоков отсеиваются обе стороны Ethereum, а настройки отсев читает не чаще прежнего.
//! Кто вызывает: cargo test. От чего зависит: test_core.rs, dexdex_flash_tests.rs (сделка, цикл), cycle_errors.rs,
//! cycle_pause.rs, private_buy_gate.rs, gateway/private_miss.rs.

use std::time::Duration;

use serde_json::{Value, json};

use crate::core::coin_key::scope_id;
use crate::core::types::{Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::private_miss::{LATE, Who};
use crate::settings::read::At;
use crate::settings::scope::Scope;
use crate::settings::snapshot::reads::during;

use super::dexdex_flash_tests::{core, cycle_of, dos};
use super::engine::{Core, wr};
use super::{cycle_errors, cycle_pause, cycle_state, private_buy_gate, withdraw_block};

fn id(v: &str) -> VenueId {
    VenueId(v.into())
}

async fn set(core: &Core, name: &str, scope: Scope, v: Value) {
    core.inner.deps.settings.set(name, scope, Some(v), "тест").await.unwrap();
}

/// Ошибка отправки круга в канал строителя.
fn fail(code: ErrorCode, channel: &str) -> GatewayError {
    let tx = json!({"hash": alloy_primitives::B256::ZERO, "nonce": 7, "channels": [channel], "method": "Bundle", "outcome": "NotIncluded"});
    GatewayError::new(code, Some(id("eth_dex")), "круг").with_tx(serde_json::from_value(tx).unwrap())
}

#[tokio::test]
async fn three_misses_in_a_row_pause_the_cycle_even_without_a_cooldown() {
    let core = core("miss3").await;
    let v = id("eth_dex");
    set(&core, "signal.route_cooldown_s", Scope::Global, json!(0)).await;
    let miss = |key: &str| {
        assert!(cycle_errors::missed(&core, &v, key, &fail(ErrorCode::TxNotIncluded, "eth_titan")));
        cycle_pause::left(&core, key)
    };
    // Предел не задан — как раньше: только signal.route_cooldown_s, а она 0.
    for _ in 0..5 {
        assert_eq!(miss("k0"), None);
    }
    for (name, n) in [("send.private_miss_max", 3), ("send.private_miss_pause_s", 900)] {
        set(&core, name, Scope::Venue(v.0.clone()), json!(n)).await;
    }
    assert_eq!((miss("k1"), miss("k1")), (None, None));
    assert!(miss("k1").is_some_and(|d| d > Duration::from_secs(890)));
    assert_eq!(cycle_pause::left(&core, "k2"), None, "другой круг не стоит");

    // Вошёл или откатился — счёт с нуля.
    let c = cycle_of(&dos());
    let key = cycle_state::key(&c);
    miss(&key);
    miss(&key);
    cycle_errors::done(&core, &v, &c, None);
    assert_eq!((miss(&key), miss(&key)), (None, None));
    assert!(!cycle_errors::missed(&core, &v, &key, &fail(ErrorCode::SwapReverted, "eth_titan")));
    assert_eq!((miss(&key), miss(&key)), (None, None));

    // Большее из двух пауз.
    set(&core, "signal.route_cooldown_s", Scope::Global, json!(2000)).await;
    assert!(miss(&key).is_some_and(|d| d > Duration::from_secs(1990)));
    // Открытый канал (641): тот же счёт и та же пауза, и при signal.route_cooldown_s = 0; сеть любая.
    set(&core, "signal.route_cooldown_s", Scope::Global, json!(0)).await;
    for (name, n) in [("send.private_miss_max", 3), ("send.private_miss_pause_s", 900)] {
        set(&core, name, Scope::Venue("bsc_dex".into()), json!(n)).await;
    }
    for (venue, channel) in [("eth_dex", "ethereum_public"), ("bsc_dex", "public")] {
        let open = || {
            assert!(cycle_errors::missed(&core, &id(venue), venue, &fail(ErrorCode::TxNotIncluded, channel)));
            cycle_pause::left(&core, venue)
        };
        assert_eq!((open(), open()), (None, None), "{venue}");
        assert!(open().is_some_and(|d| d > Duration::from_secs(890)), "{venue}");
    }
    assert_eq!(cycle_pause::left(&core, "k2"), None, "другой круг не стоит");
}

#[tokio::test]
async fn a_stopped_coin_is_refused_before_the_calculation() {
    let core = core("gate").await;
    let kinds = [("eth_dex", VenueKind::Dex), ("bsc_dex", VenueKind::Dex), ("mexc", VenueKind::Cex), ("bingx", VenueKind::Cex)];
    *wr(&core.inner.kinds) = kinds.into_iter().map(|(v, k)| (id(v), k)).collect();
    let a = core.inner.deps.settings.accounts();
    for (w, row) in [("w1", "mexc"), ("w2", "bingx")] {
        a.add(w, w, &format!("dex_key_{w}"), &format!("eth_dex:{w}"), "тест").await.unwrap();
        for dex in ["eth_dex", "bsc_dex"] {
            let row = a.row_key(row, dex).into_owned();
            a.map_set(&row, Some(w), "тест").await.unwrap();
        }
    }
    let asset = dos().direction.asset;
    let coin = scope_id(&asset);
    let to = |buy: &str, sell: &str| Direction { asset: asset.clone(), buy_on: id(buy), sell_on: id(sell), buy_cash: crate::core::types::Cash::Base, sell_cash: crate::core::types::Cash::Base };
    let check = |buy: &str, sell: &str| private_buy_gate::check(&core, &to(buy, sell));
    // Готового строителя нет: ни купить, ни продать в Ethereum; BSC не касается.
    assert!(check("eth_dex", "mexc").unwrap_err().contains("готового для покупок нет"));
    assert!(check("mexc", "eth_dex").unwrap_err().contains("готового для продаж нет"));
    assert_eq!(check("bsc_dex", "mexc"), Ok(()));
    let titan = || Scope::Channel("eth_titan".into());
    set(&core, "channel.url", titan(), json!("https://rpc.titanbuilder.xyz")).await;
    set(&core, "channel.enabled", titan(), json!(true)).await;
    // Продаже пределы невхода не нужны.
    assert_eq!(check("mexc", "eth_dex"), Ok(()));
    assert!(check("eth_dex", "mexc").unwrap_err().contains("send.private_miss_max"));
    for (name, n) in [("send.private_miss_max", 3), ("send.private_miss_pause_s", 900)] {
        set(&core, name, Scope::Venue("eth_dex".into()), json!(n)).await;
    }
    assert_eq!(check("eth_dex", "mexc"), Ok(()));

    // Перед ордером — ни одного нового чтения: отсев до 670 читал список закрытых входов обычным чтением и, у покупки, coin.late_buy.
    let s = &core.inner.deps.settings;
    let (list, _) = during(|| s.list(withdraw_block::VENUES, At { venue: None, coin: Some(&coin) }));
    let (late, _) = during(|| s.get_exact(LATE, &Scope::Coin(coin.clone())));
    for (buy, sell, was) in [("eth_dex", "mexc", list + late), ("mexc", "eth_dex", list), ("mexc", "bsc_dex", list), ("bsc_dex", "mexc", list)] {
        let d = to(buy, sell);
        let (n, out) = during(|| withdraw_block::check(&core, &d).and_then(|()| private_buy_gate::check(&core, &d)));
        assert_eq!(out, Ok(()));
        assert!(n <= was, "{buy} → {sell}: чтений {n}, было {was}");
    }

    set(&core, LATE, Scope::Coin(coin.clone()), json!("кошелёк w1: сделка д627, tx 0x01")).await;
    assert!(check("eth_dex", "mexc").unwrap_err().contains("Снять стоп"));
    // Другой кошелёк, продажа на DEX, другая сеть — не стоят.
    for (buy, sell) in [("eth_dex", "bingx"), ("mexc", "eth_dex"), ("bsc_dex", "mexc")] {
        assert_eq!(check(buy, sell), Ok(()), "{buy} → {sell}");
    }
    core.inner.deps.settings.set(LATE, Scope::Coin(coin.clone()), None, "тест").await.unwrap();
    assert_eq!(check("eth_dex", "mexc"), Ok(()));

    // Пауза невходов, которую посчитал адаптер, видна ядру.
    let who = Who { venue: "eth_dex", account: Some("w2"), coin: &coin };
    who.miss(2, Duration::from_secs(900));
    assert_eq!(check("eth_dex", "bingx"), Ok(()));
    who.miss(2, Duration::from_secs(900));
    assert!(check("eth_dex", "bingx").unwrap_err().contains("send.private_miss_max"));
    assert_eq!(check("eth_dex", "mexc"), Ok(()));
    who.bought();
    assert_eq!(check("eth_dex", "bingx"), Ok(()));
}
