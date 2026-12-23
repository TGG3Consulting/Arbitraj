//! Котировка и подписываемый ордер Tristero.
//! Котировка — ответ POST /v2/quotes (docs.tristero.com «Get a spot swap quote»): order_data {parameters {src_asset,
//! dst_asset, src_quantity, dst_quantity, min_quantity, dark_salt}, deadline, router_address, filler_wallet_address,
//! order_type, custom_data}, order_id. Ордер — Permit2 PermitWitnessTransferFrom со свидетелем SignedOrder; типы, домен
//! (name «Permit2», chainId, verifyingContract) и поля свидетеля — дословно SDK tristero 0.4.2 permit2.py
//! prepare_data_for_signature: sender = target = кошелёк, permitted = (вход, сумма входа), spender = router_address.
//! Тело публикации (docs «Submit an order»; SDK client.py: fill_order(signature, domain, message) — model_dump
//! by_alias) — message().
//! Кто вызывает: market.rs, execute.rs, recovery.rs (через ledger.rs), wire_tests.rs.
//! От чего зависит: alloy sol-types (EIP-712). Настройки: нет.
use alloy::sol_types::{SolStruct, eip712_domain};
use alloy_primitives::{Address, B256, Bytes, U256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

alloy::sol! {
    struct TokenPermissions { address token; uint256 amount; }
    struct OrderParameters { address srcAsset; address dstAsset; uint256 srcQuantity; uint256 dstQuantity; uint256 minQuantity; uint128 darkSalt; }
    struct SignedOrder { address sender; OrderParameters parameters; uint256 deadline; address target; address filler; string orderType; bytes[] customData; }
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
    pub custom_data: Vec<Bytes>,
}

/// Что делает: разбор ответа /v2/quotes. Принимает: JSON. Возвращает: None — нет поля или поле не того вида.
pub fn parse(raw: &Value) -> Option<Quote> {
    let o = &raw["order_data"];
    let p = &o["parameters"];
    let addr = |v: &Value| v.as_str()?.parse::<Address>().ok();
    let num = |v: &Value| v.as_str()?.parse::<U256>().ok();
    let custom = o["custom_data"].as_array().map_or(Some(vec![]), |xs| xs.iter().map(|x| x.as_str()?.parse::<Bytes>().ok()).collect())?;
    Some(Quote {
        order_id: raw["order_id"].as_str().filter(|s| !s.is_empty() && s.len() <= 128)?.to_owned(),
        src: addr(&p["src_asset"])?,
        dst: addr(&p["dst_asset"])?,
        src_quantity: num(&p["src_quantity"])?,
        dst_quantity: num(&p["dst_quantity"])?,
        min_quantity: num(&p["min_quantity"])?,
        dark_salt: p["dark_salt"].as_str()?.parse().ok()?,
        deadline: o["deadline"].as_u64()?,
        router: addr(&o["router_address"])?,
        filler: addr(&o["filler_wallet_address"])?,
        order_type: o["order_type"].as_str().filter(|s| !s.is_empty() && s.len() <= 64)?.to_owned(),
        custom_data: custom,
    })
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
                customData: q.custom_data.clone(),
            },
        }
    }
    /// Что делает: хеш EIP-712 к подписи (Permit2: 0x1901 ‖ разделитель домена ‖ хеш структуры).
    pub fn digest(&self) -> B256 {
        let domain = eip712_domain! {name: "Permit2", chain_id: self.chain, verifying_contract: self.permit2,};
        self.permit().eip712_signing_hash(&domain)
    }
    /// Что делает: тело POST /v2/orders. Принимает: подпись (0x, 65 байт). Возвращает: JSON как у SDK (camelCase,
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
                    "filler": q.filler, "orderType": q.order_type, "customData": q.custom_data}}})
    }
}
