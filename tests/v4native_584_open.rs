//! Файл: tests/v4native_584_open.rs
//! Что проверяет: решение 584 — ворота Universal Router открываются по записи ЗИ3 (BSC, роутер Uniswap 2.0), и только так:
//! - DEX с настройками записи и dex.v4_native_exec = да, код роутера ещё не прочитан — закрыто;
//! - сборка команд пробы (exec/chain_native.rs) читает код (локальный узел отвечает кодом из сети — выгрузка
//!   tests/data/v4native_codes_2026-12-23) — команды собраны, ворота Ur / Exec / Graph открыты, ключ графа сменился
//!   (граф, собранный до пробы, пересобирается);
//! - включатель «нет» — закрыто при той же памяти кода; другой код по адресу роутера, другой Permit2 — закрыто;
//! - вид Infinity Bin у роутера, чья запись его клеток не несёт, — закрыт.
//!
//! От чего зависит: pools/{v4_native_gate, v4_native_ur, v4_native_stamp}.rs, exec/chain_native.rs, route_common.

mod route_common;

use alloy_primitives::aliases::I24;
use alloy_primitives::{Address, U256};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::chain::Step;
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::exec::{chain_native, ur};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native_gate::{self as gate, Gate};
use arb::venues::bsc_dex::pools::v4_native_stamp;

const ROUTER: &str = "0x1906c1d672b88cd1b9ac7593301ca990f94eae07";
const PERMIT2: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
const WBNB: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";

/// Локальный узел: на любой запрос — код `code` (ответ eth_getCode). Возвращает адрес.
async fn node(code: String) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 64 * 1024];
            let k = s.read(&mut buf).await.unwrap_or(0);
            let text = String::from_utf8_lossy(&buf[..k]).to_string();
            let v: Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null);
            assert_eq!(v["method"], "eth_getCode");
            let reply = json!({"jsonrpc": "2.0", "id": v["id"], "result": code}).to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                reply.len()
            );
            let _ = s.write_all((head + &reply).as_bytes()).await;
        }
    });
    url
}

fn code_of(name: &str) -> String {
    let p = format!("tests/data/v4native_codes_2026-12-23/bsc/{name}.runtime.hex");
    format!("0x{}", std::fs::read_to_string(p).unwrap().trim())
}

/// Нативный пул Uniswap V4 DEX `id` (ключ (0x0, USDT), обёртка площадки).
fn native(base: &Entry, id: &'static str) -> Entry {
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::ZERO,
        currency1: route_common::USDT,
        fee: 500,
        tick_spacing: I24::try_from(10i32).unwrap(),
        hooks: Address::ZERO,
    });
    let mut e = base.clone();
    e.family = families::make(id, "uniswap_v4").unwrap();
    e.pool.reference = PoolRef::Singleton { manager: Address::repeat_byte(0x4e), id: key.id() };
    (e.pool.token0, e.pool.token1) = (WBNB.parse().unwrap(), route_common::USDT);
    e.key = Some(key);
    e
}

/// Окружение: узел с кодом `code`, DEX `id` вида `kind` с настройками записи, включатель «да».
async fn setup(id: &'static str, kind: &str, permit2: &str, code: String) -> (Parts, Entry) {
    let p = route_common::parts().await;
    let url = node(code).await;
    let (g, v, d) = (Scope::Global, Scope::Venue("bsc_dex".into()), Scope::Dex(id.into()));
    for (k, sc, x) in [
        ("bsc.node_http_url", &g, json!(url)),
        ("bsc.node_http_rps", &g, json!(100)),
        ("http.timeout_ms", &g, json!(5000)),
        ("http.body_idle_ms", &g, json!(5000)),
        ("http.total_ms", &g, json!(10000)),
        ("http.max_body_bytes", &g, json!(1_000_000)),
        ("dex.native_wrapped", &v, json!(WBNB)),
        ("dex.kind", &d, json!(kind)),
        ("dex.universal_router", &d, json!(ROUTER)),
        ("dex.permit2", &d, json!(permit2)),
        (gate::SWITCH, &d, json!(true)),
    ] {
        p.ctx.settings.set(k, sc.clone(), Some(x), "тест").await.unwrap();
    }
    let base = p.quoting().reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let e = native(&base, id);
    (p, e)
}

async fn build(p: &Parts, e: &Entry) -> bool {
    let q = p.quoting();
    let order = Order { token_in: e.pool.token0, token_out: e.pool.token1, amount_in: U256::from(10u64), min_out: U256::from(1u8) };
    let s = Step { entry: e.clone(), order, from_wallet: true, to_wallet: true };
    let t = (ROUTER.parse().unwrap(), PERMIT2.parse().unwrap());
    chain_native::commands(&q.ctx, &s, ur::Format::Uniswap20, Address::repeat_byte(0xa1), t).await.is_ok()
}

#[tokio::test]
async fn gate_opens_by_record_after_code_is_read() {
    let (p, e) = setup("x-584-open", "uniswap_v4", PERMIT2, code_of("ur_uniswap")).await;
    let q = p.quoting();
    assert!(!gate::allows(&q.ctx, &e, Gate::Ur), "код роутера ещё не прочитан");
    let before = v4_native_stamp::stamp(&q.ctx);
    assert!(build(&p, &e).await, "проба собирает команды: запись и код сошлись");
    for g in [Gate::Ur, Gate::Exec, Gate::Graph] {
        assert!(gate::allows(&q.ctx, &e, g), "ворота {g:?} открыты записью");
    }
    assert!(!gate::ur_closed(&q.ctx, &e.pool.reference));
    assert_ne!(v4_native_stamp::stamp(&q.ctx), before, "ключ графа сменился — граф пересоберётся");
    // По адресу роутера другой код (новое поколение настроек — код перечитан): закрыто; вернулся прежний — открыто.
    for (code, open) in [("ur_pancake_infinity", false), ("ur_uniswap", true)] {
        let url = node(code_of(code)).await;
        p.ctx.settings.set("bsc.node_http_url", Scope::Global, Some(json!(url)), "тест").await.unwrap();
        assert_eq!(build(&p, &e).await, open, "код {code}");
        assert_eq!(gate::allows(&p.quoting().ctx, &e, Gate::Ur), open, "код {code}");
    }
    let d = Scope::Dex("x-584-open".into());
    p.ctx.settings.set(gate::SWITCH, d, Some(json!(false)), "тест").await.unwrap();
    assert!(!gate::allows(&p.quoting().ctx, &e, Gate::Ur), "включатель «нет»");
    assert!(!build(&p, &e).await);
}

#[tokio::test]
async fn gate_stays_closed_when_binding_differs() {
    for (id, kind, permit2) in [
        ("x-584-p2", "uniswap_v4", "0x31c2F6fcFf4F8759b3Bd5Bf0e1084A055615c768"),
        ("x-584-kind", "pancakeswap_infinity_bin", PERMIT2),
    ] {
        let (p, e) = setup(id, kind, permit2, code_of("ur_uniswap")).await;
        assert!(!build(&p, &e).await, "{id}");
        assert!(!gate::allows(&p.quoting().ctx, &e, Gate::Ur), "{id}");
    }
}
