//! Подпись и разбор ответа Tristero V3 — на записанных исполнениях чужих ордеров роутером 0x3341…b3A1 в Arbitrum
//! (tests/data/arbitrum_tristero_2026-12-23/fills.json, tools/arbitrum_record/tristero_fills.py). Записанная подпись
//! должна вернуть кошелёк ордера от НАШЕГО digest — так проверяются типы EIP-712, домен и spender. Моков нет.
use super::wire::{Order, Quote, parse};
use alloy::{rpc::types::Log, sol_types::SolCall};
use alloy_primitives::{Address, B256, Bytes, Signature, U256};
use serde_json::{Value, json};
use std::collections::BTreeMap;

alloy::sol! {
    struct Params { address srcAsset; address dstAsset; uint256 srcQuantity; uint256 dstQuantity; uint256 minQuantity; uint128 darkSalt; }
    struct Signed { address sender; Params parameters; uint256 deadline; address target; address filler; string orderType; bytes customData; }
    struct Payload { uint256 nonce; bytes signature; }
    struct Call3 { address target; bool allowFailure; uint256 value; bytes callData; }
    struct Multi { address multicallTarget; Call3[] calls; address refundTo; address nftRecipient; }
    struct Permitted { address token; uint256 amount; }
    struct Permit { Permitted permitted; uint256 nonce; uint256 deadline; }
    struct Vault { address vault; Permit permit; bytes signature; }
    function send(Signed order, Payload payload, Multi arb, uint256 minOut, Vault v) external;
}

/// Записанное исполнение: ордер в наших типах, подпись владельца, квитанция, слово nonceBitmap по блокам.
pub(super) struct Fill {
    pub(super) hash: B256,
    pub(super) block: u64,
    pub(super) order: Order,
    pub(super) custom: Bytes,
    pub(super) signature: Bytes,
    pub(super) input: Bytes,
    /// (от, кому) транзакции исполнения.
    pub(super) call: (Address, Option<Address>),
    pub(super) logs: Vec<Log>,
    pub(super) bitmaps: BTreeMap<u64, U256>,
}

