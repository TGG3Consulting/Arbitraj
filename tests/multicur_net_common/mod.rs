//! Файл: tests/multicur_net_common/mod.rs
//! Что делает: стенд сети денег сделки (решение 770, П0.4): ядро и справочники сетей BingX и MEXC — записанные ответы 2026-11-21
//! (tests/t533_common); биржи-подмены записывают, в какую сеть бот просит вывод и по какой сети ищет прежний. Ответы подмен
//! составлены по контракту шлюза: вывод отклонён, прежний вывод найден и зачислен.
//! Кто вызывает: tests/multicur_net_770.rs, multicur_refuse_770.rs, multicur_return_770.rs. От чего зависит: arb::core, arb::gateway, tests/t533_common.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use arb::core::Core;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::pending::PendingRef;
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::mpsc;

use crate::t533_common::{core, feed, set, v};

/// Хеш прежнего вывода.
pub const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
pub const SUM: i64 = 1000;
/// ID выводов, которые бот просил у стенда, — всех тестов файла: искать по своей сделке.
pub static RELAYS: Mutex<Vec<String>> = Mutex::new(vec![]);

/// Что просил бот: (что, площадка, сеть у площадки, сеть монеты).
pub type Asked = Arc<Mutex<Vec<(&'static str, String, String, Option<String>)>>>;

#[derive(Clone)]
pub struct Till {
    id: &'static str,
    cash: &'static str,
    asked: Asked,
}

/// Тело теста в потоке с большим стеком: закрытие сделки в отладочной сборке в обычный не помещается. Дольше 60 с — ошибка.
pub fn big<F: Future<Output = ()> + Send + 'static>(body: F) {
    let run = move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(60), body).await }).expect("тест не закончился");
    };
    std::thread::Builder::new().stack_size(16 << 20).spawn(run).unwrap().join().unwrap();
}

/// Бот одной сети: её id, валюта, валюта бирж, имена сети у BingX и MEXC.
#[derive(Clone, Copy)]
pub struct Bot {
    pub net: &'static str,
    pub cash: &'static str,
    pub quote: &'static str,
    pub names: [&'static str; 2],
}

pub const ETHEREUM: Bot = Bot { net: "ethereum", cash: "USDT", quote: "USDT", names: ["ERC20", "ETH"] };
pub const BASE: Bot = Bot { net: "base", cash: "USDC", quote: "USDC", names: ["BASE", "BASE"] };
/// Биржи только в USDT: валюту сети Base (USDC) не дают.
pub const BASE_USDT: Bot = Bot { quote: "USDT", ..BASE };

impl Bot {
    pub fn chain(&self) -> ChainId {
        ChainId(self.net.into())
    }

    /// Ядро бота: на старой базе — ещё и сеть по умолчанию (BSC) с валютой бирж; адреса валюты — из справочников обеих бирж.
    pub async fn core(&self, name: &str, new_base: bool) -> (Core, Asked) {
        let own = format!("venue.{}_network", self.net);
        let dex = format!("{}_dex", self.net);
        let mut nets = vec![(own.as_str(), self.names)];
        let mut dexes = vec![(dex.as_str(), self.net, self.cash)];
        if !new_base {
            nets.push(("venue.bsc_network", ["BEP20", "BSC"]));
            dexes.push(("bsc_dex", "bsc", self.quote));
        }
        let core = core(name, new_base, self.quote, &nets, &dexes).await;
        if !new_base {
            set(&core, "dex.default_chain", Scope::Global, json!("bsc")).await;
            feed(&core, self.quote, None);
        }
        if self.quote == self.cash {
            feed(&core, self.cash, Some(&self.chain()));
        }
        let asked = Asked::default();
        for id in ["bingx", "mexc"] {
            let sc = Scope::Venue(id.into());
            set(&core, "venue.cex_cex", sc.clone(), json!(true)).await;
            set(&core, "venue.status_poll_ms", sc, json!(100)).await;
            core.inner.deps.gw.register(Arc::new(Till { id, cash: self.quote, asked: asked.clone() })).await;
        }
        (core, asked)
    }
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Till {
    fn note(&self, what: &'static str, net: &str, a: &Asset) {
        let row = (what, self.id.to_string(), net.to_string(), a.chain.as_ref().map(|c| c.0.clone()));
        self.asked.lock().unwrap().push(row);
    }

    fn moved(&self, asset: Asset, network: String, status: TransferStatus) -> Transfer {
        Transfer {
            venue: self.id(),
            asset,
            network,
            amount: Decimal::from(SUM),
            status,
            venue_ref: "w1".into(),
            tx_hash: Some(HASH.into()),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Till {
    fn id(&self) -> VenueId { v(self.id) }
    fn kind(&self) -> VenueKind { VenueKind::Cex }
    fn finds_withdrawal_by_transfer(&self) -> bool { true }
    async fn withdraw(&self, r: WithdrawRequest) -> GatewayResult<Transfer> {
        self.note("вывод", &r.network, &r.asset);
        RELAYS.lock().unwrap().push(r.deal_id.clone());
        Err(GatewayError::new(ErrorCode::WithdrawRejected, Some(self.id()), "составлено: вывод отклонён"))
    }
    async fn resolve_withdraw(&self, r: WithdrawRequest, _: &PendingRef) -> GatewayResult<Option<Transfer>> {
        self.note("поиск", &r.network, &r.asset);
        Ok(Some(self.moved(r.asset, r.network, TransferStatus::Pending)))
    }
    async fn withdrawal_status_for(&self, t: &Transfer) -> GatewayResult<Transfer> {
        Ok(self.moved(t.asset.clone(), t.network.clone(), TransferStatus::Credited))
    }
    async fn deposit_status(&self, a: &Asset, _: &str) -> GatewayResult<Transfer> {
        Ok(self.moved(a.clone(), String::new(), TransferStatus::Credited))
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        Ok("0x1111111111111111111111111111111111111111".into())
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let row = |asset: &str| Balance { venue: self.id(), asset: asset.into(), free: Decimal::from(1_000_000_000), locked: Decimal::ZERO };
        Ok(vec![row(self.cash), row("SKATE")])
    }
    async fn quote(&self, _: &Pair, _: Side, _: Decimal) -> GatewayResult<Quote> { unused() }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<Pair>, _: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}
