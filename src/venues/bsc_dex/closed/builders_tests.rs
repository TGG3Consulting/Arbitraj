//! Файл: venues/bsc_dex/closed/builders_tests.rs
//! Что проверяет: строители Ethereum (builders.rs) — тот же список у ядра; готовность для каждой цели и число чтений настроек (решения
//! 667, 670); признак «готов к продаже», посчитанный при записи настройки; узнавание строителя по extraData.
//! Кто вызывает: cargo test. От чего зависит: closed/builders.rs, settings/{closed_channels, snapshot}.rs. Настройки: числа теста.

use super::*;

/// Ядро узнаёт закрытые каналы по тому же списку (settings/closed_channels.rs).
#[test]
fn core_knows_the_same_channels() {
    assert_eq!(ALL.each_ref().map(|b| b.id), crate::settings::closed_channels::IDS);
}

/// Правило «перед ордером — ни одной новой операции» (решение 667): выбор строителя для покупки читает настройки столько же раз,
/// сколько lane, — а он тот же, что стоял на пути покупки до 667. Проверено при каждом состоянии строителя.
#[tokio::test]
async fn a_purchase_reads_no_more_settings_than_before() {
    use crate::settings::snapshot::reads::during;
    use serde_json::json;
    let c = crate::venues::bsc_dex::settings_epoch::tests::ctx("builder-reads").await;
    let (b, venue) = (&ALL[0], Scope::Venue(c.place.id.into()));
    let own = || Scope::Channel(b.id.into());
    let same = |ready: [bool; 4], step: &str| {
        let (was, old) = during(|| b.lane(&c));
        for (p, ready) in [Purpose::Buy, Purpose::Cycle, Purpose::Sell].into_iter().zip(&ready[1..]) {
            let (now, got) = during(|| b.lane_for(&c, p));
            assert!(now <= was, "{step}, {p:?}: чтений {now}, было {was}");
            assert_eq!(got.is_ok(), *ready, "{step}, {p:?}");
        }
        assert_eq!(old.is_ok(), ready[0], "{step}");
    };
    let set = async |name: &str, scope: Scope, v: serde_json::Value| {
        c.settings.set(name, scope, Some(v), "тест").await.unwrap();
    };
    same([false; 4], "не задан");
    set("channel.enabled", own(), json!(true)).await;
    same([false; 4], "без адреса");
    set("channel.url", own(), json!("https://rpc.titanbuilder.xyz")).await;
    same([false, false, false, true], "без пределов невхода: продажам они не нужны");
    for name in LIMITS {
        set(name, venue.clone(), json!(3)).await;
    }
    same([true; 4], "готов");
    set("channel.off_for_cycles", own(), json!(true)).await;
    same([true, true, false, true], "выключен для кругов");
    set("channel.off_for_buys", own(), json!(true)).await;
    set("channel.off_for_cycles", own(), json!(false)).await;
    same([true, false, true, true], "выключен для покупок");
    c.settings.set("channel.off_for_buys", own(), None, "тест").await.unwrap();
    same([true; 4], "отметка очищена");
    set("channel.off_for_sells", own(), json!(true)).await;
    same([true, true, true, false], "выключен для продаж");
    set("channel.off_for_sells", own(), json!(false)).await;
    set("channel.enabled", own(), json!(false)).await;
    same([false; 4], "выключен человеком");
}

/// Решение 670: признак «есть строитель для продажи и для покупки», посчитанный при записи настройки, — то же, что ответит lane_for;
/// читается он одним обращением, сколько бы строителей ни было, а у покупки — вместе с coin.late_buy, которую читали и раньше.
#[tokio::test]
async fn sale_readiness_is_counted_ahead_and_agrees_with_the_lanes() {
    use crate::settings::closed_channels::{purchase, sells_ready};
    use crate::settings::snapshot::reads::during;
    use serde_json::json;
    let c = crate::venues::bsc_dex::settings_epoch::tests::ctx("sale-ready").await;
    let own = |id: &str| Scope::Channel(id.into());
    for (name, id, v, ready) in [
        ("channel.enabled", "eth_titan", json!(true), false),
        ("channel.url", "eth_titan", json!("https://rpc.titanbuilder.xyz"), true),
        ("channel.off_for_buys", "eth_titan", json!(true), true),
        ("channel.off_for_sells", "eth_titan", json!(true), false),
        ("channel.url", "eth_quasar", json!("https://rpc.quasar.win"), false),
        ("channel.enabled", "eth_quasar", json!(true), true),
        ("channel.enabled", "eth_quasar", json!(false), false),
        ("channel.off_for_sells", "eth_titan", json!(false), true),
        ("channel.enabled", "public", json!(true), true),
    ] {
        c.settings.set(name, own(id), Some(v), "тест").await.unwrap();
        let (n, got) = during(|| sells_ready(&c.settings));
        assert_eq!((n, got), (1, ready), "{name} {id}");
        assert_eq!(ALL.iter().any(|b| b.lane_for(&c, Purpose::Sell).is_ok()), ready, "{name} {id}");
    }
    let venue = || Scope::Venue(c.place.id.into());
    for (name, scope, v, ready) in [
        ("channel.off_for_buys", own("eth_titan"), json!(false), false),
        ("send.private_miss_max", venue(), json!(3), false),
        ("send.private_miss_pause_s", venue(), json!(900), true),
        ("channel.off_for_buys", own("eth_titan"), json!(true), false),
    ] {
        c.settings.set(name, scope, Some(v), "тест").await.unwrap();
        let (was, _) = during(|| c.settings.get_exact("coin.late_buy", &Scope::Coin("м".into())));
        let (n, got) = during(|| purchase(&c.settings, "coin.late_buy", "м"));
        assert_eq!((n, got), (was, (None, ready)), "{name}");
        assert_eq!(ALL.iter().any(|b| b.lane_for(&c, Purpose::Buy).is_ok()), ready, "{name}");
    }
}

/// extraData блоков Ethereum, снятые 24.12.2026.
#[test]
fn builder_is_known_by_its_block() {
    for (extra, id) in [
        ("Titan (titanbuilder.xyz)", Some("eth_titan")),
        ("BuilderNet", Some("eth_buildernet")),
        ("✨ Quasar (quasar.win) ✨", Some("eth_quasar")),
        ("Eureka (eurekabuilder.xyz)", Some("eth_eureka")),
        ("bombora.build 🌊", Some("eth_bombora")),
        ("Zeus (zeusbuilder.xyz)", None),
        ("reth/v2.11.0/linux", None),
        ("", None),
    ] {
        assert_eq!(of_block(extra.as_bytes()).map(|b| b.id), id, "{extra}");
    }
}
