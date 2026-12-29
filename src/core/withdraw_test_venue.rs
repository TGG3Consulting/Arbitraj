//! Файл: core/withdraw_test_venue.rs
//! Что делает: синтетическая биржа-отправитель вывода для теста 7 решения 575 (бывш. 516 release-1216;
//! transfer_chain_hash_tests.rs): статус вывода — «отклонён после принятия» без хеша (как Rejected Binance status 3).
//! Перенос в линию 1218: в release-1216 это был settlement_steps_test_venue.rs (тесты круга, удалены a4ab9a8c3 — решение
//! 529 линии decisions-1203); оставлена только часть, которую читает тест 7 (статус вывода). Тестовая обвязка того же
//! вида, что cash_order_test_venue.rs; код бота не затрагивает. Тест — механизм на синтетической бирже: проверено только
//! тестами, теоретически (docs/TASKS.md 575-т7).
//! Кто вызывает: transfer_chain_hash_tests.rs (тест 7).
//! От чего зависит: gateway/contract.rs (Venue), core/types.
use crate::{
    core::types::*,
    gateway::{contract::*, errors::*, events::MarketEvent},
};
use rust_decimal::Decimal;
use tokio::sync::mpsc;

/// Биржа-отправитель: вывод принят раньше, статус — отклонён (деньги вернулись), хеша нет.
pub(crate) struct Sender {
    pub venue: VenueId,
}

impl Sender {
    pub fn new(venue: &str) -> Self {
        Self {
            venue: VenueId(venue.into()),
        }
    }

    fn transfer(&self, req: &WithdrawRequest, id: &str, status: TransferStatus) -> Transfer {
        Transfer {
            venue: self.venue.clone(),
            asset: req.asset.clone(),
            network: req.network.clone(),
            amount: req.amount,
            status,
            venue_ref: id.into(),
            tx_hash: (status == TransferStatus::Sent).then(|| "0xab".repeat(32)),
            fee: None,
            updated_at: chrono::Utc::now(),
        }
    }
}

#[async_trait::async_trait]
impl Venue for Sender {
    fn id(&self) -> VenueId {
        self.venue.clone()
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> {
        unreachable!()
    }
    async fn withdrawal_status(&self, id: &str) -> GatewayResult<Transfer> {
        let req = WithdrawRequest {
            venue: self.venue.clone(),
            asset: Asset {
                chain: None,
                ticker: "X".into(),
                contract: None,
            },
            network: String::new(),
            address: String::new(),
            amount: Decimal::ONE,
            deal_id: String::new(),
        };
        Ok(self.transfer(&req, id, TransferStatus::Rejected))
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        unreachable!()
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> {
        unreachable!()
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        unreachable!()
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        unreachable!()
    }
    async fn subscribe_market(
        &self,
        _: Vec<crate::core::types::Pair>,
        _loaded: Vec<String>,
        _: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        unreachable!()
    }
    async fn quote(&self, _: &crate::core::types::Pair, _: Side, _: Decimal) -> GatewayResult<Quote> {
        unreachable!()
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        unreachable!()
    }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> {
        unreachable!()
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        unreachable!()
    }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> {
        unreachable!()
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        unreachable!()
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        unreachable!()
    }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> {
        unreachable!()
    }
}
