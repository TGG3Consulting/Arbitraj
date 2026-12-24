//! Файл: tests/size_quote_inputs_642/gates.rs
//! Что делает: решение 642 — код крючка, проба исполнителя и ворота нативного V4 как входы отпечатка (часть
//! tests/size_quote_inputs_642.rs).
//! Кто вызывает: tests/size_quote_inputs_642.rs.
//! От чего зависит: tests/{route_common, v4native_hooks, v4native_node, v4native_rec}.

use std::time::Duration;

use alloy_primitives::{Address, Bytes};
use serde_json::{Value, json};

use arb::core::types::Asset;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::hook_code::{self, News};
use arb::venues::bsc_dex::check::pass_judge::Outcome;
use arb::venues::bsc_dex::ctx::BSC_ID;
use arb::venues::bsc_dex::exec::executor::pool_pass::{self, Fact, State};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::v4_native::is_native;
use arb::venues::bsc_dex::pools::v4_native_gate::{self, Gate, SWITCH};
use arb::venues::bsc_dex::pools::v4_native_ur;

use crate::Steps;
use crate::route_common::{self, USDT, WBNB};
use crate::v4native_hooks::{DEX, HOUR, Pool, bound, idents, open, pool_entry, pools, setup};
use crate::v4native_node::{Node, set};
use crate::v4native_rec::adr;

/// Universal Router 2.1.2 Ethereum и его привязка (tests/data/v4_native_ur_ethereum_2026-12-23/README.md).
const ROUTER: &str = "0x23617e59a5925b2a4bf75d73ff6711cd0b29de85";
const PERMIT2: &str = "0x000000000022d473030f116ddee9f6b43ac78ba3";
const WETH: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";

fn venue() -> Scope {
    Scope::Venue(BSC_ID.into())
}

#[tokio::test]
async fn hook_code_and_executor_probe_change_the_stamp() {
    let x = Address::repeat_byte(0x91);
    let (p, _n) = setup(x).await;
    let known = idents("ethereum");
    let all = pools("ethereum");
    assert_eq!(all.len(), 4);
    for pool in all {
        let e = pool_entry(&p, &pool.row);
        let hook = adr(&pool.row["hooks"]);
        let ident = *known
            .iter()
            .find(|i| i.hook == hook)
            .expect("крючок в hook_idents");
        p.registry.put(e.clone());
        let mut s = Steps::new(&p, e.coin);
        assert_eq!(hook_code::note(BSC_ID, ident), News::First);
        s.moved("код крючка прочитан");
        assert_eq!(hook_code::note(BSC_ID, ident), News::Same);
        s.still("тот же код");
        assert_eq!(pool.outcome, Outcome::Passed);
        let probe = |age: Duration| {
            let fact = Fact {
                state: State::Passed,
                at: chrono::Utc::now(),
                block: None,
                hook: bound(ident, age),
            };
            pool_pass::put(BSC_ID, x, &e.pool.reference, fact);
        };
        probe(Duration::ZERO);
        assert!(open(&p, &e), "проба открыла пул исполнителю");
        s.moved("проба исполнителя пройдена");
        probe(HOUR * 3);
        assert!(!open(&p, &e));
        s.moved("срок пробы вышел");
        hook_code::suspect(BSC_ID, hook, (1, 0));
        s.moved("событие обновления крючка");
        assert_eq!(hook_code::note(BSC_ID, ident), News::Changed(ident));
        s.moved("код крючка перечитан");
    }
}

#[tokio::test]
async fn native_router_gate_changes_the_stamp() {
    let ctx = route_common::ctx().await;
    let put = async |name: &str, scope, v: Value| {
        ctx.settings
            .set(name, scope, Some(v), "тест")
            .await
            .unwrap()
    };
    put("dex.chain", venue(), json!("ethereum")).await;
    put("dex.evm_chain_id", venue(), json!(1)).await;
    put("dex.native_wrapped", venue(), json!(WETH)).await;
    let p = Parts::new(ctx.clone());
    let n = Node::start().await;
    n.chain(1);
    n.attach(&p.ctx).await;
    // У сети с профилем (Ethereum) адрес узла — только свой, общий не берётся (evm_profiles::local_only).
    set(&p, "bsc.node_http_url", venue(), json!(n.url)).await;
    let code = std::fs::read_to_string(
        "tests/data/v4native_codes_2026-12-23/ethereum/ur_uniswap_2_1_2.runtime.hex",
    )
    .unwrap();
    n.code(
        ROUTER.parse().unwrap(),
        code.trim().parse::<Bytes>().unwrap(),
    );
    for (k, v) in [
        ("dex.kind", json!("uniswap_v4")),
        ("dex.universal_router", json!(ROUTER)),
        ("dex.permit2", json!(PERMIT2)),
        (SWITCH, json!(true)),
    ] {
        set(&p, k, Scope::Dex(DEX.into()), v).await;
    }
    p.tokens.set(&[Asset {
        chain: None,
        ticker: "USDT".into(),
        contract: Some(USDT),
    }]);
    p.tokens.remember_decimals(USDT, 18);
    let recorded = route_common::parts().await;
    let native = |r: &Pool| Some(pool_entry(&recorded, &r.row)).filter(is_native);
    let e = pools("ethereum")
        .iter()
        .find_map(native)
        .expect("нативный пул записи Ethereum");
    assert_eq!((e.coin, e.usdt), (WBNB, USDT));
    p.registry.put(e.clone());
    let mut s = Steps::new(&p, e.coin);
    assert!(
        !v4_native_gate::allows(&p.ctx, &e, Gate::Ur),
        "код роутера ещё не прочитан"
    );
    assert!(!v4_native_ur::warm(&p.ctx, DEX).await, "узел ответил");
    assert!(
        v4_native_gate::allows(&p.ctx, &e, Gate::Ur),
        "код совпал с записью"
    );
    s.moved("ворота Universal Router открылись");
}
