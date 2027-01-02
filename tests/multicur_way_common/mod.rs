//! Файл: tests/multicur_way_common/mod.rs
//! Что делает: решение 770, П6.4 — стенд возврата с настоящим переводом: биржи BingX и MEXC принимают вывод любой валюты, называют номер и хеш, получатель зачисляет.
//! Ответы бирж СОСТАВЛЕНЫ по контракту шлюза; справочники сетей — записанные (tests/t533_common). У каждого вывода свой хеш; зачисление можно придержать.
//! Биржа, которая ещё и меняет валюты, — both.rs.
//! Кто вызывает: tests/multicur_return_way_770.rs, multicur_return_swap_770.rs. От чего зависит: tests/{multicur_money,multicur_net,t533}_common, arb::core.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return_parts::{Spot, part};
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Deal;
use arb::core::types::*;
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::{Notify, mpsc};

use crate::multicur_money_common::{d, two};
use crate::t533_common::{set, v};

/// Что биржа ответит на следующий вывод. Очередь пуста — приняла.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Say {
    /// Ответа ждём до open; потом — приняла.
    Hold,
    /// Ответ потерян, номера нет: ушёл ли, неизвестно.
    Lost,
    /// Приняла: место в очереди перед другим ответом.
    Take,
    /// Отказ: денег не хватило, вывода нет.
    Poor,
    /// Задача бота оборвалась посреди запроса.
    Panic,
}

#[derive(Default)]
pub struct State {
    /// Свободно: (биржа, как спросили — тикер или адрес).
    pub free: HashMap<(String, String), Decimal>,
    pub says: VecDeque<Say>,
    /// Запросы вывода: биржа и запрос.
    pub sent: Vec<(String, WithdrawRequest)>,
    /// Принятые: номер → запрос.
    pub taken: HashMap<String, WithdrawRequest>,
    /// Пришедшее ложится на счёт зачисления: торговать им нельзя, пока не переложат. Что там лежит: (биржа, тикер); сколько раз перекладывали.
    pub fund: bool,
    pub lying: HashMap<(String, String), Decimal>,
    pub moved: usize,
    /// До какого времени биржи закрыли вывод сами.
    pub shut: Option<std::time::Instant>,
    /// Который по счёту процесс бота.
    pub process: u32,
    /// Сколько удерживает вывод: зачислено меньше на столько.
    pub fee: Decimal,
    /// Минимум вывода биржи по валютам: меньше — отказ, и сам минимум она не называет.
    pub least: HashMap<String, Decimal>,
    /// До какого времени биржи закрыли вывод сами.
    pub shut: Option<std::time::Instant>,
    /// Чьи зачисления уже названы.
    pub came: HashSet<String>,
    /// Зачисления не видно.
    pub hidden: bool,
    /// Чьи остатки спросили.
    pub asked: Vec<(String, String)>,
    /// Сколько раз спросили, закрыт ли вывод, и что при этом вопросе (его номер) делает тест: true — биржа тут же закрыла вывод на треть секунды.
    pub looks: usize,
    pub hook: Option<Hook>,
}

pub type Hook = Arc<dyn Fn(usize) -> bool + Send + Sync>;

/// Биржи стенда: общие запросы и остатки.
#[derive(Clone, Default)]
pub struct Tills {
    state: Arc<Mutex<State>>,
    open: Arc<Notify>,
}

impl Tills {
    pub fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn put(&self, at: &str, cur: &str, sum: &str) {
        self.st().free.insert((at.into(), cur.into()), d(sum));
    }

    pub fn say(&self, all: &[Say]) {
        self.st().says.extend(all);
    }

    pub fn open(&self) {
        self.open.notify_waiters();
    }

    /// Запрошенные выводы: (биржа, тикер, сеть у биржи, сумма).
    pub fn sent(&self) -> Vec<(String, String, String, Decimal)> {
        self.st().sent.iter().map(|(at, r)| (at.clone(), r.asset.ticker.clone(), r.network.clone(), r.amount)).collect()
    }

    /// Касса биржи.
    pub fn till(&self, id: &'static str, kind: VenueKind) -> Till {
        Till { id, kind, all: self.clone() }
    }

    /// ID переводов запрошенных выводов.
    pub fn ids(&self) -> Vec<String> {
        self.st().sent.iter().map(|(_, r)| r.deal_id.clone()).collect()
    }
}

pub struct Till {
    id: &'static str,
    kind: VenueKind,
    all: Tills,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

impl Till {
    /// Сколько ещё закрыт вывод.
    pub fn closed(&self) -> Option<WithdrawClosed> {
        let hook = {
            let mut s = self.all.st();
            s.looks += 1;
            s.hook.clone().map(|hook| (hook, s.looks))
        };
        if hook.is_some_and(|(hook, n)| hook(n)) {
            self.all.st().shut = Some(std::time::Instant::now() + Duration::from_millis(300));
        }
        let left = self.all.st().shut?.checked_duration_since(std::time::Instant::now())?;
        Some(WithdrawClosed { left, gap: Duration::ZERO })
    }

    /// Сколько ещё закрыт вывод.
    pub fn closed(&self) -> Option<WithdrawClosed> {
        let left = self.all.st().shut?.checked_duration_since(std::time::Instant::now())?;
        Some(WithdrawClosed { left, gap: Duration::ZERO })
    }

    /// Первый ли раз названо это зачисление.
    pub fn first(&self, tx: &str) -> bool {
        self.all.st().came.insert(tx.to_string())
    }

