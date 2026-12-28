//! Файл: tests/credit_race_common/replay_venue.rs
//! Что делает: контракт шлюза для Replay (mod.rs): статус вывода — записанный ответ по сигналу gate с признаками
//! очереди (Queued до ответа, Started в момент ответа — время HTTP в записи 11.12 не отделено от очереди); остальное
//! контракта в тестах решения 575 не вызывается.
//! Кто вызывает: tests/core_credit_race.rs (через mod.rs).
use super::*;
use tokio::sync::mpsc;

/// Биржа-отправитель на записанном ответе истории (см. шапку).
pub struct Replay {
    pub rec: Value,
    pub gate: Notify,
    /// Сколько ответов выдано (= запросов, ушедших к площадке).
    pub sent: AtomicUsize,
}

impl Replay {
    /// Статус записи по таблице Withdraw History Binance (0/2/4 — в работе, 6 — отправлен, 3 — отклонён), та же
    /// таблица, что venues/binance/transfers.rs withdrawal_status.
    fn status(&self) -> GatewayResult<Transfer> {
        let status = match self.rec["status"].as_i64().unwrap() {
            0 | 2 | 4 => TransferStatus::Pending,
            6 => TransferStatus::Sent,
            3 => {
                return Err(GatewayError::new(
                    ErrorCode::WithdrawRejected,
                    Some(venue("binance")),
                    "status 3",
                ));
            }
            other => panic!("статус {other} не описан"),
        };
        Ok(created_with(&self.rec, status))
    }
}

/// Перевод формата ядра из записи истории.
pub fn created_with(rec: &Value, status: TransferStatus) -> Transfer {
    Transfer {
        venue: venue("binance"),
        asset: Asset {
            chain: None,
            ticker: rec["coin"].as_str().unwrap().into(),
            contract: None,
        },
        network: rec["network"].as_str().unwrap().into(),
        amount: rec["amount"].as_str().unwrap().parse().unwrap(),
        status,
        venue_ref: rec["id"].as_str().unwrap().into(),
        tx_hash: rec["txId"].as_str().map(str::to_string),
        fee: None,
        updated_at: Utc::now(),
    }
}

#[async_trait::async_trait]
impl Venue for Replay {
    fn id(&self) -> VenueId {
        venue("binance")
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        request_start::queued();
        self.gate.notified().await;
        request_start::started();
        self.sent.fetch_add(1, Ordering::SeqCst);
        self.status()
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> {
        unreachable!()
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
        _: Vec<arb::core::types::Pair>,
        _loaded: Vec<String>,
        _: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        unreachable!()
    }
    async fn quote(&self, _: &arb::core::types::Pair, _: Side, _: Decimal) -> GatewayResult<Quote> {
        unreachable!()
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        unreachable!()
    }
    /// Как получатель bsc_dex: записанная квитанция 11.12 по хешу; «зачислено» — только успешная транзакция с Transfer
    /// токена монеты на адрес вывода из записанного ответа (rec.address). Иначе — BadResponse, как у адаптера.
    async fn deposit_status(&self, asset: &Asset, tx: &str) -> GatewayResult<Transfer> {
        let wallet = self.rec["address"].as_str().unwrap().to_lowercase();
        let token = asset.contract.map(|c| c.to_string().to_lowercase());
        let r = lines("bsc_dex_receipts.jsonl")
            .into_iter()
            .find(|r| r["hash"] == tx);
        let log = r.as_ref().filter(|r| r["status"] == "0x1").and_then(|r| {
            r["transfer_logs"]
                .as_array()?
                .iter()
                .find(|l| {
                    l["to"].as_str() == Some(wallet.as_str())
                        && l["token"].as_str().map(str::to_lowercase) == token
                })
                .cloned()
        });
        let Some(log) = log else {
            return Err(GatewayError::new(
                ErrorCode::BadResponse,
                Some(venue("bsc_dex")),
                "нет перевода на кошелёк",
            ));
        };
        let units = u128::from_str_radix(
            log["value_hex"].as_str().unwrap().trim_start_matches("0x"),
            16,
        )
        .unwrap();
        Ok(Transfer {
            venue: venue("bsc_dex"),
            asset: asset.clone(),
            network: "BSC".into(),
            amount: Decimal::from_i128_with_scale(units as i128, 18),
            status: TransferStatus::Credited,
            venue_ref: tx.into(),
            tx_hash: Some(tx.into()),
            fee: None,
            updated_at: Utc::now(),
        })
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
