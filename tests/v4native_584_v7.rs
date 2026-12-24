//! Файл: tests/v4native_584_v7.rs
//! Что проверяет: решение 584, часть 3 (Б, бот) — исполнитель v7 на артефактах contracts/out/v7 (CI-сборка) и записи
//! маршрута routes_2026-10-29 (route_common::parts):
//! - Version::V7: метка, разбор, код в сети узнаётся (version_of), движок = движок v6, код создания = bin + обёртка,
//!   заёмщик FlashCycle несёт код создания v7 целиком;
//! - класс «19 нативный без крючка» в CLASSES; у v7 приняты классы записей Ethereum, BSC, Arbitrum и Base (решение 617);
//! - нативный пул исполнителем (pool_gate.rs native_step): S не задана — прежняя причина («нативная валюта», побайтно); S = да, кошелёк проб с исполнителем
//!   v5 — «только исполнитель v7»; v7 до фоновой сверки — «ещё не сверен»; обычный пул — как раньше;
//! - check_tokens_v7: пара нативного ключа (обёртка ↔ currency1), обычный ключ — прежнее правило.
//!
//! Что ждёт записи: З8 / ЗИ8 (flash_sim v7) — заёмщик с v7.
//! От чего зависит: exec/executor/{code, code_v7, live_class, live_proof, pool_gate, entry, kind_key, call}.rs.

mod route_common;

use alloy_primitives::aliases::I24;
use alloy_primitives::Address;
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::code::{self, Version};
use arb::venues::bsc_dex::exec::executor::live_rule::{CLASSES, Class, Hook};
use arb::venues::bsc_dex::exec::executor::{code_v7, entry, kind_key, live_proof};
use arb::venues::bsc_dex::exec::flash::code as flash_code;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::v4_native_gate::SWITCH;

#[test]
fn version_v7_artifacts() {
    assert_eq!((Version::parse("v7"), Version::V7.label()), (Some(Version::V7), "v7"));
    let rt = code::runtime_of(Version::V7).unwrap();
    assert_eq!(code::version_of(&rt).unwrap(), Some(Version::V7));
    assert_eq!(code_v7::engine().unwrap(), code::engine_v6().unwrap(), "движок v7 = движок v6");
    assert!(!code_v7::module().unwrap().is_empty());
    let w = Address::repeat_byte(0x11);
    let c = code::creation_for(Version::V7, w).unwrap();
    assert_eq!(&c[c.len() - 20..], w.as_slice(), "аргумент конструктора — обёртка");
    let f = flash_code::creation(Version::V7, w).unwrap();
    assert!(f.windows(c.len()).any(|x| x == &c[..]), "код создания заёмщика несёт код создания v7 целиком");
    assert_eq!(code::runtime_sha256_of(Version::V7), code_v7::runtime_sha256());
    assert!(CLASSES.contains(&Class { kind: 19, hook: Hook::Native }));
    let v = live_proof::verdicts_of(Version::V7, Some(10)).as_ref().unwrap();
    assert!(v.iter().all(|x| !x.accepted), "у v7 в Optimism записи приёмки нет — все классы не приняты");
}

/// Записи приёмки v7 (ЗИ7 — BSC 23.12.2026; решение 617 — Ethereum, Arbitrum и Base на блоках до паузы Balancer V3): SHA трёх частей = сборка, приняты ровно эти классы.
#[test]
fn v7_records_accepted_classes() {
    use Hook::{Native, Without};
    let want: [(u64, &[(u8, Hook)]); 4] = [
        (1, &[(19, Without), (23, Without), (19, Native)]),
        (42161, &[(19, Without), (23, Without), (19, Native)]),
        (8453, &[(19, Without), (20, Without), (21, Without), (23, Without), (19, Native), (20, Native), (21, Native)]),
        (56, &[(19, Without), (19, Native), (20, Without), (20, Native), (21, Without), (21, Native)]),
    ];
    for (chain, classes) in want {
        let v = live_proof::verdicts_of(Version::V7, Some(chain)).as_ref().unwrap();
        for x in v {
            let must = classes.contains(&(x.class.kind, x.class.hook));
            assert_eq!(x.accepted, must, "сеть {chain}, {}: {}", x.class.label(), x.why);
        }
    }
}

#[tokio::test]
async fn native_step_only_v7_with_switch() {
    let p = route_common::parts().await;
    let base = p.quoting().reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::ZERO,
        currency1: route_common::USDT,
        fee: 3000,
        tick_spacing: I24::try_from(60i32).unwrap(),
        hooks: Address::ZERO,
    });
    let mut e = base.clone();
    e.family = families::make("x-584-v7", "uniswap_v4").unwrap();
    e.pool.reference = PoolRef::Singleton { manager: Address::repeat_byte(0x4e), id: key.id() };
    e.pool.token0 = route_common::WBNB;
    e.pool.token1 = route_common::USDT;
    e.key = Some(key);
    let x = format!("{:#x}", Address::repeat_byte(0x7e));
    route_common::executor(&p, &x).await;
    let q = p.quoting();
    let why = entry::fits(&q.ctx, &e).unwrap_err();
    assert!(why.contains("нативная валюта") && !why.contains(SWITCH), "без S — прежняя причина: {why}");
    p.ctx.settings.set(SWITCH, Scope::Dex("x-584-v7".into()), Some(json!(true)), "тест").await.unwrap();
    let why = entry::fits(&q.ctx, &e).unwrap_err();
    assert!(why.contains("только исполнитель v7"), "{why}");
    let a = p.ctx.settings.accounts();
    let id = a.wallets().into_iter().find(|w| w.name == "тест").unwrap().id;
    a.set_executor_version_at(q.ctx.place.id, &id, &x, Some("v7".into()), None, "тест").await.unwrap();
    // Запись кошелька «v7», а код в этом процессе ещё не сверен (фон — exec/native_warm.rs): закрыто с причиной. После сверки
    // шаг открыт записью ЗИ7 — tests/v4native_584_warm.rs.
    let why = entry::fits(&q.ctx, &e).unwrap_err();
    assert!(why.contains("ещё не сверен"), "{why}");
    assert!(!entry::fits_ok(&q.ctx, &e));
    // Обычный пул — прежний итог.
    assert_eq!(entry::fits(&q.ctx, &base).is_ok(), entry::fits_ok(&q.ctx, &base));
}

#[test]
fn native_key_tokens() {
    let (w, t) = (Address::repeat_byte(0xbb), Address::repeat_byte(0x55));
    assert!(kind_key::check_tokens_v7((Address::ZERO, t), w, t).is_ok());
    assert!(kind_key::check_tokens_v7((Address::ZERO, t), t, w).is_ok());
    assert!(kind_key::check_tokens_v7((Address::ZERO, t), Address::ZERO, t).is_err());
    assert!(kind_key::check_tokens_v7((Address::ZERO, t), t, t).is_err());
    assert_eq!(
        kind_key::check_tokens_v7((w, t), w, t),
        kind_key::check_tokens((w, t), w, t),
        "обычный ключ — прежнее правило"
    );
    assert!(kind_key::check_tokens((Address::ZERO, t), w, t).is_err(), "v5 / v6: нативная валюта — отказ, как раньше");
}
