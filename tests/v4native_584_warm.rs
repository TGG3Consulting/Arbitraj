//! Файл: tests/v4native_584_warm.rs
//! Что проверяет: решение 584 (Д4) — сверка исполнителя v7 идёт фоном (exec/native_warm.rs), перед ордером новых запросов к
//! узлу нет:
//! - старт (запись кошелька «v7», память процесса пуста): нативный шаг закрыт с причиной «ещё не сверен», узел не ждём; после
//!   фонового прохода — открыт, первая и повторная сделка (onchain::ensure — то, что ждёт exec/executor/trade.rs и
//!   exec/cycle_exec.rs) — 0 запросов;
//! - посторонняя настройка — 0 запросов и у сделки, и у фона;
//! - новый адрес исполнителя — закрыт до фонового прохода, затем 0 запросов;
//! - модуль не тот — закрыт, повтора без изменения настроек нет;
//! - кошелёк с заёмщиком: пара сверяется фоном, после посторонней настройки займ (flash::onchain::ensure) — 0 запросов.
//!
//! От чего зависит: exec/{native_warm, executor/onchain, executor/entry, flash/onchain}.rs, contracts/out/{v7, flash},
//! v4native_node (локальный узел), route_common.

mod route_common;
mod v4native_node;

use alloy_primitives::aliases::I24;
use alloy_primitives::Address;
use serde_json::json;
use zeroize::Zeroizing;

use arb::core::types::PoolRef;
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::code::{self, Version};
use arb::venues::bsc_dex::exec::executor::{code_v7, entry, onchain};
use arb::venues::bsc_dex::exec::flash::{code as flash_code, onchain as flash_onchain};
use arb::venues::bsc_dex::exec::native_warm;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native_gate::SWITCH;
use arb::venues::bsc_dex::wallet::signer;
use v4native_node::Node;

const DEX: &str = "x-584-warm";
const NONE: [String; 0] = [];
const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Окружение: узел, ключ примера EIP-155 (https://eips.ethereum.org/EIPS/eip-155) кошелька «тест», DEX с включателем,
/// нативный пул. Возвращает: части, узел, пул, адрес кошелька.
async fn setup(first: Address) -> (Parts, Node, Entry, Address) {
    let p = route_common::parts().await;
    let n = Node::start().await;
    n.attach(&p.ctx).await;
    let pw = || Zeroizing::new("pw".to_string());
    p.ctx.vault.create(pw(), KDF).await.unwrap();
    for name in ["wallet.test.key", "wallet.loan.key"] {
        let key = Zeroizing::new(format!("0x{}", "46".repeat(32)));
        p.ctx.vault.change(pw(), name, Some(key), KDF).await.unwrap();
    }
    route_common::executor(&p, &format!("{first:#x}")).await;
    set(&p, SWITCH, Scope::Dex(DEX.into()), json!(true)).await;
    set(&p, "dex.native_wrapped", venue(), json!(route_common::WBNB)).await;
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::ZERO,
        currency1: route_common::USDT,
        fee: 500,
        tick_spacing: I24::try_from(10i32).unwrap(),
        hooks: Address::ZERO,
    });
    let mut e: Entry = p.quoting().reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    e.family = families::make(DEX, "uniswap_v4").unwrap();
    e.pool.reference = PoolRef::Singleton { manager: Address::repeat_byte(0x4e), id: key.id() };
    (e.pool.token0, e.pool.token1) = (route_common::WBNB, route_common::USDT);
    e.key = Some(key);
    let wallet = signer::address(&p.ctx).unwrap();
    (p, n, e, wallet)
}

fn venue() -> Scope {
    Scope::Venue("bsc_dex".into())
}

async fn set(p: &Parts, k: &str, sc: Scope, x: serde_json::Value) {
    p.ctx.settings.set(k, sc, Some(x), "тест").await.unwrap();
}

/// Размещённый v7: коды сборки и слоты конструктора [owner, wnative, движок, модуль].
fn deployed(n: &Node, x: Address, owner: Address) {
    n.code(x, code::runtime_of(Version::V7).unwrap());
    n.code(x.create(1), code_v7::engine().unwrap());
    n.code(x.create(2), code_v7::module().unwrap());
    for (i, a) in [owner, route_common::WBNB, x.create(1), x.create(2)].into_iter().enumerate() {
        n.slot(x, i as u8, a);
    }
}

