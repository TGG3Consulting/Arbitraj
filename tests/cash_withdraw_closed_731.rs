//! Файл: tests/cash_withdraw_closed_731.rs
//! Что делает: проверка механизма, не запись — решение 731: биржа закрыла вывод до известного срока. Возврат USDT ждёт конца срока и
//! повторов на это не тратит (и переживает перезапуск), без повторов — ждёт на месте; «отдельно» с такой биржи не берёт; «Купить газ» на
//! ней не начинается. Срок не известен — всё, как раньше.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/usdt_return_common (ядро на настоящей SQLite). Площадка — составлена по
//! контракту: отвечает только, на сколько закрыт вывод.
mod usdt_return_common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arb::core::Core;
use arb::core::cash_return::separate;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Step;
use arb::core::gas_buy_plan;
use arb::core::ledger::finish;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::storage::journal::Journal;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::mpsc;
use usdt_return_common::{dir, doge, entries, start, start_with, wait_state};

const SHUT: Duration = Duration::from_secs(4);
const LONG: Duration = Duration::from_secs(300);
const WAITS: &str = "вывод с mexc закрыт биржей — ждём";

/// Биржа mexc, закрывшая вывод до срока; прочее в тесте отвечает отказом до отправки.
struct Shop(Option<Instant>);

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Shop {
    fn id(&self) -> VenueId { VenueId("mexc".into()) }
    fn kind(&self) -> VenueKind { VenueKind::Cex }
    fn withdraw_closed(&self) -> Option<WithdrawClosed> {
        let left = self.0?.saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(WithdrawClosed { left, gap: Duration::from_secs(1) })
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
    async fn quote(&self, _: &arb::core::types::Pair, _: Side, _: Decimal) -> GatewayResult<Quote> { unused() }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> { unused() }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<arb::core::types::Pair>, _loaded: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { unused() }
    async fn deposit_status(&self, _: &Asset, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Ставит mexc с выводом, закрытым на `long` (None — открыт). Возвращает: конец срока.
async fn shut(core: &Core, long: Option<Duration>) -> Instant {
    let end = Instant::now() + long.unwrap_or_default();
    core.inner.deps.gw.register(Arc::new(Shop(long.map(|_| end)))).await;
    end
}

fn gone(s: &UsdtReturn) -> bool {
    matches!(s, UsdtReturn::NotReturned { .. })
}

fn lines(core: &Core, id: &str) -> Vec<String> {
    core.deals().into_iter().find(|d| d.id == id).unwrap().timeline.into_iter().map(|(_, t)| t).collect()
}

async fn waits(j: &Journal) -> usize {
    entries(j, "core.withdraw_closed", WAITS).await.len()
}

#[tokio::test]
async fn a_return_waits_and_spends_no_attempt() {
    let (core, j) = start(&dir("731-retry"), Some((1, 1))).await;
    let end = shut(&core, Some(SHUT)).await;
    let mut x = doge("w1DOGE");
    finish(&core, &mut x, Step::Closed, "продано (выгодно)").await;
    let s = wait_state(&core, "w1DOGE", Duration::from_secs(3), |s| matches!(s, UsdtReturn::Retrying { .. })).await;
    assert!(matches!(&s, Some(UsdtReturn::Retrying { tries: 0, why, .. }) if why.contains("закрыла вывод")), "{s:?}");
    // Повтор один, а срок длиннее его паузы: без ожидания возврат кончился бы раньше срока.
    let s = wait_state(&core, "w1DOGE", Duration::from_secs(60), gone).await;
    assert!(s.as_ref().is_some_and(gone) && Instant::now() >= end, "{s:?}");
    let t = lines(&core, "w1DOGE");
    assert_eq!((t.iter().filter(|l| l.starts_with("Возврат USDT: попытка 1 из 1")).count(), waits(&j).await), (1, 1), "{t:#?}");
}

#[tokio::test]
async fn without_retries_the_first_attempt_itself_waits() {
    let (core, j) = start(&dir("731-once"), None).await;
    let end = shut(&core, Some(SHUT)).await;
    let mut x = doge("w2DOGE");
    finish(&core, &mut x, Step::Closed, "продано (выгодно)").await;
    let s = wait_state(&core, "w2DOGE", Duration::from_secs(60), gone).await;
    assert!(s.as_ref().is_some_and(gone) && Instant::now() >= end, "{s:?}");
    assert_eq!(waits(&j).await, 1);
}

/// Открыт — ни ожидания, ни записи: прежний путь.
#[tokio::test]
async fn an_open_withdrawal_changes_nothing() {
    let (core, j) = start(&dir("731-open"), Some((1, 1))).await;
    shut(&core, None).await;
    let mut x = doge("w3DOGE");
    finish(&core, &mut x, Step::Closed, "продано (выгодно)").await;
    assert!(wait_state(&core, "w3DOGE", Duration::from_secs(60), gone).await.as_ref().is_some_and(gone));
    assert_eq!(waits(&j).await, 0);
}

/// «Отдельно»: с закрытой биржи не берём, с открытой — берём (перегон на стенде не состоится, но он начат).
#[tokio::test]
async fn a_separate_relay_skips_the_closed_exchange() {
    for (name, long, tried) in [("731-sep-shut", Some(LONG), false), ("731-sep-open", None, true)] {
        let own = |v: &str| Scope::Venue(v.into());
        let extra = vec![
            ("usdt_return.mode", Scope::Global, json!("separate")), ("usdt_return.low_balance_usd", own("mexc"), json!("10")),
            ("usdt_return.low_balance_usd", own("bingx"), json!("50")), ("usdt_return.amount_usd", own("bingx"), json!("100")),
            ("venue.cex_cex", own("mexc"), json!(true)), ("venue.cex_cex", own("bingx"), json!(true)),
        ];
        let (core, j) = start_with(&dir(name), None, extra).await;
        shut(&core, long).await;
        let free = HashMap::from([((VenueId("mexc".into()), None), Decimal::from(1000)), ((VenueId("bingx".into()), None), Decimal::ONE)]);
        tokio::time::timeout(Duration::from_secs(30), separate(&core, &free)).await.expect("сверка не ждёт срока");
        assert_eq!(!entries(&j, "core.usdt_return", "mexc → bingx").await.is_empty(), tried, "{name}");
    }
}

#[tokio::test]
async fn gas_is_not_bought_where_it_cannot_leave() {
    let (core, _) = start(&dir("731-gas"), None).await;
    core.inner.deps.settings.accounts().add("w1", "w1", "wallet.w1.key", "bsc_dex:w1", "тест").await.unwrap();
    let plan = async || {
        // Реестр ядро прочло до того, как стенд поставил mexc: вид площадки — вручную, как у прочих стендов.
        *core.inner.kinds.write().unwrap() = vec![(VenueId("mexc".into()), VenueKind::Cex)];
        let (dex, cex) = (VenueId("bsc_dex".into()), VenueId("mexc".into()));
        gas_buy_plan::plan(&core, &dex, "w1", &cex, Decimal::TEN).await.map(|p| p.qty).expect_err("у стенда нет стакана")
    };
    shut(&core, Some(LONG)).await;
    let why = plan().await;
    assert!(why.contains("закрыла вывод по частоте запросов"), "{why}");
    shut(&core, None).await;
    let why = plan().await;
    assert!(!why.contains("закрыла вывод") && !why.contains("не биржа"), "{why}");
}