    fn moved(&self, n: &str, r: &WithdrawRequest, status: TransferStatus) -> Transfer {
        let tx = (status == TransferStatus::Credited).then(|| format!("0x{:0>64}", n.trim_start_matches('w')));
        Transfer {
            venue: self.id(), asset: r.asset.clone(), network: r.network.clone(), amount: r.amount, status, venue_ref: n.into(), tx_hash: tx, fee: None, updated_at: chrono::Utc::now(),
        }
    }

    fn no(&self, code: ErrorCode, text: &str) -> GatewayError {
        GatewayError::new(code, Some(self.id()), format!("составлено: {text}"))
    }
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Till {
    fn id(&self) -> VenueId { v(self.id) }
    fn kind(&self) -> VenueKind { self.kind }
    fn for_account(&self, _: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        Ok(Arc::new(Till { id: self.id, kind: self.kind, all: self.all.clone() }))
    }
    async fn transfer_lookup(&self, _: &arb::gateway::fund_lookup::TransferQuery) -> GatewayResult<arb::gateway::fund_lookup::Found> {
        Ok(arb::gateway::fund_lookup::Found::Done { op_id: "op1".into() })
    }
    async fn withdraw(&self, r: WithdrawRequest) -> GatewayResult<Transfer> {
        if self.all.st().least.get(&r.asset.ticker).is_some_and(|min| r.amount < *min) {
            return Err(self.no(ErrorCode::WithdrawRejected, "сумма мала"));
        }
        let (say, n) = { let mut s = self.all.st(); s.sent.push((self.id.into(), r.clone())); (s.says.pop_front(), format!("w{}", s.sent.len())) };
        match say {
            Some(Say::Lost) => return Err(self.no(ErrorCode::OutcomeUnknown, "ответа нет")),
            Some(Say::Poor) => return Err(self.no(ErrorCode::InsufficientBalance, "не хватает")),
            Some(Say::Panic) => panic!("составлено: задача оборвалась"),
            Some(Say::Hold) => self.all.open.notified().await,
            Some(Say::Take) | None => {}
        }
        let mut s = self.all.st();
        if let Some(free) = s.free.get_mut(&(self.id.to_string(), r.asset.ticker.clone())) { *free -= r.amount; }
        s.taken.insert(n.clone(), r.clone());
        Ok(self.moved(&n, &r, TransferStatus::Pending))
    }
    async fn withdrawal_status(&self, n: &str) -> GatewayResult<Transfer> {
        let r = self.all.st().taken.get(n).cloned().ok_or_else(|| self.no(ErrorCode::BadResponse, "вывода нет"))?;
        Ok(self.moved(n, &r, TransferStatus::Credited))
    }
    async fn deposit_status(&self, a: &Asset, tx: &str) -> GatewayResult<Transfer> {
        let s = self.all.st();
        let n = format!("w{}", tx.trim_start_matches("0x").trim_start_matches('0'));
        let r = s.taken.get(&n).filter(|_| !s.hidden).cloned().ok_or_else(|| self.no(ErrorCode::BadResponse, "прихода нет"))?;
        assert_eq!(a.contract, r.asset.contract, "ждём ту же валюту, что ушла");
        let mut t = self.moved(&n, &r, TransferStatus::Credited);
        t.amount -= s.fee;
        Ok(t)
    }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { Ok("0x1111111111111111111111111111111111111111".into()) }
    async fn balance(&self, id: &str) -> GatewayResult<Option<Balance>> {
        let mut s = self.all.st();
        s.asked.push((self.id.into(), id.into()));
        let free = s.free.get(&(self.id.to_string(), id.to_string())).copied();
        Ok(free.map(|free| Balance { venue: self.id(), asset: id.into(), free, locked: Decimal::ZERO }))
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        let s = self.all.st();
        Ok(s.free.iter().filter(|((at, _), _)| at == self.id).map(|((_, t), free)| Balance { venue: self.id(), asset: t.clone(), free: *free, locked: Decimal::ZERO }).collect())
    }
    async fn quote(&self, _: &Pair, _: Side, _: Decimal) -> GatewayResult<Quote> { unused() }
    async fn trade(&self, _: TradeRequest) -> GatewayResult<TradeResult> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<Pair>, _: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Бот Ethereum, обе биржи — со списком USDT, USDC; возврат в каждой сделке, повторы раз в секунду.
pub async fn stand(name: &str) -> (Core, Tills) {
    let (core, _) = two(name).await;
    for (key, x) in [("usdt_return.mode", json!("per_trade")), ("usdt.return_retry_s", json!(1)), ("usdt.return_retries_max", json!(3))] {
        set(&core, key, Scope::Global, x).await;
    }
    let all = Tills::default();
    for (id, kind) in [("bingx", VenueKind::Cex), ("mexc", VenueKind::Cex), ("ethereum_dex", VenueKind::Dex)] {
        core.inner.deps.gw.register(Arc::new(all.till(id, kind))).await;
    }
    (core, all)
}

pub fn of(core: &Core, id: &str) -> Deal {
    core.deals().into_iter().find(|x| x.id == id).unwrap()
}

/// Часть сделки на MEXC с этим номером.
pub fn state(core: &Core, id: &str, no: Option<u32>) -> UsdtReturn {
    part(&of(core, id), &Spot { at: v("mexc"), no }).unwrap_or_else(|| panic!("{id}: части {no:?} нет")).clone()
}

/// Ждёт условия; не дождались — тест падает с хронологией всех сделок.
pub async fn until(what: &str, core: &Core, ready: impl Fn() -> bool) {
    for _ in 0..1000 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let all: Vec<_> = core.deals().into_iter().map(|x| (x.id, x.usdt_return, x.usdt_return_parts, x.timeline)).collect();
    panic!("{what}: {all:#?}");
}
