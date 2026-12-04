//! Файл: core/usdt_return_ward_tests.rs
//! Что делает: проверки одной попытки возврата выручки (usdt_return_attempt::attempt) после срочного фикса WARD
//! (e1987efc6, usdt_return_funding.rs) и удаления возврата через денежный круг (шаг 4, часть 1):
//! (a) сумма этой сделки уже переложена на KuCoin Funding (квитанция Ready в учёте) — попытка берёт cap, прежний расчёт
//!     «свободно − резерв → amount_for» не выполняется; повторная проверка снова даёт cap (квитанция не расходуется);
//! (b) квитанции нет — прежний путь: свободно на торговом счёте минус резерв других → amount_for; резерв других сделок
//!     не используется ни в (a), ни в (b);
//! (c) площадка с котируемой USDC: ветки круга нет — попытка отказывает в route_asset (settlement::direct_return), до
//!     чтения балансов и вывода.
//! ВНИМАНИЕ — ТЕСТ НА СТРУКТУРЕ: записанных ответов KuCoin по WARD (GET /api/v1/accounts до/после, POST
//! /api/v2/accounts/inner-transfer с orderId, отказ POST /api/v3/withdrawals 03–04.12) в tests/data нет. Суммы ниже
//! (10, 1, 0) — не рыночные числа, а условные величины для проверки ветвления; биржа — синтетическая (вид
//! settlement_to_trading_test_venue.rs), без HTTP. Адрес USDT (BSC) — из записанных данных
//! tests/data/native_calls_2026-10-24.json. Проверку «адаптер KuCoin не перекладывает второй раз» (funding_only() в
//! venues/kucoin/transfers.rs) без записанных ответов KuCoin сделать нельзя — здесь не проверяется.
//! Кто вызывает: cargo test.
//! От чего зависит: usdt_return_attempt.rs, usdt_return_funding.rs, usdt_hold.rs, persist.rs, test_core.rs.
use super::deal::Deal;
use super::types::{Asset, Direction, VenueId};
use super::usdt_hold::Held;
use crate::gateway::{contract::*, errors::*, events::MarketEvent};
use crate::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::mpsc;

/// Вид записи квитанции в core_state (usdt_return_funding.rs, KIND).
const KIND: &str = "kucoin_return_funding";
/// USDT в BSC — из записанных данных (tests/data/native_calls_2026-10-24.json).
const USDT_BSC: &str = "0x55d398326f99059fF775485246999027B3197955";

/// Синтетическая KuCoin: торговый счёт (balances) и Funding (account_balances, роль ToTrading); вывод запоминает сумму.
struct Ku {
    trade: Mutex<Decimal>,
    funding: Mutex<Decimal>,
    account_reads: AtomicUsize,
    balance_reads: AtomicUsize,
    withdrawn: Mutex<Vec<Decimal>>,
}

impl Ku {
    fn new(trade: i64, funding: i64) -> Arc<Self> {
        Arc::new(Self {
            trade: Mutex::new(trade.into()),
            funding: Mutex::new(funding.into()),
            account_reads: 0.into(),
            balance_reads: 0.into(),
            withdrawn: Mutex::new(vec![]),
        })
    }
    fn row(&self, free: Decimal) -> Balance {
        Balance {
            venue: self.id(),
            asset: "USDT".into(),
            free,
            locked: Decimal::ZERO,
        }
    }
    fn no() -> GatewayError {
        GatewayError::new(ErrorCode::NotConfigured, None, "тестовая биржа")
    }
}

