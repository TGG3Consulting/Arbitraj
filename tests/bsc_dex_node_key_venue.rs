//! Файл: tests/bsc_dex_node_key_venue.rs
//! Что делает: аудит settle-node п. 3 — ключ провайдера узла у каждой площадки DEX свой: секрет «<имя>.<площадка>»
//! (node/failover.rs venue_key), не введён — прежнее общее имя (обратная совместимость BSC и текущих настроек).
//! Подстановка вместо {key} — ctx_url.rs with_key (через неё идут node/rpc.rs, node/ws.rs, node/failover.rs,
//! node/chain_seen.rs, send/ready.rs). Значения ключей — условные строки теста (сеть не нужна).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{ctx, node::failover}, arb::secrets, tests/route_common.

mod route_common;

use arb::secrets::crypto::KdfParams;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::node::failover::{NODE_KEYS, venue_key};
use zeroize::Zeroizing;

const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

#[tokio::test]
async fn venue_node_key_wins_and_shared_key_is_fallback() {
    let mut ctx = route_common::ctx().await;
    let pw = || Zeroizing::new("pw".to_string());
    // Копия хранилища секретов (общая память, Arc) — окружение ниже меняет площадку.
    let vault = ctx.vault.clone();
    vault.create(pw(), KDF).await.unwrap();
    let put = async |name: &str, v: &str| {
        let v = Some(Zeroizing::new(v.to_string()));
        vault.change(pw(), name, v, KDF).await.unwrap();
    };
    for n in NODE_KEYS {
        put(n, "shared").await;
    }
    let url = "https://node.example/{key}";
    let base = Place {
        id: "base_dex",
        all: &["bsc_dex", "base_dex"],
    };
    // Своего ключа нет — общий (как до аудита).
    ctx.place = base;
    for n in NODE_KEYS {
        assert_eq!(
            ctx.with_key(url, n).unwrap().as_str(),
            "https://node.example/shared"
        );
    }
    // Свой ключ площадки base_dex — он; BSC по-прежнему общий.
    for n in NODE_KEYS {
        put(&venue_key(n, "base_dex"), "own").await;
    }
    for n in NODE_KEYS {
        assert_eq!(
            ctx.with_key(url, n).unwrap().as_str(),
            "https://node.example/own"
        );
    }
    ctx.place = Place::BSC;
    for n in NODE_KEYS {
        assert_eq!(
            ctx.with_key(url, n).unwrap().as_str(),
            "https://node.example/shared"
        );
    }
    // Не ключ узла — суффикс не ищется.
    put(&venue_key("index.api_key", "base_dex"), "own").await;
    put("index.api_key", "shared").await;
    ctx.place = base;
    assert_eq!(
        ctx.with_key(url, "index.api_key").unwrap().as_str(),
        "https://node.example/shared"
    );
    assert_eq!(
        venue_key("bsc.node_http_key", "base_dex"),
        "bsc.node_http_key.base_dex"
    );
}