#[tokio::test]
async fn executor_v7_is_checked_before_the_deal() {
    let (x, y, z) = (Address::repeat_byte(0x71), Address::repeat_byte(0x72), Address::repeat_byte(0x73));
    let (p, n, e, wallet) = setup(x).await;
    for a in [x, y, z] {
        deployed(&n, a, wallet);
    }
    n.code(z.create(2), code_v7::engine().unwrap());
    let fits = || entry::fits(&p.ctx, &e).map(|(_, a)| a);
    // Старт процесса: запись кошелька говорит «v7», память пуста.
    let a = p.ctx.settings.accounts();
    let id = a.wallets()[0].id.clone();
    let v7 = Some("v7".to_string());
    a.set_executor_version_at("bsc_dex", &id, &format!("{x:#x}"), v7, None, "тест").await.unwrap();
    assert!(fits().unwrap_err().contains("ещё не сверен"), "{:?}", fits());
    assert_eq!(n.taken(), NONE, "не готово — узел не ждём");
    n.down(true);
    assert!(native_warm::once(&p.ctx).await, "узел молчит — повтор");
    n.down(false);
    n.taken();
    assert!(!native_warm::once(&p.ctx).await);
    assert_eq!(n.taken().len(), 7, "фон: код фронта, слоты и коды движка и модуля, владелец, обёртка");
    for deal in ["первая", "повторная"] {
        assert_eq!(fits(), Ok(Address::repeat_byte(0x4e)), "{deal}");
        assert_eq!(onchain::ensure(&p.ctx, x, wallet).await.unwrap(), Version::V7);
        assert_eq!(n.taken(), NONE, "{deal} сделка: 0 запросов");
    }
    set(&p, "smart.max_splits", venue(), json!(4)).await;
    assert!(fits().is_ok() && onchain::ensure(&p.ctx, x, wallet).await.is_ok() && !native_warm::once(&p.ctx).await);
    assert_eq!(n.taken(), NONE, "посторонняя настройка: 0 запросов");
    // Новый адрес исполнителя.
    route_common::executor(&p, &format!("{y:#x}")).await;
    assert!(fits().is_err());
    assert_eq!(n.taken(), NONE, "новый адрес не сверен — узел не ждём");
    assert!(!native_warm::once(&p.ctx).await);
    n.taken();
    assert!(fits().is_ok());
    assert_eq!(onchain::ensure(&p.ctx, y, wallet).await.unwrap(), Version::V7);
    assert_eq!(n.taken(), NONE, "после смены адреса: 0 запросов");
    // Модуль по второму CREATE не тот.
    route_common::executor(&p, &format!("{z:#x}")).await;
    assert!(!native_warm::once(&p.ctx).await, "отказ по существу — без повтора");
    assert!(fits().is_err());
}

#[tokio::test]
async fn borrower_pair_is_checked_before_the_deal() {
    let (p, n, _, wallet) = setup(Address::repeat_byte(0x74)).await;
    let b = Address::repeat_byte(0x75);
    let x = b.create(1);
    n.code(b, flash_code::runtime().unwrap());
    n.slot(b, 0, wallet);
    n.slot(b, 1, x);
    deployed(&n, x, b);
    let a = p.ctx.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "займ", "wallet.loan.key", "bsc_dex:займ", "тест").await.unwrap();
    a.set_borrower("bsc_dex", &id, Some(format!("{b:#x}")), "тест").await.unwrap();
    let checked = (Some(format!("{x:#x}")), Some("v7".to_string()));
    a.set_borrower_checked("bsc_dex", &id, &format!("{b:#x}"), checked, "тест").await.unwrap();
    let c = p.ctx.with_account(&id);
    assert_eq!(c.exec_info(), Some((x, Some(Version::V7))));
    native_warm::once(&p.ctx).await;
    assert!(!n.taken().is_empty(), "пара заёмщика сверена фоном");
    for k in [3, 4] {
        assert_eq!(flash_onchain::ensure(&c, b, wallet).await.unwrap(), (x, Version::V7));
        assert_eq!(n.taken(), NONE, "займ: 0 запросов перед ордером");
        set(&p, "smart.max_splits", venue(), json!(k)).await;
    }
}