#[async_trait::async_trait]
impl Venue for Ku {
    fn id(&self) -> VenueId {
        VenueId("kucoin".into())
    }
    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }
    fn account_role(&self, account: &str) -> AccountRole {
        match account {
            "trade" => AccountRole::Trading,
            "main" => AccountRole::ToTrading,
            _ => AccountRole::Other,
        }
    }
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        self.account_reads.fetch_add(1, Ordering::SeqCst);
        let acc = |name: &str, free: Decimal| AccountBalances {
            account: name.into(),
            balances: vec![self.row(free)],
            error: None,
            note: None,
        };
        Ok(vec![
            acc("trade", *self.trade.lock().unwrap()),
            acc("main", *self.funding.lock().unwrap()),
        ])
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.balance_reads.fetch_add(1, Ordering::SeqCst);
        Ok(vec![self.row(*self.trade.lock().unwrap())])
    }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> {
        Err(Self::no())
    }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Err(Self::no())
    }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        Err(Self::no())
    }
    async fn subscribe_market(
        &self,
        _: Vec<Asset>,
        _: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        Err(Self::no())
    }
    async fn quote(&self, _: &Asset, _: Side, _: Decimal) -> GatewayResult<Quote> {
        Err(Self::no())
    }
    async fn withdraw(&self, r: WithdrawRequest) -> GatewayResult<Transfer> {
        self.withdrawn.lock().unwrap().push(r.amount);
        Err(GatewayError::new(
            ErrorCode::WithdrawRejected,
            None,
            "тестовая биржа",
        ))
    }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> {
        Err(Self::no())
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> {
        Err(Self::no())
    }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> {
        Err(Self::no())
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> {
        Err(Self::no())
    }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> {
        Err(Self::no())
    }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        Err(Self::no())
    }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        Err(Self::no())
    }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> {
        Err(Self::no())
    }
}

fn ku() -> VenueId {
    VenueId("kucoin".into())
}
fn bingx() -> VenueId {
    VenueId("bingx".into())
}
fn usdt() -> Asset {
    Asset {
        chain: None,
        ticker: "USDT".into(),
        contract: Some(USDT_BSC.parse().unwrap()),
    }
}

