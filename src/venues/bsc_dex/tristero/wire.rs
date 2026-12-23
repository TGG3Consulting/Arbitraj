//! Котировка и подписываемый ордер Tristero V3.
//! Котировка — ответ POST …/v3/quotes/: order_id, src_token / dst_token {chain_id, address}, order_data {parameters
//! {src_asset, dst_asset, src_quantity, dst_quantity, min_quantity, dark_salt}, deadline, router_address,
//! filler_wallet_address, order_type, custom_data}. Ордер — Permit2 PermitWitnessTransferFrom со свидетелем SignedOrder:
//! sender = target = кошелёк, permitted = (вход, сумма входа), spender = router_address.
//! Официальные источники: SDK npm tristero 3.0.0-beta.4 (dist/permit2.js prepareDataForSignature, dist/v3/raw.js) и
//! исходник роутера (TristeroLib.sol WITNESS_TYPE_STRING, Sourcify exact_match — tests/data/arbitrum_tristero_*/router.json):
//! customData — bytes (в V2 и SDK PyPI 0.4.2 было bytes[] — такую подпись роутер V3 не примет).
//! Непустой custom_data не подписывается: его смысл записью не подтверждён.
//! Кто вызывает: market.rs, execute.rs, recovery.rs (через ledger.rs), fills_tests.rs.
//! От чего зависит: alloy sol-types (EIP-712). Настройки: нет.
use alloy::sol_types::{SolStruct, eip712_domain};
use alloy_primitives::{Address, B256, Bytes, U256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

alloy::sol! {
    struct TokenPermissions { address token; uint256 amount; }
    struct OrderParameters { address srcAsset; address dstAsset; uint256 srcQuantity; uint256 dstQuantity; uint256 minQuantity; uint128 darkSalt; }
    struct SignedOrder { address sender; OrderParameters parameters; uint256 deadline; address target; address filler; string orderType; bytes customData; }
    struct PermitWitnessTransferFrom { TokenPermissions permitted; address spender; uint256 nonce; uint256 deadline; SignedOrder witness; }
}

/// Котировка в нужных ордеру полях (сериализуется в запись денежного шага).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub order_id: String,
    pub src: Address,
    pub dst: Address,
    pub src_quantity: U256,
    pub dst_quantity: U256,
    pub min_quantity: U256,
    pub dark_salt: u128,
    pub deadline: u64,
    pub router: Address,
    pub filler: Address,
    pub order_type: String,
}

/// Что делает: пуст ли custom_data. V3 отдаёт строку 0x…, старый вид — список строк (SDK coerceCustomDataHex).
fn plain(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty() || s == "0x",
        Value::Array(xs) => xs.iter().all(plain),
        _ => false,
    }
}

/// Что делает: разбор ответа /quotes. Принимает: JSON, сеть площадки, кошелёк. Ошибки: причина отказа — нет поля, другая
/// сеть или токен, чужой отправитель или получатель, непустой custom_data.
pub fn parse(raw: &Value, chain: u64, who: Address) -> Result<Quote, String> {
    let o = &raw["order_data"];
    let p = &o["parameters"];
    let addr = |v: &Value| v.as_str().and_then(|s| s.parse::<Address>().ok());
    let text = |v: &Value| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string()));
    let num = |v: &Value| text(v)?.parse::<U256>().ok();
    let int = |v: &Value| text(v)?.parse::<u64>().ok();
    let fields = || {
        Some(Quote {
            order_id: raw["order_id"].as_str().filter(|s| !s.is_empty() && s.len() <= 128)?.to_owned(),
            src: addr(&p["src_asset"])?,
            dst: addr(&p["dst_asset"])?,
            src_quantity: num(&p["src_quantity"])?,
            dst_quantity: num(&p["dst_quantity"])?,
            min_quantity: num(&p["min_quantity"])?,
            dark_salt: text(&p["dark_salt"])?.parse().ok()?,
            deadline: int(&o["deadline"])?,
            router: addr(&o["router_address"])?,
            filler: addr(&o["filler_wallet_address"])?,
            order_type: o["order_type"].as_str().filter(|s| !s.is_empty() && s.len() <= 64)?.to_owned(),
        })
    };
    let q = fields().ok_or("ответ /quotes без нужных полей")?;
    for (side, asset) in [("src_token", q.src), ("dst_token", q.dst)] {
        if int(&raw[side]["chain_id"]) != Some(chain) || addr(&raw[side]["address"]) != Some(asset) {
            return Err(format!("{side}: в ответе другая сеть или токен (нужна сеть {chain})"));
        }
    }
    let ours = |v: &Value| v.is_null() || addr(v) == Some(who);
    if !ours(&o["sender_wallet_address"]) || !ours(&o["target_wallet_address"]) {
        return Err("отправитель или получатель в ответе — не наш кошелёк".into());
    }
    if !plain(&o["custom_data"]) {
        return Err("custom_data не пуст — до записи R5 такой ордер не подписывается".into());
    }
    Ok(q)
}

/// Ордер к подписи: котировка + кошелёк, сумма входа, nonce Permit2, сеть и адрес Permit2.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub q: Quote,
    pub owner: Address,
    pub amount: U256,
    pub nonce: U256,
    pub chain: u64,
    pub permit2: Address,
}
impl Order {
    fn permit(&self) -> PermitWitnessTransferFrom {
        let q = &self.q;
        PermitWitnessTransferFrom {
            permitted: TokenPermissions { token: q.src, amount: self.amount },
            spender: q.router,
            nonce: self.nonce,
            deadline: U256::from(q.deadline),
            witness: SignedOrder {
                sender: self.owner,
                parameters: OrderParameters {
                    srcAsset: q.src, dstAsset: q.dst, srcQuantity: self.amount, dstQuantity: q.dst_quantity,
                    minQuantity: q.min_quantity, darkSalt: q.dark_salt,
                },
                deadline: U256::from(q.deadline),
                target: self.owner,
                filler: q.filler,
                orderType: q.order_type.clone(),
                customData: Bytes::new(),
            },
        }
    }
    /// Что делает: хеш EIP-712 к подписи (Permit2: 0x1901 ‖ разделитель домена ‖ хеш структуры).
    pub fn digest(&self) -> B256 {
        let domain = eip712_domain! {name: "Permit2", chain_id: self.chain, verifying_contract: self.permit2,};
        self.permit().eip712_signing_hash(&domain)
    }
    /// Что делает: тело POST …/v3/orders/. Принимает: подпись (0x, 65 байт). Возвращает: JSON как у SDK (camelCase,
    /// числа строками, chainId — числом).
    pub fn body(&self, signature: &str) -> Value {
        let q = &self.q;
        let s = |v: U256| v.to_string();
        json!({"signature": signature,
            "domain": {"name": "Permit2", "chainId": self.chain, "verifyingContract": self.permit2},
            "message": {"permitted": {"token": q.src, "amount": s(self.amount)}, "spender": q.router,
                "nonce": s(self.nonce), "deadline": q.deadline.to_string(),
                "witness": {"sender": self.owner, "parameters": {"srcAsset": q.src, "dstAsset": q.dst,
                    "srcQuantity": s(self.amount), "dstQuantity": s(q.dst_quantity), "minQuantity": s(q.min_quantity),
                    "darkSalt": q.dark_salt.to_string()}, "deadline": q.deadline.to_string(), "target": self.owner,
                    "filler": q.filler, "orderType": q.order_type, "customData": "0x"}}})
    }
}
