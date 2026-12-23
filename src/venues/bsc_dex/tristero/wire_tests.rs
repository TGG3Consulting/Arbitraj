//! Решение 585 ч. 4 (группа 4, суд 23.12): хеш подписи ордера Tristero (wire.rs Order::digest) = хеш официального SDK
//! tristero 0.4.2 (permit2.py + eth_account encode_typed_data) на записанных векторах
//! tests/data/tristero_eip712_vectors.json (tools/tristero/eip712_vectors.py); файл сверяется с его SHA-256; разбор
//! котировки (wire.rs parse) — на примере ответа из docs.tristero.com «Get a spot swap quote» с подставленными
//! значениями вектора. Моков нет.
use super::wire::{Order, Quote, parse};
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

fn vectors() -> Vec<Value> {
    let text = std::fs::read_to_string(root().join("tristero_eip712_vectors.json")).expect("векторы");
    let want = std::fs::read_to_string(root().join("tristero_eip712_vectors.json.sha256")).expect("sha256");
    let got = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(want.split_whitespace().next(), Some(got.as_str()), "файл векторов изменён");
    let v: Value = serde_json::from_str(&text).expect("JSON");
    v["vectors"].as_array().expect("vectors").clone()
}

fn order(v: &Value) -> Order {
    let a = |k: &str| v[k].as_str().and_then(|s| s.parse::<Address>().ok()).expect(k);
    let n = |k: &str| v[k].as_str().and_then(|s| s.parse::<U256>().ok()).expect(k);
    let q = Quote {
        order_id: "id".into(), src: a("src"), dst: a("dst"), src_quantity: n("src_qty"), dst_quantity: n("dst_qty"),
        min_quantity: n("min_qty"), dark_salt: v["dark_salt"].as_str().and_then(|s| s.parse().ok()).expect("salt"),
        deadline: v["deadline"].as_str().and_then(|s| s.parse().ok()).expect("deadline"), router: a("spender"),
        filler: a("filler"), order_type: v["order_type"].as_str().expect("type").into(),
        custom_data: v["custom_data"].as_array().expect("custom").iter().map(|x| x.as_str().and_then(|s| s.parse::<Bytes>().ok()).expect("bytes")).collect(),
    };
    Order { q, owner: a("owner"), amount: n("src_qty"), nonce: n("nonce"), chain: v["chain_id"].as_str().and_then(|s| s.parse().ok()).expect("chain"), permit2: a("permit2") }
}

#[test]
fn digest_equals_official_sdk_vectors() {
    let vs = vectors();
    assert!(vs.len() >= 2);
    for v in &vs {
        let want: B256 = v["digest"].as_str().and_then(|s| s.parse().ok()).expect("digest");
        assert_eq!(order(v).digest(), want, "вектор {}", v["order_type"]);
    }
}

#[test]
fn quote_parse_takes_documented_fields() {
    let v = &vectors()[1];
    let o = order(v);
    let raw = json!({"order_id": "abc", "router_address": v["spender"], "order_type": "FEATHER",
        "order_data": {"parameters": {"src_asset": v["src"], "dst_asset": v["dst"], "src_quantity": v["src_qty"],
            "dst_quantity": v["dst_qty"], "min_quantity": v["min_qty"], "dark_salt": v["dark_salt"]},
            "deadline": o.q.deadline, "router_address": v["spender"], "filler_wallet_address": v["filler"],
            "order_type": v["order_type"], "custom_data": v["custom_data"]}});
    let q = parse(&raw).expect("котировка");
    assert_eq!(Quote { order_id: "abc".into(), ..o.q.clone() }, q);
    let body = Order { q, ..o }.body("0x00");
    assert_eq!(body["domain"]["name"], "Permit2");
    assert_eq!(body["message"]["witness"]["parameters"]["darkSalt"], v["dark_salt"]);
}