/// Ядро на временной базе с синтетической KuCoin; котируемая монета: kucoin — quote, bingx — USDT.
async fn core(v: Arc<Ku>, quote: &str) -> super::Core {
    let dir = std::env::temp_dir().join(format!(
        "arb-ward-attempt-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let core = super::test_core::open(&dir).await;
    core.inner.deps.gw.register(v).await;
    let s = &core.inner.deps.settings;
    for (venue, q) in [("kucoin", quote), ("bingx", "USDT")] {
        s.set(
            "venue.quote_asset",
            Scope::Venue(venue.into()),
            Some(json!(q)),
            "тест",
        )
        .await
        .unwrap();
    }
    *core.inner.usdt.write().unwrap() = Ok(USDT_BSC.parse().unwrap());
    core
}

/// Закрытая сделка bingx → kucoin (выручка на KuCoin). Возвращает: ID.
async fn deal(core: &super::Core, id: &str) -> String {
    let dir = Direction {
        asset: Asset {
            chain: None,
            ticker: "WARD".into(),
            contract: None,
        },
        buy_on: bingx(),
        sell_on: ku(),
    };
    let mut d = Deal::new(id.into(), dir, json!(null), Decimal::ONE);
    d.at = ku();
    super::ledger::save(core, &d).await;
    id.into()
}

/// Квитанция «сумма переложена на Funding для этой сделки» (как её оставляет tracked после отказа вывода).
async fn stage(core: &super::Core, owner: &str, amount: i64) {
    let body = json!({"Ready": {"amount": amount.to_string(), "order_id": "structural"}});
    super::persist::save(&core.inner.deps.db, KIND, owner, &body)
        .await
        .unwrap();
}

fn reserve(amount: i64) -> Held {
    Held {
        amount: amount.into(),
        ..Held::default()
    }
}

#[tokio::test]
async fn staged_funding_selects_cap_and_keeps_other_reservations() {
    let v = Ku::new(0, 10);
    let core = core(v.clone(), "USDT").await;
    let id = deal(&core, "ward-staged").await;
    stage(&core, &id, 10).await;
    let cap = Decimal::from(10);
    let ready = |others: Held| {
        let (core, id) = (&core, &id);
        async move { super::usdt_return_funding::ready(core, id, &ku(), &usdt(), cap, &others).await }
    };
    // Квитанция есть, на Funding ровно cap, резерва других нет — ветка funding (cap).
    assert!(ready(reserve(0)).await.unwrap());
    // Повторная проверка — снова funding: квитанция не расходуется проверкой.
    assert!(ready(reserve(0)).await.unwrap());
    // Резерв другой сделки 1 при Funding = cap — отказ: чужое не берётся.
    let e = ready(reserve(1)).await.unwrap_err();
    assert!(e.message.contains("reserved 1"), "{}", e.message);
    // Funding покрывает cap и резерв — ветка funding.
    *v.funding.lock().unwrap() = Decimal::from(11);
    assert!(ready(reserve(1)).await.unwrap());
    // Квитанция другой сделки не даёт ветку funding.
    assert!(
        !super::usdt_return_funding::ready(&core, "other", &ku(), &usdt(), cap, &reserve(0))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn staged_attempt_sends_cap_without_free_balance_check() {
    // Торговый счёт пуст: прежний путь отказал бы «чужие USDT не трогаем».
    let v = Ku::new(0, 10);
    let core = core(v.clone(), "USDT").await;
    let id = deal(&core, "ward-attempt").await;
    stage(&core, &id, 10).await;
    let cap = Decimal::from(10);
    for tag in ["-t1", "-t2"] {
        let r = super::usdt_return_attempt::attempt(&core, &id, cap, (&ku(), &bingx()), tag).await;
        if let Err(e) = &r {
            assert!(
                !e.message.contains("чужие USDT не трогаем")
                    && !e.message.contains("перегон выручки сделки"),
                "{tag}: прежний расчёт при квитанции: {}",
                e.message
            );
        }
    }
    assert!(v.account_reads.load(Ordering::SeqCst) >= 2);
    // Если вывод дошёл до биржи — только на cap.
    assert!(v.withdrawn.lock().unwrap().iter().all(|a| *a == cap));
}

#[tokio::test]
async fn unstaged_attempt_keeps_free_minus_reserve_amount_for() {
    let v = Ku::new(9, 10);
    let core = core(v.clone(), "USDT").await;
    let id = deal(&core, "ward-plain").await;
    let cap = Decimal::from(10);
    // Квитанции нет: Funding (10) не учитывается, на торговом 9 < 10, допуска нет — отказ прежнего расчёта.
    let e = super::usdt_return_attempt::attempt(&core, &id, cap, (&ku(), &bingx()), "-t1")
        .await
        .unwrap_err();
    assert!(e.message.contains("чужие USDT не трогаем"), "{}", e.message);
    assert!(
        e.message.contains("перегон выручки сделки"),
        "{}",
        e.message
    );
    assert_eq!(v.account_reads.load(Ordering::SeqCst), 0);
    assert!(v.balance_reads.load(Ordering::SeqCst) >= 1);
    assert!(v.withdrawn.lock().unwrap().is_empty());
    // Та же формула, что в attempt: свободно − резерв других → amount_for.
    let amount = |free: i64, held: i64| {
        let free = super::usdt_hold::spendable(free.into(), &reserve(held));
        super::usdt_return_attempt::amount_for(&core, &ku(), free, cap)
    };
    assert_eq!(amount(12, 1), Ok(cap));
    assert!(amount(10, 1).is_err(), "резерв других не используется");
    assert!(
        !super::usdt_return_funding::ready(&core, &id, &ku(), &usdt(), cap, &reserve(0))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn usdc_quote_has_no_circle_branch() {
    let v = Ku::new(10, 10);
    let core = core(v.clone(), "USDC").await;
    let id = deal(&core, "ward-usdc").await;
    let e = super::usdt_return_attempt::attempt(
        &core,
        &id,
        Decimal::from(10),
        (&ku(), &bingx()),
        "-t1",
    )
    .await
    .unwrap_err();
    // Фактическое поведение после части 1: отказ settlement::direct_return в route_asset, без круга.
    assert!(
        e.message
            .contains("Для различных расчётных валют нужны dex.settlement_contract"),
        "{}",
        e.message
    );
    assert_eq!(v.account_reads.load(Ordering::SeqCst), 0);
    assert_eq!(v.balance_reads.load(Ordering::SeqCst), 0);
    assert!(v.withdrawn.lock().unwrap().is_empty());
}