pub(super) fn json_file(name: &str) -> Value {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/arbitrum_tristero_2026-12-23");
    serde_json::from_str(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap()
}

/// Все записанные исполнения. По порядку: два USDT → USDC одного кошелька и филлера; USDC → ETH (TAKER) и USDC → ETH
/// другой сети (CROSS) второго кошелька на одну сумму; LINK → USDC первого кошелька.
pub(super) fn fills() -> Vec<Fill> {
    let d = json_file("fills.json");
    let router: Address = d["router"].as_str().unwrap().parse().unwrap();
    let permit2: Address = d["permit2"].as_str().unwrap().parse().unwrap();
    let one = |f: &Value| {
        let input: Bytes = f["tx"]["input"].as_str().unwrap().parse().unwrap();
        let c = sendCall::abi_decode(&input).unwrap();
        let (o, payload) = (c.order, c.payload);
        let p = &o.parameters;
        let q = Quote {
            order_id: f["hash"].as_str().unwrap().into(), src: p.srcAsset, dst: p.dstAsset, src_quantity: p.srcQuantity,
            dst_quantity: p.dstQuantity, min_quantity: p.minQuantity, dark_salt: p.darkSalt, deadline: o.deadline.to(),
            router, filler: o.filler, order_type: o.orderType,
        };
        Fill {
            hash: f["hash"].as_str().unwrap().parse().unwrap(),
            block: f["block"].as_u64().unwrap(),
            order: Order { q, owner: o.sender, amount: p.srcQuantity, nonce: payload.nonce, chain: 42161, permit2 },
            custom: o.customData,
            signature: payload.signature,
            input,
            call: (f["tx"]["from"].as_str().unwrap().parse().unwrap(), f["tx"]["to"].as_str().map(|s| s.parse().unwrap())),
            logs: serde_json::from_value(f["receipt"]["logs"].clone()).unwrap(),
            bitmaps: f["bitmaps"].as_object().unwrap().iter()
                .map(|(b, w)| (b.parse().unwrap(), w.as_str().unwrap().parse().unwrap())).collect(),
        }
    };
    d["fills"].as_array().unwrap().iter().map(one).collect()
}

/// Ответ /quotes/ в полях SDK V3 (raw.js, permit2.js) со значениями записанного ордера.
fn reply(f: &Fill, custom: Value) -> Value {
    let q = &f.order.q;
    let token = |a: Address| json!({"chain_id": "42161", "address": a});
    json!({"order_id": q.order_id, "src_token": token(q.src), "dst_token": token(q.dst), "order_data": {
        "parameters": {"src_asset": q.src, "dst_asset": q.dst, "src_quantity": q.src_quantity.to_string(),
            "dst_quantity": q.dst_quantity.to_string(), "min_quantity": q.min_quantity.to_string(),
            "dark_salt": q.dark_salt.to_string()},
        "deadline": q.deadline, "router_address": q.router, "filler_wallet_address": q.filler,
        "order_type": q.order_type, "custom_data": custom}})
}

#[test]
fn recorded_signatures_recover_the_order_owner_from_our_digest() {
    let taker: Vec<Fill> = fills().into_iter().filter(|f| f.order.q.order_type == "TAKER").collect();
    assert_eq!(taker.len(), 4);
    for f in &taker {
        assert!(f.custom.is_empty());
        let sig = Signature::try_from(&f.signature[..]).unwrap();
        assert_eq!(sig.recover_address_from_prehash(&f.order.digest()).unwrap(), f.order.owner, "{}", f.hash);
    }
}

#[test]
fn quote_is_taken_only_for_our_chain_wallet_and_empty_custom_data() {
    let all = fills();
    let f = &all[0];
    let (who, good) = (f.order.owner, reply(f, json!("0x")));
    assert_eq!(parse(&good, 42161, who).unwrap(), f.order.q);
    assert!(parse(&reply(f, json!([])), 42161, who).is_ok());
    assert!(parse(&good, 8453, who).unwrap_err().contains("другая сеть"));
    let mut other = good.clone();
    other["dst_token"]["chain_id"] = json!(8453);
    assert!(parse(&other, 42161, who).unwrap_err().starts_with("dst_token"));
    let mut foreign = good.clone();
    foreign["order_data"]["target_wallet_address"] = json!(f.order.q.filler);
    assert!(parse(&foreign, 42161, who).is_err());
    // customData записанного CROSS-ордера: 160 байт, смысл — другая сеть.
    let cross = all.iter().find(|f| f.order.q.order_type == "CROSS").unwrap();
    for custom in [json!(cross.custom), json!([cross.custom])] {
        assert!(parse(&reply(f, custom), 42161, who).unwrap_err().starts_with("custom_data"));
    }
    let body = f.order.body(&f.signature.to_string());
    assert_eq!(body["message"]["witness"]["customData"], "0x");
    assert_eq!(body["message"]["nonce"], f.order.nonce.to_string());
}

#[test]
#[ignore = "нет записи: живой ответ …/v3/quotes/ (R5, tools/arbitrum_record/tristero_quote.py)"]
fn recorded_live_reply_is_parsed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let dir = std::fs::read_dir(root).unwrap().filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("arbitrum_tristero_api_")))
        .max().expect("нет записи arbitrum_tristero_api_*");
    let d: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("quote.json")).unwrap()).unwrap();
    let who: Address = d["request"]["src_wallet_address"].as_str().unwrap().parse().unwrap();
    let q = parse(&d["response"], 42161, who).unwrap();
    assert_eq!(q.src_quantity.to_string(), d["request"]["src_token_quantity"].as_str().unwrap());
    assert_eq!(q.order_type, "TAKER");
}
