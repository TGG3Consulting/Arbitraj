//! Файл: tests/multicur_swap_wallet_770.rs
//! Что проверяет: решение 770, П6.3, проект 6.4 — обмен валюты возврата кошельком DEX: в обе стороны (Ethereum с деньгами в USDT, Base — в USDC); каждая трата газа — в
//! затратах сделки один раз; после двух откатов за газ подряд бот стоит; исход неизвестен — только поиск; кошелёк нужен сделке — обмен ждёт; чужие монеты не трогает.
//! Проверка механизма, не запись: площадка DEX, цены и хеши составлены по контракту шлюза. Закрытые каналы у сделок — tests/bsc_dex_bundle_skip_single.rs, closed_always_670.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_ledger,multicur_swap,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod multicur_swap_common;
mod multicur_way_common;
mod t533_common;

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use alloy_primitives::Address;
use arb::core::cash_accepted::Accepted;
use arb::core::cash_return_hold::held;
use arb::core::cash_return_parts::{Spot, part};
use arb::core::cash_return_state::converting::WaitFor;
use arb::core::cash_return_state::{Prior, Swap, Swapped, UsdtReturn};
use arb::core::deal::{Deal, Step};
use arb::core::types::*;
use arb::core::{Core, cash_swap, proceeds_pot as pots};
use arb::gateway::contract::*;
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::events::MarketEvent;
use arb::gateway::left_wallet::{Left, LeftAsk, LeftWallet};
use arb::gateway::pending::PendingRef;
use arb::settings::scope::Scope;
use multicur_money_common::{d, deal, keep, way};
use multicur_net_common::{BASE, Bot, ETHEREUM, big};
use multicur_swap_common::{a_while, calls, change, ready, sold, until};
use rust_decimal::Decimal;
use serde_json::json;
use t533_common::{set, v};
use tokio::sync::{Notify, mpsc};

/// Цена монеты газа на стенде — tests/multicur_ledger_common.
const ETH: i64 = 3000;

/// Адрес валюты в сети бота — как его знает ядро: по записанным справочникам бирж (tests/t533_common); нет в них — составлен.
fn token(core: &Core, bot: &Bot, cur: &str) -> Address {
    let quote = ["bingx", "mexc"].map(|x| (v(x), cur.to_string().into())).into();
    let known = arb::core::registry_build::usdt_address_in(&core.inner.networks.read().unwrap(), &quote, Some(&bot.chain()), cur);
    known.unwrap_or(Address::repeat_byte(0x7c))
}

/// Что станет со следующей транзакцией обмена. Очередь пуста — вошла.
#[derive(Clone, Copy, Debug)]
enum Act {
    /// Вошла: чаевые и газ их перевода.
    Tip(&'static str, &'static str),
    /// Откат: газ заплачен.
    Revert(&'static str),
    /// Не отправлена или не вошла: газа не стоила.
    Miss,
    /// Ответ потерян; вошла ли.
    Lost(bool),
    /// Вошла, ответ потерян, хеша в ошибке нет, а строка попыток ложится в базу чуть позже.
    Bare,
    /// Вошла, а ответа ждём до open.
    Hang,
    /// Выброшена сетью: в блок не вошла, отмены не было, очередь свободна. Сколько монет при этом ушло.
    Dropped(Gone),
    /// Не вошла, nonce заняла наша отмена с таким газом.
    Cancelled(&'static str),
    /// Перед обменом вошло разрешение с таким газом, а исход обмена неизвестен; он вошёл.
    Approved(&'static str),
}

/// Что с монетами после выброшенной транзакции.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gone {
    Nothing,
    All,
    /// На месте, но остаток кошелёк не читает.
    Unread,
}

/// Отказ отдельного разрешения.
#[derive(Clone, Copy, Debug)]
enum Allow {
    Revert(&'static str),
    /// Вошло, но узел его блока не дождался.
    Unseen(&'static str),
    /// Вошло, а газ не назван.
    Free,
    /// Исход неизвестен.
    Lost,
}

struct State {
    /// Свободно второй валюты.
    free: Decimal,
    price: Decimal,
    /// Газ обмена.
    gas: Decimal,
    /// Газ разрешения; None — уже дано.
    approve: Option<Decimal>,
    /// Отказы следующих отдельных разрешений.
    allows: VecDeque<Allow>,
    /// Отдельных разрешений нет: их делает сам обмен.
    alone: bool,
    acts: VecDeque<Act>,
    sent: Vec<TradeRequest>,
    approved: usize,
    quoted: usize,
    /// Строка попыток кошелька и итог; `remembers` — отдаёт ли её кошелёк.
    row: Option<(TradeRequest, PendingRef, Option<TradeResult>)>,
    remembers: bool,
    /// Когда транзакция из строки отправлена: раньше 10 мс строки ещё нет.
    row_at: Option<std::time::Instant>,
    /// Последний вошедший обмен.
    last: Option<TradeResult>,
    /// Квитанция из строки: откат с таким газом.
    reverted: Option<&'static str>,
    /// Кошелёк недоступен.
    down: bool,
    /// Остаток не читается.
    blind: bool,
    asked: usize,
    /// Больше этого пулы за раз не берут.
    most: Option<Decimal>,
    /// Что пришло на кошелёк переводом: сумма; назвать можно один раз прибавив.
    came: Option<Decimal>,
    /// Что случается, пока считается котировка.
    meanwhile: Option<Box<dyn FnOnce() + Send>>,
    /// Что узел отвечает на «уходила ли валюта с кошелька»: номер вопроса и сам вопрос.
    left: Left770,
    lefts: Vec<LeftAsk>,
    /// Адрес кошелька. None — кошелёк его не называет.
    account: Option<&'static str>,
    /// Новый обмен занимает nonce прежнего: о прежнем хеше кошелёк отвечает, как настоящий (resolve_single.rs, tests/bsc_dex_single_cancel.rs) — «место занято не нашей транзакцией».
    seized: bool,
}

type Left770 = Arc<dyn Fn(usize) -> GatewayResult<LeftWallet> + Send + Sync>;

#[derive(Clone)]
struct Wallet {
    id: &'static str,
    /// Вторая валюта и её адрес.
    cur: &'static str,
    token: Address,
    state: Arc<Mutex<State>>,
    open: Arc<Notify>,
}

fn unused<T>() -> GatewayResult<T> {
    Err(GatewayError::new(ErrorCode::NotApplicable, None, "стенд: не используется"))
}

fn tx(n: usize, outcome: TxOutcome, gas: Decimal) -> ChainTx {
    ChainTx {
        hash: alloy_primitives::B256::with_last_byte(n as u8), nonce: n as u64, channels: vec!["закрытый".into()], method: SendMethod::Single, outcome, block: Some(1000),
        gas_used: Some(1), gas_bnb: Some(gas), tip_bnb: None, cancel_hash: None, cancel_gas_bnb: None, approve_gas_bnb: None, tip_hash: None, tip_gas_bnb: None,
    }
}

impl Wallet {
    fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn act(&self, all: &[Act]) {
        self.st().acts.extend(all);
    }

    fn sent(&self) -> usize {
        self.st().sent.len()
    }

    fn fail(&self, code: ErrorCode, text: &str) -> GatewayError {
        GatewayError::new(code, Some(v(self.id)), format!("составлено: {text}"))
    }

    fn reverted(&self, n: usize, gas: &str) -> GatewayError {
        let mut e = self.fail(ErrorCode::SwapReverted, "откат");
        e.tx = Some(Box::new(tx(n, TxOutcome::Reverted, d(gas))));
        e
    }

    fn filled(&self, req: &TradeRequest, tip: Option<(&str, &str)>) -> TradeResult {
        let mut s = self.st();
        s.free -= req.qty;
        let mut chain = tx(s.sent.len(), TxOutcome::Included, s.gas);
        if let Some((tip, gas)) = tip {
            (chain.tip_bnb, chain.tip_gas_bnb, chain.tip_hash) = (Some(d(tip)), Some(d(gas)), Some(alloy_primitives::B256::repeat_byte(0x71)));
        }
        let r = TradeResult {
            request: req.clone(), status: TradeStatus::Filled, filled_qty: req.qty, avg_price: s.price, fees: Fee::single(s.gas, "ETH"), venue_ref: chain.hash.to_string(),
            chain: Some(chain), finished_at: chrono::Utc::now(), executor: None,
        };
        s.last = Some(r.clone());
        r
    }
}

#[async_trait::async_trait]
#[rustfmt::skip]
impl Venue for Wallet {
    fn id(&self) -> VenueId { v(self.id) }
    fn kind(&self) -> VenueKind { VenueKind::Dex }
    fn for_account(&self, a: &DexAccountId) -> GatewayResult<Arc<dyn Venue>> {
        assert_eq!(a.0, "w", "кошелёк сделки");
        if self.st().down { return Err(self.fail(ErrorCode::NotConfigured, "кошелёк не готов")); }
        Ok(Arc::new(self.clone()))
    }
    async fn balance(&self, id: &str) -> GatewayResult<Option<Balance>> {
        assert_eq!(id.parse::<Address>().unwrap(), self.token, "остаток — по адресу");
        if self.st().blind { return Err(self.fail(ErrorCode::Unreachable, "остаток не прочитан")); }
        Ok(Some(Balance { venue: self.id(), asset: self.cur.into(), free: self.st().free, locked: Decimal::ZERO }))
    }
    async fn balances(&self) -> GatewayResult<Vec<Balance>> { unused() }
    async fn quote(&self, on: &Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        assert_eq!((on.asset().contract, on.cash(), side), (Some(self.token), &Cash::Base, Side::Sell));
        let meanwhile = self.st().meanwhile.take();
        if let Some(f) = meanwhile { f(); }
        let mut s = self.st();
        s.quoted += 1;
        let mut costs = vec![Cost::new(CostKind::Gas, s.gas, "ETH", false), Cost::new(CostKind::PoolFee, d("0.0001"), self.cur, true)];
        costs.extend(s.approve.map(|x| Cost::new(CostKind::ApproveGas, x, "ETH", false)));
        Ok(Quote { venue: self.id(), asset: on.asset().clone(), side, qty, fillable_qty: s.most.map_or(qty, |x| x.min(qty)), avg_price: s.price, costs, route: None, signal_route: None, pick: None,
            at: chrono::Utc::now(), cash: Cash::Base, raw: None })
    }
    async fn dex_preapprove(&self, req: &TradeRequest, _: u64) -> GatewayResult<Option<Decimal>> {
        assert_eq!(req.asset.contract, Some(self.token));
        let mut s = self.st();
        if !s.alone { return Err(self.fail(ErrorCode::NotApplicable, "разрешение — вместе с обменом")); }
        s.approved += 1;
        let n = 100 + s.approved;
        match s.allows.pop_front() {
            None => Ok(s.approve.take()),
            Some(Allow::Revert(gas)) => Err(self.reverted(n, gas)),
            Some(Allow::Free) => {
                s.approve = None;
                let mut chain = tx(n, TxOutcome::Included, d("0"));
                chain.gas_bnb = None;
                let mut e = self.fail(ErrorCode::BadResponse, "газ не назван");
                e.tx = Some(Box::new(chain));
                Err(e)
            }
            Some(Allow::Lost) => {
                s.approve = None;
                Err(self.fail(ErrorCode::OutcomeUnknown, "квитанции разрешения нет"))
            }
            Some(Allow::Unseen(gas)) => {
                s.approve = None;
                Err(self.fail(ErrorCode::Timeout, "блок разрешения не виден").with_approve_gas(Some(d(gas))))
            }
        }
    }
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        assert!(!req.exit_position && req.side == Side::Sell && req.cash == Cash::Base);
        let (act, n) = { let mut s = self.st(); s.sent.push(req.clone()); (s.acts.pop_front(), s.sent.len()) };
        let find = PendingRef { venue_ref: Some(format!("0x{n}")), nonce: Some(n as u64), ..PendingRef::default() };
        match act {
            None => Ok(self.filled(&req, None)),
            Some(Act::Tip(tip, gas)) => Ok(self.filled(&req, Some((tip, gas)))),
            Some(Act::Revert(gas)) => Err(self.reverted(n, gas)),
            Some(Act::Dropped(gone)) => {
                match gone {
                    Gone::Nothing => {}
                    Gone::All => self.st().free -= req.qty,
                    Gone::Unread => self.st().blind = true,
                }
                self.st().row = Some((req, find.clone(), None));
                let mut chain = tx(n, TxOutcome::NotIncluded, d("0"));
                (chain.block, chain.gas_used, chain.gas_bnb) = (None, None, None);
                let mut e = self.fail(ErrorCode::TxNotIncluded, "выброшена").pending(find);
                e.tx = Some(Box::new(chain));
                Err(e)
            }
            Some(Act::Cancelled(gas)) => {
                let mut chain = tx(n, TxOutcome::NotIncluded, d("0"));
                (chain.block, chain.gas_bnb, chain.cancel_hash, chain.cancel_gas_bnb) = (None, None, Some(alloy_primitives::B256::repeat_byte(0x60 + n as u8)), Some(d(gas)));
                let mut e = self.fail(ErrorCode::TxNotIncluded, "отменена");
                e.tx = Some(Box::new(chain));
                Err(e)
            }
            Some(Act::Approved(gas)) => {
                let r = self.filled(&req, None);
                self.st().row = Some((req, find.clone(), Some(r)));
                Err(self.fail(ErrorCode::OutcomeUnknown, "квитанции нет").pending(find).with_approve_gas(Some(d(gas))))
            }
            Some(Act::Bare) => {
                let r = self.filled(&req, None);
                let mut s = self.st();
                (s.row, s.row_at) = (Some((req, find, Some(r))), Some(std::time::Instant::now()));
                Err(self.fail(ErrorCode::OutcomeUnknown, "ответа нет"))
            }
            Some(Act::Miss) => Err(self.fail(ErrorCode::NoRoute, "маршрут ушёл")),
            Some(Act::Lost(landed)) => {
                let r = landed.then(|| self.filled(&req, None));
                self.st().row = Some((req, find.clone(), r));
                Err(self.fail(ErrorCode::OutcomeUnknown, "квитанции нет").pending(find))
            }
            Some(Act::Hang) => {
                let r = self.filled(&req, None);
                self.st().row = Some((req, find, Some(r.clone())));
                self.open.notified().await;
                Ok(r)
            }
        }
    }
    async fn pending_for(&self, id: &str) -> GatewayResult<Option<(TradeRequest, PendingRef)>> {
        let s = self.st();
        let lies = s.row_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(10));
        Ok(s.row.as_ref().filter(|x| lies && s.remembers && x.0.deal_id == id).map(|x| (x.0.clone(), x.1.clone())))
    }
    async fn resolve_trade(&self, _: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
        let mut s = self.st();
        s.asked += 1;
        assert!(p.venue_ref.is_some(), "ищем по хешу");
        if s.seized && s.sent.len() > 1 && p.venue_ref.as_deref() == Some("0x1") { return Err(self.fail(ErrorCode::NotApplicable, "nonce 1 занят не нашей транзакцией")); }
        if let Some(gas) = s.reverted { return Err(self.reverted(p.nonce.unwrap() as usize, gas)); }
        Ok(s.row.as_ref().and_then(|x| x.2.clone()))
    }
    fn swap_account(&self) -> GatewayResult<String> {
        self.st().account.map(Into::into).ok_or_else(|| self.fail(ErrorCode::NotConfigured, "адреса нет"))
    }
    async fn left_wallet(&self, a: &Asset, ask: &LeftAsk) -> GatewayResult<LeftWallet> {
        assert_eq!(a.contract, Some(self.token));
        let (left, n) = { let mut s = self.st(); s.lefts.push(ask.clone()); (s.left.clone(), s.lefts.len()) };
        left(n)
    }
    async fn withdraw(&self, _: WithdrawRequest) -> GatewayResult<Transfer> { unused() }
    async fn withdrawal_status(&self, _: &str) -> GatewayResult<Transfer> { unused() }
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> { unused() }
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> { unused() }
    async fn subscribe_market(&self, _: Vec<Pair>, _: Vec<String>, _: mpsc::Sender<MarketEvent>) -> GatewayResult<()> { unused() }
    async fn deposit_address(&self, _: &Asset, _: &str) -> GatewayResult<String> { Ok("0x1111111111111111111111111111111111111111".into()) }
    async fn deposit_status(&self, a: &Asset, tx: &str) -> GatewayResult<Transfer> {
        assert_eq!(a.contract, Some(self.token));
        let mut s = self.st();
        let amount = s.came.ok_or_else(|| self.fail(ErrorCode::BadResponse, "прихода нет"))?;
        if s.free.is_zero() { s.free = amount; }
        Ok(Transfer { venue: self.id(), asset: a.clone(), network: "ERC20".into(), amount, status: TransferStatus::Credited, venue_ref: String::new(), tx_hash: Some(tx.into()), fee: None, updated_at: chrono::Utc::now() })
    }
    async fn withdraw_cost(&self, _: &Asset, _: &str, _: Decimal) -> GatewayResult<Vec<Cost>> { unused() }
    async fn recheck_coins(&self, _: Vec<Asset>) -> GatewayResult<()> { unused() }
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> { unused() }
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> { unused() }
    async fn check_send_channel(&self, _: &str) -> GatewayResult<ConnectionCheck> { unused() }
}

/// Стенд: бот, площадка DEX, вторая валюта, деньги сети.
struct Desk {
    core: Core,
    w: Wallet,
    bot: Bot,
}

impl Desk {
    /// Кошелёк со 100 второй валюты: цена 0,999, газ обмена 0,0001 ETH, разрешение дано; площадку спрашивают раз в 20 мс.
    async fn new(name: &str, bot: Bot) -> Desk {
        let core = multicur_ledger_common::core(&bot, name, true).await;
        let (id, cur) = if bot.net == "base" { ("base_dex", "USDT") } else { ("ethereum_dex", "USDC") };
        for cex in ["bingx", "mexc"] {
            let at = || Scope::Venue(cex.into());
            set(&core, "venue.quote_list", at(), json!([bot.cash, cur])).await;
            set(&core, "venue.quote_k_manual", at(), json!(true)).await;
            set(&core, "venue.quote_k", at(), json!(["USDC 1"])).await;
        }
        arb::core::cash_rate_job::start(&core).await;
        let token = token(&core, &bot, cur);
        for (key, x) in [("dex.intermediate_tokens", json!([token.to_string()])), ("dex.intermediate_enabled", json!(true)), ("exec.dex_slippage_pct", json!("0.5")), ("venue.order_poll_ms", json!(20))] {
            set(&core, key, Scope::Venue(id.into()), x).await;
        }
        core.inner.cash_addr.write().unwrap().insert((Some(bot.chain()), cur.into()), token);
        let state = State {
            free: d("100"), price: d("0.999"), gas: d("0.0001"), approve: None, allows: VecDeque::new(), alone: true, acts: VecDeque::new(), sent: vec![], approved: 0, quoted: 0, row: None, remembers: true,
            row_at: None, last: None, reverted: None, down: false, blind: false, asked: 0, most: None, came: None, meanwhile: None, left: Arc::new(|_| Ok(LeftWallet::default())), lefts: vec![], account: Some("0xw"), seized: false,
        };
        let w = Wallet { id, cur, token, state: Arc::new(Mutex::new(state)), open: Arc::default() };
        core.inner.deps.gw.register(Arc::new(w.clone())).await;
        let mut kinds = core.inner.kinds.write().unwrap();
        if !kinds.iter().any(|(x, _)| x.0 == id) {
            kinds.push((v(id), VenueKind::Dex));
        }
        drop(kinds);
        Desk { core, w, bot }
    }

    /// База не принимает записи сделки a1, в которых есть `body`; пусто — снова принимает.
    async fn refuse(&self, body: &str) {
        let mut sql = "DROP TRIGGER IF EXISTS stop_770;".to_string();
        if !body.is_empty() {
            sql += &format!("CREATE TRIGGER stop_770 BEFORE INSERT ON core_state WHEN NEW.id = 'a1' AND NEW.body LIKE '%{body}%' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END;");
        }
        self.core.inner.deps.db.ledger().write(move |c| c.execute_batch(&sql)).await.unwrap();
    }

    fn spot(&self) -> Spot {
        Spot::from(&v(self.w.id))
    }

    /// Закрытая сделка: 100 второй валюты на кошельке ждут обмена; итог сделки — 10.
    fn sold(&self, step: Swap) -> Deal {
        let mut back = change(self.w.cur, self.bot.cash, "100", self.w.id, step);
        if let UsdtReturn::Converting { at, from, .. } = &mut back {
            (*at, *from) = (v(self.w.id), v(self.w.id));
        }
        let mut x = sold("a1", back);
        (x.dex_account, x.direction) = (Some(DexAccountId("w".into())), way(Some(self.bot.chain()), self.w.id, "mexc"));
        let cash = x.cash.as_mut().unwrap();
        cash.unit = self.bot.cash.into();
        let one = cash.k[0].clone();
        let k = |at: &str, cur: &str| arb::core::deal_cash::Rate { venue: v(at), cur: cur.into(), ..one.clone() };
        cash.k = [self.w.id, "mexc"].into_iter().flat_map(|at| [k(at, "USDC"), k(at, "USDT")]).collect();
        cash.main = vec![(v(self.w.id), self.bot.cash.into()), (v("mexc"), self.bot.cash.into())];
        x
    }

    async fn go(&self) {
        keep(&self.core, &[self.sold(ready())]).await;
        cash_swap::start(&self.core, "a1", &self.spot());
    }

    fn deal(&self) -> Deal {
        self.core.deals().into_iter().find(|x| x.id == "a1").unwrap()
    }

    fn back(&self) -> UsdtReturn {
        part(&self.deal(), &self.spot()).unwrap().clone()
    }

    fn step(&self) -> Swap {
        self.back().swap().unwrap().step
    }

    fn why(&self) -> String {
        match self.back().swap().map(|c| c.step) {
            Some(Swap::Ready { why: Some(w) } | Swap::Refused { why: w, .. } | Swap::Human { why: w, .. } | Swap::Sent { ask: Some(w), .. }) => w,
            _ => String::new(),
        }
    }

    async fn over(&self) {
        until("обмен", &self.core, || {
            self.named();
            self.back().swap().is_none()
        })
        .await;
    }

    /// Адрес валюты — в памяти ядра. USDT сети Base записанные справочники не называют, и пересборка составленный адрес убирает.
    fn named(&self) {
        self.core.inner.cash_addr.write().unwrap().insert((Some(self.bot.chain()), self.w.cur.into()), self.w.token);
    }

    /// Новый процесс на той же базе; прежний свои сделки больше не ведёт.
    async fn restart(self) -> Desk {
        self.core.inner.deals.lock().unwrap().clear();
        let core = Core::start(self.core.inner.deps.clone()).await;
        *core.inner.cash_addr.write().unwrap() = self.core.inner.cash_addr.read().unwrap().clone();
        *core.inner.kinds.write().unwrap() = self.core.inner.kinds.read().unwrap().clone();
        core.inner.swaps.pairs();
        Desk { core, ..self }
    }

    fn stopped(&self) -> bool {
        matches!(self.back().swap().map(|c| c.step), Some(Swap::Refused { wait: WaitFor::Person, .. }))
    }

    /// Другая сделка этого кошелька на таком шаге.
    async fn neighbour(&self, step: Step) -> Deal {
        let mut y = deal("b2", way(Some(self.bot.chain()), "mexc", self.w.id), vec![]);
        (y.step, y.qty) = (step, d("7"));
        keep(&self.core, std::slice::from_ref(&y)).await;
        y
    }
}

/// Ethereum: USDC → USDT, Base: USDT → USDC. Обмен один, ID — от сделки, часть вернулась, потерянное на обмене и газ — в затратах.
#[test]
fn both_ways_become_the_money_of_the_net() {
    big(async {
        for bot in [ETHEREUM, BASE] {
            let t = Desk::new(&format!("770-wallet-{}", bot.net), bot).await;
            t.go().await;
            t.over().await;
            let id = t.w.st().sent[0].deal_id.clone();
            assert_eq!((t.w.sent(), id.as_str(), t.w.st().approved), (1, "a1x1", 0), "{}", bot.net);
            let back = t.back();
            assert!(back.finished() && back.amount() == d("99.9") && back.cur() == Some(bot.cash), "{back:?}");
            until("итог", &t.core, || t.deal().result_usd == Some(d("10") - d("0.1") - d("0.0001") * Decimal::from(ETH))).await;
        }
    });
}

/// Разрешение, откат за газ, удачный обмен с чаевыми: затраты сделки — сумма всех транзакций, каждая один раз; итог дня изменился на столько же.
#[test]
fn every_transaction_is_paid_once() {
    big(async {
        let t = Desk::new("770-wallet-gas", ETHEREUM).await;
        t.w.st().approve = Some(d("0.00003"));
        t.w.act(&[Act::Revert("0.0002"), Act::Tip("0.00005", "0.00001")]);
        let day = || t.core.inner.risk.lock().unwrap().day.final_usd;
        let before = day();
        t.go().await;
        t.over().await;
        assert_eq!((t.w.sent(), t.w.st().approved), (2, 1));
        let ids: Vec<_> = t.w.st().sent.iter().map(|r| r.deal_id.clone()).collect();
        assert_eq!(ids, ["a1x1", "a1x2"], "у каждой попытки свой ID");
        // Разрешение, откат, обмен, чаевые, газ их перевода.
        let gas = d("0.00003") + d("0.0002") + d("0.0001") + d("0.00005") + d("0.00001");
        let cost = d("0.1") + gas * Decimal::from(ETH);
        until("итог", &t.core, || t.deal().result_usd == Some(d("10") - cost)).await;
        // Итог дня пишется следом за сделкой.
        until("итог дня", &t.core, || day() - before == -cost).await;
        a_while().await;
        assert_eq!(day() - before, -cost, "итог дня второй раз не вычтен");
        assert!(t.deal().uncounted.is_empty(), "{:?}", t.deal().uncounted);
    });
}

/// Два отката подряд, оба за газ: дальше бот сам не шлёт — и после перезапуска. Человек знает, деньги держатся в прежней валюте.
#[test]
fn second_burnt_gas_stops_the_bot() {
    big(async {
        let t = Desk::new("770-wallet-burnt", ETHEREUM).await;
        t.w.act(&[Act::Revert("0.0002"), Act::Miss, Act::Revert("0.0002")]);
        t.go().await;
        until("стоп", &t.core, || t.stopped()).await;
        t.core.secrets_changed();
        t.core.inner.swaps.pairs();
        cash_swap::start(&t.core, "a1", &t.spot());
        cash_swap::resume(&t.core);
        a_while().await;
        assert_eq!((t.w.sent(), calls(&t.core).await.0), (3, 1));
        assert!(t.back().human().is_some());
        assert_eq!(held(&t.core, &v(t.w.id), None, t.w.cur).amount, d("100"));
    });
}

/// Перезапуск счёта не обнуляет: и когда он пришёлся на вторую попытку, и когда после первого отката обмен ждал занятый кошелёк.
#[test]
fn restart_keeps_the_count_of_burnt_gas() {
    big(async {
        let t = Desk::new("770-wallet-burnt-sent", ETHEREUM).await;
        t.w.act(&[Act::Revert("0.0002"), Act::Lost(false)]);
        t.go().await;
        until("вторая", &t.core, || t.w.sent() == 2 && t.w.st().asked > 0).await;
        t.w.st().reverted = Some("0.0002");
        let t = t.restart().await;
        until("стоп", &t.core, || t.stopped()).await;
        a_while().await;
        assert_eq!(t.w.sent(), 2);

        let t = Desk::new("770-wallet-burnt-busy", ETHEREUM).await;
        t.w.act(&[Act::Revert("0.0002"), Act::Revert("0.0002")]);
        set(&t.core, "venue.order_poll_ms", Scope::Venue(t.w.id.into()), json!(300)).await;
        t.go().await;
        until("первая", &t.core, || matches!(t.back().swap().map(|c| c.step), Some(Swap::Refused { wait: WaitFor::Gas, .. }))).await;
        let mut y = t.neighbour(Step::Selling).await;
        until("ждёт", &t.core, || t.why().contains("занят сделкой")).await;
        let t = t.restart().await;
        y.step = Step::Closed;
        keep(&t.core, &[y]).await;
        until("стоп", &t.core, || t.stopped()).await;
        assert_eq!(t.w.sent(), 2);
    });
}

/// Обмен в блоке, а база не приняла запись трат (или итога — она одна): после перезапуска обмен найден, и каждая трата списана один раз.
#[test]
fn costs_survive_a_break_once() {
    big(async {
        let cost = |extra: &str| d("0.1") + (d("0.0001") + d(extra)) * Decimal::from(ETH);
        // Траты в базу не легли: итог без них — тоже.
        let t = Desk::new("770-wallet-costs-lost", ETHEREUM).await;
        t.w.act(&[Act::Tip("0.00005", "0.00001")]);
        keep(&t.core, &[t.sold(ready())]).await;
        t.refuse("\"regular\"").await;
        cash_swap::start(&t.core, "a1", &t.spot());
        until("обмен", &t.core, || t.back().swap().is_none() && t.deal().result_usd == Some(d("10") - cost("0.00006"))).await;
        let r = { let s = t.w.st(); s.last.clone().unwrap() };
        t.w.st().row = Some((r.request.clone(), PendingRef { venue_ref: Some("0x1".into()), nonce: Some(1), ..PendingRef::default() }, Some(r)));
        a_while().await;
        // Процесс упал раньше, чем база снова пишет: живой дописал бы итог сам (commit_sure).
        t.core.inner.deals.lock().unwrap().clear();
        t.refuse("").await;
        // Кошелёк пока не отвечает: новый процесс не успеет найти обмен раньше проверки.
        t.w.st().down = true;
        let t = t.restart().await;
        assert!(t.back().swap().is_some(), "в базе — отправленный обмен без итога");
        t.w.st().down = false;
        t.over().await;
        until("итог", &t.core, || t.deal().result_usd == Some(d("10") - cost("0.00006"))).await;

        // Траты записаны, шаг — нет: откат нашли второй раз.
        let t = Desk::new("770-wallet-costs-twice", ETHEREUM).await;
        t.w.act(&[Act::Lost(false)]);
        t.go().await;
        until("отправлен", &t.core, || t.w.st().asked > 0).await;
        {
            let mut deals = t.core.inner.deals.lock().unwrap();
            arb::core::channel_cost_recovery::charged(deals.get_mut("a1").unwrap(), alloy_primitives::B256::with_last_byte(1), true, d("0.0002"));
        }
        t.w.st().reverted = Some("0.0002");
        until("откат", &t.core, || t.w.sent() == 2).await;
        t.over().await;
        until("итог", &t.core, || t.deal().result_usd == Some(d("10") - cost("0"))).await;
    });
}

/// Хеша в ошибке нет: живой процесс ждёт паузу, прежде чем спросить кошелёк, — строка попыток ложится не сразу, и человека зря не зовут.
#[test]
fn fresh_row_is_waited_for() {
    big(async {
        let t = Desk::new("770-wallet-bare", ETHEREUM).await;
        t.w.act(&[Act::Bare]);
        t.go().await;
        t.over().await;
        assert_eq!((t.w.sent(), calls(&t.core).await.0), (1, 0));
    });
}

/// Спросить некого — кошелёк не готов или площадки нет в реестре: об отправленном обмене узнаёт человек, у неотправленного причина на экране. Вернулась — обмен идёт сам.
#[test]
fn missing_wallet_is_told() {
    big(async {
        let t = Desk::new("770-wallet-down", ETHEREUM).await;
        t.w.act(&[Act::Hang]);
        t.go().await;
        until("отправлен", &t.core, || t.w.sent() == 1 && matches!(t.step(), Swap::Sent { .. })).await;
        t.w.st().down = true;
        let t = t.restart().await;
        until("человек", &t.core, || t.why().contains("об ордере не спросить")).await;
        t.w.st().down = false;
        t.over().await;
        assert_eq!(t.w.sent(), 1);

        // Площадки нет в реестре, а обмен отправил прежний процесс.
        let t = Desk::new("770-wallet-gone", ETHEREUM).await;
        let asset = Asset { chain: Some(ETHEREUM.chain()), ticker: t.w.cur.into(), contract: Some(t.w.token) };
        let req = TradeRequest {
            venue: v(t.w.id), asset, side: Side::Sell, qty: d("100"), worst_price: OwnPx::for_test(d("0.99")), deal_id: "a1x1".into(), route: None, exit_position: false,
            remeasure: None, cash: Cash::Base, client_id: Some("a1x1".into()),
        };
        let r = t.w.filled(&req, None);
        t.w.st().row = Some((req.clone(), PendingRef { venue_ref: Some("0x1".into()), nonce: Some(1), ..PendingRef::default() }, Some(r)));
        let step = Swap::Sent {
            req: Box::new(req), pending: Box::default(), order_id: None, expect: d("99"), at: chrono::Utc::now(), window_ms: None, account: None, ask: None,
        };
        let kinds = t.core.inner.kinds.read().unwrap().clone();
        t.core.inner.kinds.write().unwrap().retain(|(v, _)| v.0 != t.w.id);
        keep(&t.core, &[t.sold(step)]).await;
        cash_swap::resume(&t.core);
        until("человек", &t.core, || t.why().contains("нет в реестре")).await;
        *t.core.inner.kinds.write().unwrap() = kinds;
        t.over().await;
        assert_eq!(t.w.sent(), 0);

        let t = Desk::new("770-wallet-nowhere", ETHEREUM).await;
        let kinds = t.core.inner.kinds.read().unwrap().clone();
        t.core.inner.kinds.write().unwrap().retain(|(v, _)| v.0 != t.w.id);
        t.go().await;
        until("причина", &t.core, || t.why().contains("нет в реестре")).await;
        *t.core.inner.kinds.write().unwrap() = kinds;
        t.over().await;
    });
}

/// Отдельное разрешение откатилось: его газ — в затратах сделки, второй откат подряд — стоп. Вошло, а блока узел не дождался: газ в затратах, но это не срыв.
#[test]
fn reverted_approve_is_paid_and_counted() {
    big(async {
        let gas = |all: &str| d("10") - d(all) * Decimal::from(ETH);
        let t = Desk::new("770-wallet-approve-stop", ETHEREUM).await;
        t.w.st().approve = Some(d("0.00003"));
        t.w.st().allows = [Allow::Revert("0.00004"), Allow::Revert("0.00005")].into();
        t.go().await;
        until("стоп", &t.core, || t.stopped()).await;
        a_while().await;
        assert_eq!((t.w.sent(), t.w.st().approved), (0, 2));
        assert_eq!((t.deal().result_usd, calls(&t.core).await.0), (Some(gas("0.00009")), 1));

        let t = Desk::new("770-wallet-approve-unseen", ETHEREUM).await;
        t.w.st().approve = Some(d("0.00003"));
        t.w.st().allows = [Allow::Unseen("0.00003")].into();
        t.w.act(&[Act::Revert("0.0002")]);
        t.go().await;
        t.over().await;
        assert_eq!((t.w.sent(), t.w.st().approved), (2, 1), "первый откат обмена — не второй подряд");
        until("итог", &t.core, || t.deal().result_usd == Some(gas("0.00033") - d("0.1"))).await;
    });
}

/// Разрешение вошло, а газа площадка не назвала, или исход его неизвестен: сделка помечена «итог неточный», обмен идёт дальше.
#[test]
fn unnamed_gas_of_approve_is_marked() {
    big(async {
        for allow in [Allow::Free, Allow::Lost] {
            let t = Desk::new(&format!("770-wallet-unnamed-{allow:?}"), ETHEREUM).await;
            t.w.st().approve = Some(d("0.00003"));
            t.w.st().allows = [allow].into();
            t.go().await;
            t.over().await;
            let marks = t.deal().uncounted;
            assert!(marks.len() == 1 && marks[0].contains("газ разрешения"), "{allow:?}: {marks:?}");
            assert_eq!((t.w.sent(), calls(&t.core).await.0), (1, 0));
        }
    });
}

/// Разрешение вошло внутри обмена, а исход обмена неизвестен: газ разрешения списан сразу и один раз; потом найден и сам обмен.
#[test]
fn approve_inside_a_lost_swap_is_paid_once() {
    big(async {
        let t = Desk::new("770-wallet-approve-lost", ETHEREUM).await;
        t.w.st().alone = false;
        t.w.st().approve = Some(d("0.00003"));
        t.w.act(&[Act::Approved("0.00003")]);
        t.go().await;
        t.over().await;
        assert_eq!((t.w.sent(), t.w.st().approved), (1, 0));
        until("итог", &t.core, || t.deal().result_usd == Some(d("10") - d("0.1") - (d("0.00003") + d("0.0001")) * Decimal::from(ETH))).await;
    });
}

/// Выброшена сетью, остаток на месте — бесплатный срыв, новая попытка. Остатка меньше или он не прочитан — исход неизвестен: поиск и человек, второй транзакции нет.
#[test]
fn dropped_transaction_is_believed_only_with_the_balance() {
    big(async {
        let t = Desk::new("770-wallet-dropped", ETHEREUM).await;
        t.w.act(&[Act::Dropped(Gone::Nothing), Act::Dropped(Gone::Nothing), Act::Dropped(Gone::Nothing)]);
        t.go().await;
        t.over().await;
        assert_eq!((t.w.sent(), calls(&t.core).await.0), (4, 0));
        for gone in [Gone::All, Gone::Unread] {
            let t = Desk::new(&format!("770-wallet-dropped-{gone:?}"), ETHEREUM).await;
            t.w.act(&[Act::Dropped(gone)]);
            t.go().await;
            until("человек", &t.core, || matches!(t.step(), Swap::Sent { ask: Some(_), .. })).await;
            a_while().await;
            assert_eq!(t.w.sent(), 1, "{gone:?}");
        }
    });
}

/// Отмена заняла nonce и стоила газа: он списан один раз, а сама отмена — оплаченный срыв.
#[test]
fn paid_cancel_counts_as_burnt() {
    big(async {
        let t = Desk::new("770-wallet-cancel", ETHEREUM).await;
        t.w.act(&[Act::Cancelled("0.0003"), Act::Cancelled("0.0004")]);
        t.go().await;
        until("стоп", &t.core, || t.stopped()).await;
        assert_eq!((t.w.sent(), t.deal().result_usd), (2, Some(d("10") - d("0.0007") * Decimal::from(ETH))));
    });
}

/// Бот стоит, решает человек. Перезапуск без площадки, площадка вернулась — сам он не продолжает.
#[test]
fn stop_survives_a_missing_exchange() {
    big(async {
        let t = Desk::new("770-wallet-stop-gone", ETHEREUM).await;
        t.w.act(&[Act::Revert("0.0002"), Act::Revert("0.0002")]);
        t.go().await;
        until("стоп", &t.core, || t.stopped()).await;
        a_while().await;
        let kinds = t.core.inner.kinds.read().unwrap().clone();
        t.core.inner.kinds.write().unwrap().retain(|(v, _)| v.0 != t.w.id);
        cash_swap::resume(&t.core);
        a_while().await;
        assert!(t.stopped(), "{}", t.why());
        *t.core.inner.kinds.write().unwrap() = kinds;
        cash_swap::resume(&t.core);
        a_while().await;
        assert!(t.stopped() && t.w.sent() == 2);
    });
}

/// Человек забрал часть, пока шла транзакция: её итог к сделке не применяется, новой нет.
#[test]
fn part_taken_by_the_person_is_left_alone() {
    big(async {
        let t = Desk::new("770-wallet-taken", ETHEREUM).await;
        t.w.act(&[Act::Hang]);
        t.go().await;
        until("отправлен", &t.core, || t.w.sent() == 1 && matches!(t.step(), Swap::Sent { .. })).await;
        let by = UsdtReturn::by_hand(d("100"), t.spot(), v("mexc"), "тест".into(), None);
        arb::core::cash_return_state::set(&t.core, "a1", by.clone(), "").await;
        t.w.open.notify_one();
        a_while().await;
        assert!(t.back().finished() && t.back().amount() == d("100") && t.w.sent() == 1, "{:?}", t.back());
    });
}

/// База не приняла запись ID — транзакции нет. Приняла — обмен прошёл.
#[test]
fn unsaved_id_is_not_sent() {
    big(async {
        let t = Desk::new("770-wallet-base", ETHEREUM).await;
        keep(&t.core, &[t.sold(ready())]).await;
        t.refuse("\"is\":\"sent\"").await;
        cash_swap::start(&t.core, "a1", &t.spot());
        until("причина", &t.core, || t.why().contains("не записан в базу")).await;
        a_while().await;
        assert_eq!(t.w.sent(), 0);
        t.refuse("").await;
        t.over().await;
        assert_eq!(t.w.sent(), 1);
    });
}

/// Допуск цены — площадки, а не кругов DEX ↔ DEX.
#[test]
fn uses_market_settings_not_circles() {
    big(async {
        let t = Desk::new("770-wallet-market", ETHEREUM).await;
        let circles = arb::settings::venue_dir::DirKind::DexDex.key().to_string();
        set(&t.core, "exec.dex_slippage_pct", Scope::VenueDir(circles), json!("3")).await;
        t.go().await;
        t.over().await;
        assert_eq!(t.w.st().sent[0].worst_price, OwnPx::for_test(d("0.999") * d("0.995")));
    });
}

/// Копилка выручки кругов лежит на том же кошельке в той же валюте: обмен её не продаёт — ни ждущую, ни ту, чей обмен уже идёт; её запись и кошельки кругов прежние.
#[test]
fn pot_and_circle_wallets_untouched() {
    big(async {
        for (free, started, gave) in [("125", false, "100"), ("110", false, "85"), ("110", true, "85")] {
            let t = Desk::new(&format!("770-wallet-pot-{free}-{started}"), ETHEREUM).await;
            t.w.st().free = d(free);
            let base = Asset { chain: Some(ETHEREUM.chain()), ticker: t.w.cur.into(), contract: Some(t.w.token) };
            let mut circle = deal("круг", Direction { asset: base.clone(), buy_on: v(t.w.id), sell_on: v(t.w.id), buy_cash: Cash::Base, sell_cash: Cash::Base }, vec![]);
            circle.at = v(t.w.id);
            pots::credit(&t.core, &circle, d("25"), d("25"), d("0.001"));
            if started {
                pots::start(&t.core, &pots::key(&v(t.w.id), "w", &base), "обмен-кругов", d("25")).unwrap();
            }
            let circles = || (serde_json::to_string(&pots::of_venue(&t.core, &v(t.w.id))).unwrap(), arb::core::cycle_wallets::list(&t.core, &v(t.w.id)));
            let before = circles();
            assert!(before.0.contains("25"), "{}", before.0);
            t.go().await;
            t.over().await;
            assert_eq!(circles(), before);
            assert_eq!((t.w.sent(), t.w.st().sent[0].qty, t.core.deals().len()), (1, d(gave), 1), "{free} {started}");
        }
        // Своих денег на кошельке нет, только выручка кругов: обмена нет, на экране — чья она.
        let t = Desk::new("770-wallet-pot-only", ETHEREUM).await;
        t.w.st().free = d("25");
        let base = Asset { chain: Some(ETHEREUM.chain()), ticker: t.w.cur.into(), contract: Some(t.w.token) };
        let circle = deal("круг", Direction { asset: base, buy_on: v(t.w.id), sell_on: v(t.w.id), buy_cash: Cash::Base, sell_cash: Cash::Base }, vec![]);
        pots::credit(&t.core, &circle, d("25"), d("25"), d("0.001"));
        t.go().await;
        until("причина", &t.core, || t.why().contains("ещё 25 на нём — выручка кругов")).await;
        a_while().await;
        assert_eq!(t.w.sent(), 0);
    });
}

/// Попытки, не стоившие газа, не считаются: бот пробует, пока обмен не пройдёт. Один откат за газ — тоже не стоп.
#[test]
fn free_failures_are_repeated() {
    big(async {
        let t = Desk::new("770-wallet-free", ETHEREUM).await;
        t.w.act(&[Act::Miss, Act::Miss, Act::Revert("0.0002"), Act::Miss]);
        t.go().await;
        t.over().await;
        assert_eq!((t.w.sent(), calls(&t.core).await.0), (5, 0));
        assert!(t.w.st().quoted >= 5, "котировка каждый раз новая");
    });
}

/// Исход неизвестен: второй транзакции нет, сколько бы ни ждали; квитанция нашлась — итог принят.
#[test]
fn unknown_outcome_is_only_searched() {
    big(async {
        let t = Desk::new("770-wallet-lost", ETHEREUM).await;
        t.w.act(&[Act::Lost(false)]);
        t.go().await;
        until("человек", &t.core, || matches!(t.step(), Swap::Sent { ask: Some(_), .. })).await;
        a_while().await;
        assert!(t.w.sent() == 1 && t.w.st().asked > 3);
        let req = t.w.st().sent[0].clone();
        let r = t.w.filled(&req, None);
        t.w.st().row.as_mut().unwrap().2 = Some(r);
        t.over().await;
        assert_eq!((t.w.sent(), t.back().amount()), (1, d("99.9")));
    });
}

/// Перезапуск, пока транзакция шла: строка попыток есть — обмен найден. Строки нет — это не «не отправляли»: человек, нового обмена нет, а поиск идёт.
#[test]
fn restart_trusts_only_the_row() {
    big(async {
        for remembers in [true, false] {
            let t = Desk::new(&format!("770-wallet-restart-{remembers}"), ETHEREUM).await;
            t.w.act(&[Act::Hang]);
            t.w.st().remembers = remembers;
            t.go().await;
            until("отправлен", &t.core, || t.w.sent() == 1 && matches!(t.step(), Swap::Sent { .. })).await;
            let next = Core::start(t.core.inner.deps.clone()).await;
            t.core.inner.deals.lock().unwrap().clear();
            let back = || part(&next.deals().into_iter().find(|x| x.id == "a1").unwrap(), &t.spot()).unwrap().clone();
            if !remembers {
                until("человек", &next, || back().human().is_some_and(|h| h.why.contains("не помнит"))).await;
                a_while().await;
                assert_eq!(t.w.sent(), 1, "нового обмена нет");
                t.w.st().remembers = true;
            }
            until("обмен", &next, || back().swap().is_none()).await;
            assert_eq!((t.w.sent(), back().amount()), (1, d("99.9")));
        }
    });
}

/// Газ больше того, что даст обмен: его нет, человеку сказано один раз, деньги держатся. Газ подешевел — обмен прошёл.
#[test]
fn small_sum_stays() {
    big(async {
        let t = Desk::new("770-wallet-small", ETHEREUM).await;
        t.w.st().gas = d("0.04");
        t.go().await;
        until("мало", &t.core, || t.why().contains("газ и чаевые")).await;
        for _ in 0..3 {
            t.core.inner.swaps.pairs();
            t.w.st().gas += d("0.001");
            a_while().await;
        }
        assert_eq!((t.w.sent(), calls(&t.core).await.0), (0, 1), "{}", t.why());
        assert_eq!(held(&t.core, &v(t.w.id), None, t.w.cur).amount, d("100"));
        t.w.st().gas = d("0.0001");
        t.core.inner.swaps.pairs();
        t.over().await;
    });
}

/// Кошелёк нужен сделке: покупка, перевод, продажа — обмен ждёт. Сделка закончилась, новой нет — обмен идёт. Застрявшая и ждущая человека не мешают.
#[test]
fn deals_of_the_wallet_go_first() {
    big(async {
        for step in [Step::Buying, Step::Transfer, Step::Selling] {
            let t = Desk::new(&format!("770-wallet-busy-{step:?}"), ETHEREUM).await;
            let mut y = t.neighbour(step).await;
            t.go().await;
            until("ждёт", &t.core, || t.why().contains("занят сделкой")).await;
            a_while().await;
            assert_eq!((t.w.sent(), t.w.st().quoted), (0, 0), "{step:?}: и котировки не спрашивали");
            y.step = Step::Closed;
            keep(&t.core, &[y]).await;
            t.over().await;
        }
        for step in [Step::Stuck, Step::WaitingHuman, Step::Halted] {
            let t = Desk::new(&format!("770-wallet-idle-{step:?}"), ETHEREUM).await;
            t.neighbour(step).await;
            t.go().await;
            t.over().await;
        }
    });
}

/// Сделка пришла, пока шло разрешение: обмен уступает — транзакции подряд не идут.
#[test]
fn deal_comes_between_approve_and_swap() {
    big(async {
        let t = Desk::new("770-wallet-between", ETHEREUM).await;
        t.w.st().approve = Some(d("0.00003"));
        // Разрешение дано, а кошелёк уже занят: первой котировке — сделка в пути.
        let (core, w) = (t.core.clone(), t.w.clone());
        let y = deal("b2", way(Some(t.bot.chain()), "mexc", t.w.id), vec![]);
        let come = tokio::spawn(async move {
            while w.st().approved == 0 {
                tokio::task::yield_now().await;
            }
            let mut y = y;
            y.step = Step::Buying;
            core.inner.deals.lock().unwrap().insert(y.id.clone(), y.clone());
            y
        });
        t.go().await;
        let mut y = come.await.unwrap();
        a_while().await;
        assert_eq!((t.w.sent(), t.w.st().approved), (0, 1), "{}", t.why());
        y.step = Step::Closed;
        keep(&t.core, &[y]).await;
        t.over().await;
        assert_eq!(t.w.st().approved, 1);
    });
}

/// На кошельке 110, из них 30 — возврат другой сделки в той же валюте: обмен отдаёт только своё, 80. Больше своего на кошельке нет — обмен закончен, 20 записаны остатком.
#[test]
fn money_of_another_return_is_not_sold() {
    big(async {
        let t = Desk::new("770-wallet-others", ETHEREUM).await;
        t.w.st().free = d("110");
        let other = deal("b2", way(Some(t.bot.chain()), "mexc", t.w.id), vec![multicur_money_common::retrying(t.w.id, "mexc", "30", Some(t.w.cur))]);
        keep(&t.core, &[other]).await;
        t.go().await;
        t.over().await;
        let sold: Vec<_> = t.w.st().sent.iter().map(|r| r.qty).collect();
        assert_eq!(sold, [d("80")], "чужие 30 на месте");
        assert_eq!(t.w.st().free, d("30"));
        let UsdtReturn::Done { rest, .. } = t.back() else { panic!("{:?}", t.back()) };
        assert_eq!(rest, Some((t.w.cur.to_string(), d("20"))));
    });
}

/// Три попытки подряд — три разных ID: по прежнему нашли бы прежнюю транзакцию.
#[test]
fn every_attempt_has_its_own_id() {
    big(async {
        let t = Desk::new("770-wallet-ids", ETHEREUM).await;
        t.w.act(&[Act::Miss, Act::Miss]);
        t.go().await;
        t.over().await;
        let ids: Vec<_> = t.w.st().sent.iter().map(|r| (r.deal_id.clone(), r.client_id.clone().unwrap_or_default())).collect();
        assert_eq!(ids, ["a1x1", "a1x2", "a1x3"].map(|x| (x.to_string(), x.to_string())));
    });
}

/// Кошелёк освободился: обмен будит запись сделки, а не пауза опроса — здесь она минута.
#[test]
fn free_wallet_wakes_the_swap() {
    big(async {
        let t = Desk::new("770-wallet-wakes", ETHEREUM).await;
        set(&t.core, "venue.order_poll_ms", Scope::Venue(t.w.id.into()), json!(60_000)).await;
        let mut y = t.neighbour(Step::Selling).await;
        t.go().await;
        until("ждёт", &t.core, || t.why().contains("занят сделкой")).await;
        a_while().await;
        assert_eq!(t.w.sent(), 0);
        y.step = Step::Closed;
        keep(&t.core, &[y]).await;
        t.over().await;
        assert_eq!(t.w.sent(), 1);
    });
}

/// Обмен частями: откат за газ — вошло 40 — откат — вошло 40 — счёт откатов каждый раз с начала, бот продолжает. Два отката подряд — стоит и зовёт человека.
#[test]
fn landed_part_resets_the_count_of_burnt_gas() {
    big(async {
        let t = Desk::new("770-wallet-reset", ETHEREUM).await;
        t.w.st().most = Some(d("40"));
        let landed = Act::Tip("0.00001", "0.00001");
        t.w.act(&[Act::Revert("0.0001"), landed, Act::Revert("0.0001"), landed]);
        t.w.act(&[Act::Revert("0.0001"), Act::Revert("0.0001")]);
        let gas = Arc::new(Mutex::new(vec![]));
        t.go().await;
        until("стоп", &t.core, || {
            // Шаг после каждой отправки: до пятой человека не зовут.
            let row = (t.w.sent(), t.stopped());
            let mut seen = gas.lock().unwrap();
            if seen.last() != Some(&row) {
                seen.push(row);
            }
            row.1
        })
        .await;
        a_while().await;
        let c = t.back().swap().unwrap();
        assert_eq!((t.w.sent(), c.given, c.burnt), (6, d("80"), 2), "{:?}", gas.lock().unwrap());
        assert_eq!(calls(&t.core).await.0, 1, "человека позвали один раз");
    });
}

/// Сделка заняла кошелёк, пока считалась котировка: ни разрешения, ни обмена; ID не выдан и не записан — в базу и обратно запись не ходит. Кошелёк свободен — обмен с первым ID.
#[test]
fn wallet_taken_while_the_price_is_asked() {
    big(async {
        for approve in [None, Some(d("0.00003"))] {
            let t = Desk::new(&format!("770-wallet-price-{}", approve.is_some()), ETHEREUM).await;
            let mut y = deal("b2", way(Some(t.bot.chain()), "mexc", t.w.id), vec![]);
            y.step = Step::Buying;
            let (core, x) = (t.core.clone(), y.clone());
            {
                let mut s = t.w.st();
                s.approve = approve;
                s.meanwhile = Some(Box::new(move || { core.inner.deals.lock().unwrap().insert(x.id.clone(), x); }));
            }
            t.go().await;
            until("ждёт", &t.core, || t.why().contains("занят сделкой")).await;
            a_while().await;
            let (sent, approved) = (t.w.sent(), t.w.st().approved);
            assert_eq!((sent, approved, t.back().swap().unwrap().n), (0, 0, 0), "ни разрешения, ни ID: {approve:?}");
            y.step = Step::Closed;
            keep(&t.core, &[y]).await;
            t.over().await;
            let s = t.w.st();
            assert_eq!((s.approved, s.sent[0].deal_id.as_str()), (usize::from(approve.is_some()), "a1x1"));
        }
    });
}

/// Кошелёк заняли, пока база писала ID обмена: сделка в покупке или чужая транзакция. Транзакции нет, шаг снова свободен и причина названа, ожидаемого резерв не держит;
/// кошелёк освободился — обмен идёт с новым ID, записанный не повторяется.
#[test]
fn wallet_taken_while_the_id_is_written() {
    big(async {
        for by_deal in [true, false] {
            let t = Desk::new(&format!("770-wallet-late-{by_deal}"), ETHEREUM).await;
            let queue = |state: WalletQueueState| {
                let q = WalletQueue { venue: v(t.w.id), account: Some(DexAccountId("w".into())), state, nonce_taken: None, note: None, overdue: false, stall: None, resolved: None };
                t.core.inner.market.write().unwrap().apply(MarketEvent::WalletQueue(q));
            };
            keep(&t.core, &[t.sold(ready())]).await;
            // Писатель базы стоит на чужой записи: запись ID ждёт за ней.
            let (open, wait) = std::sync::mpsc::channel::<()>();
            let db = t.core.inner.deps.db.clone();
            let held_up = tokio::spawn(async move { db.ledger().write(move |_| { let _ = wait.recv(); Ok(()) }).await });
            cash_swap::start(&t.core, "a1", &t.spot());
            until("ID пишется", &t.core, || matches!(t.step(), Swap::Sent { .. })).await;
            let Swap::Sent { req, .. } = t.step() else { panic!("{:?}", t.back()) };
            let mut y = deal("b2", way(Some(t.bot.chain()), "mexc", t.w.id), vec![]);
            y.step = Step::Buying;
            if by_deal {
                t.core.inner.deals.lock().unwrap().insert(y.id.clone(), y.clone());
            } else {
                queue(WalletQueueState::Busy { nonce: 1, hash: Default::default(), since: chrono::Utc::now() });
            }
            assert_eq!(t.w.sent(), 0, "база ещё не ответила");
            open.send(()).unwrap();
            held_up.await.unwrap().unwrap();
            let why = if by_deal { "занят сделкой" } else { "другой транзакцией" };
            until("уступил", &t.core, || matches!(t.step(), Swap::Ready { why: Some(w) } if w.contains(why))).await;
            a_while().await;
            assert_eq!(t.w.sent(), 0, "{why}");
            let holds = |cur: &str| held(&t.core, &v(t.w.id), None, cur).amount;
            assert_eq!((holds(t.w.cur), holds(t.bot.cash)), (d("100"), d("0")), "{why}: ожидаемого больше нет");
            y.step = Step::Closed;
            if by_deal {
                keep(&t.core, &[y]).await;
            } else {
                queue(WalletQueueState::Free);
            }
            t.over().await;
            let ids: Vec<String> = t.w.st().sent.iter().map(|r| r.deal_id.clone()).collect();
            assert!(ids.len() == 1 && ids[0] != req.deal_id, "{ids:?} после {}", req.deal_id);
        }
    });
}

/// Очередь кошелька занята или стоит — обмен ждёт.
#[test]
fn queue_of_the_wallet_is_respected() {
    big(async {
        let t = Desk::new("770-wallet-queue", ETHEREUM).await;
        let queue = |state: WalletQueueState| {
            let q = WalletQueue { venue: v(t.w.id), account: Some(DexAccountId("w".into())), state, nonce_taken: None, note: None, overdue: false, stall: None, resolved: None };
            t.core.inner.market.write().unwrap().apply(MarketEvent::WalletQueue(q));
        };
        let now = chrono::Utc::now();
        queue(WalletQueueState::Halted { reason: "составлено".into(), nonce: None, hash: None, since: now });
        t.go().await;
        until("стоит", &t.core, || t.why().contains("остановлена")).await;
        queue(WalletQueueState::Busy { nonce: 1, hash: Default::default(), since: now });
        until("занята", &t.core, || t.why().contains("другой транзакцией")).await;
        assert_eq!(t.w.sent(), 0);
        queue(WalletQueueState::Free);
        t.over().await;
    });
}

/// На кошельке 100, из них 7 — монета открытой сделки: меняется только своё. Монета продана — доменяли остальное.
#[test]
fn coins_of_open_deals_are_not_touched() {
    big(async {
        let t = Desk::new("770-wallet-coins", ETHEREUM).await;
        let mut y = deal("b2", way(Some(t.bot.chain()), "mexc", t.w.id), vec![]);
        (y.step, y.qty, y.at, y.dex_account) = (Step::WaitingHuman, d("7"), v(t.w.id), Some(DexAccountId("w".into())));
        y.direction.asset.contract = Some(t.w.token);
        keep(&t.core, &[y]).await;
        t.go().await;
        until("первый", &t.core, || t.w.sent() == 1).await;
        t.over().await;
        assert_eq!((t.w.sent(), t.w.st().sent[0].qty), (1, d("93")));
        assert_eq!(t.w.st().free, d("7"));
    });
}

/// Валюта не в промежуточных монетах сети: пулов её нет — причина на экране, обмена нет; добавили — прошёл.
#[test]
fn unknown_token_is_explained() {
    big(async {
        let t = Desk::new("770-wallet-mids", ETHEREUM).await;
        set(&t.core, "dex.intermediate_enabled", Scope::Venue(t.w.id.into()), json!(false)).await;
        t.go().await;
        until("причина", &t.core, || t.why().contains("промежуточные монеты")).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(t.w.sent(), 0);
        set(&t.core, "dex.intermediate_enabled", Scope::Venue(t.w.id.into()), json!(true)).await;
        t.over().await;
    });
}

/// Продано на MEXC за USDC, домой — на кошелёк Ethereum, куплено за USDT: вывод USDC, приход на кошелёк, обмен на нём, часть вернулась; затраты перевода и обмена — по разу.
/// Маршрут — из плана или найден при закрытии, и у общего возврата группы тоже: он готовится на копии сделки.
#[test]
fn revenue_comes_to_the_wallet_and_is_swapped_there() {
    use arb::core::deal_cash::{Back, Goes, SwapPlan};
    big(async {
        for (planned, group) in [(true, false), (false, false), (false, true)] {
            let t = Desk::new(&format!("770-wallet-home-{planned}-{group}"), ETHEREUM).await;
            for (key, x) in [("usdt_return.mode", json!("per_trade")), ("venue.networks_stale_s", json!(60_000))] {
                let at = if key.starts_with("venue") { Scope::Venue("mexc".into()) } else { Scope::Global };
                set(&t.core, key, at, x).await;
            }
            for (key, x) in [("venue.bsc_network", json!("ERC20")), ("venue.status_poll_ms", json!(20))] {
                set(&t.core, key, Scope::Venue(t.w.id.into()), x).await;
            }
            let tills = multicur_way_common::Tills::default();
            t.core.inner.deps.gw.register(Arc::new(tills.till("mexc", VenueKind::Cex))).await;
            tills.put("mexc", "USDC", "100");
            (t.w.st().free, t.w.st().came) = (d("0"), Some(d("99")));
            let mut x = t.sold(ready());
            (x.usdt_return, x.step, x.at) = (None, Step::Selling, v("mexc"));
            let cash = x.cash.as_mut().unwrap();
            let after = SwapPlan { at: v(t.w.id), give: "USDC".into(), take: "USDT".into(), base: "USDC".into(), buy: false };
            let asset = Asset { ticker: "USDC".into(), chain: Some(t.bot.chain()), contract: Some(t.w.token) };
            (cash.buy, cash.sell, cash.goes) = ("USDT".into(), "USDC".into(), Some(Goes::Route));
            cash.back = Some(Back { cur: "USDC".into(), asset, net: "ETH".into(), before: None, after: Some(after) });
            if !planned {
                // USDT с MEXC не вывести: остаётся вывод самой USDC и обмен дома.
                (cash.goes, cash.back) = (Some(Goes::Straight), None);
                for i in t.core.inner.networks.write().unwrap().get_mut(&v("mexc")).map(Arc::make_mut).unwrap().iter_mut() {
                    (i.updated_at, i.withdraw_enabled) = (chrono::Utc::now(), i.withdraw_enabled && i.asset.ticker != "USDT");
                }
            }
            if group {
                x.group = Some(Box::new(arb::core::deal_group::DealGroup::new("a1")));
            }
            x.cash_parts.clear();
            // Обычная продажа на площадке плана: иначе сделка вышла бы из группы и вернулась сама.
            x.sells = vec![multicur_ledger_common::fill("mexc", &x.direction.asset, Cash::Named("USDC".into()), Side::Sell, "1", "100", &[])];
            arb::core::proceeds_ledger::add(&t.core, &mut x, &v("mexc"), &Cash::Named("USDC".into()), d("100")).await;
            arb::core::ledger::save(&t.core, &x).await;
            arb::core::ledger::finish(&t.core, &mut x, Step::Closed, "продано").await;
            let state = || part(&t.deal(), &Spot::from(&v("mexc"))).cloned();
            assert_eq!(t.deal().timeline.iter().any(|(_, t)| t.contains("общий возврат группы a1 после последней")), group, "{:?}", t.deal().timeline);
            multicur_way_common::until("вернулась", &t.core, || state().is_some_and(|p| p.finished())).await;
            assert_eq!(tills.sent().iter().map(|x| (x.0.as_str(), x.1.as_str(), x.3)).collect::<Vec<_>>(), [("mexc", "USDC", d("100"))]);
            assert_eq!((t.w.sent(), t.w.st().sent[0].qty), (1, d("99")));
            let Some(UsdtReturn::Done { cur, credited, cost, .. }) = state() else { unreachable!() };
            // K = 1: в пути потерян 1, на обмене 0,099, газ обмена 0,3.
            assert_eq!((cur.as_deref(), credited, cost), (Some("USDT"), d("98.901"), Some(d("1") + d("0.099") + d("0.0001") * Decimal::from(ETH))));
            assert_eq!(held(&t.core, &v("mexc"), None, "USDC").amount, d("0"));
        }
    });
}

/// Тело теста с нажатиями — по одному: занятость части (cash_return_claim.rs) одна на процесс, а сделка у тестов одна.
fn pressing<F: Future<Output = ()> + Send + 'static>(body: F) {
    static ONE: Mutex<()> = Mutex::new(());
    let _turn = ONE.lock().unwrap_or_else(|p| p.into_inner());
    big(body);
}

/// Уход валюты с кошелька транзакцией `tx`.
fn gone(tx: &str, sum: &str, same_nonce: bool) -> Left {
    Left { tx: tx.into(), sum: d(sum), at: Some(chrono::Utc::now()), block: 1001, same_nonce, whole: sum == "100" }
}

fn only(all: Vec<Left>, open: Option<&str>) -> GatewayResult<LeftWallet> {
    Ok(LeftWallet { gone: all, open: open.map(Into::into) })
}

impl Desk {
    /// Обмен отправлен, ответа нет, человек позван; `hash` — знает ли кошелёк его хеш.
    async fn lost(name: &str, hash: bool) -> Desk {
        Desk::lost_by(name, hash, Some("0xw")).await
    }

    /// То же; `account` — с какого адреса отправлен.
    async fn lost_by(name: &str, hash: bool, account: Option<&'static str>) -> Desk {
        let t = Desk::new(name, ETHEREUM).await;
        t.w.st().account = account;
        t.w.act(&[if hash { Act::Lost(false) } else { Act::Bare }]);
        t.w.st().remembers = hash;
        t.go().await;
        until("человек", &t.core, || matches!(t.step(), Swap::Sent { ask: Some(_), .. })).await;
        if !hash {
            // Сама транзакция в сеть не попала: деньги на месте.
            t.w.st().free = d("100");
        }
        t
    }

    fn answers(&self, f: impl Fn(usize) -> GatewayResult<LeftWallet> + Send + Sync + 'static) {
        self.w.st().left = Arc::new(f);
    }

    /// Кнопка записи об обмене.
    fn button(&self, code: &str) -> Option<ManualAction> {
        let all = self.core.manual_records();
        all.iter().find(|r| r.kind == RecordKind::CashSwap)?.button(code).map(|b| b.action.clone())
    }

    async fn press(&self, code: &str) -> Result<String, String> {
        let action = self.button(code).expect("кнопка есть");
        self.core.command(ManualCommand { action, source: CommandSource::Ui, by: Some("тест".into()), at: chrono::Utc::now() }).await
    }

    /// Нового обмена нет, сколько бы ни ждали.
    async fn still(&self, n: usize) {
        a_while().await;
        assert_eq!(self.w.sent(), n, "{:?}", self.deal().timeline);
    }
}

/// «Обмена не было — обменять» на кошельке. USDC с него не уходила, и ждать нечего (место обмена занял другой, или его транзакция не дошла до узла) — обмен идёт заново и проверяется ещё раз перед записью.
#[test]
fn money_still_in_the_wallet_is_swapped_again() {
    pressing(async {
        for hash in [true, false] {
            let t = Desk::lost(&format!("770-hand-none-{hash}"), hash).await;
            let since = match t.step() { Swap::Sent { at, .. } => at, x => panic!("{x:?}") };
            t.press("swap_no").await.unwrap();
            t.over().await;
            assert_eq!((t.w.sent(), t.back().amount()), (2, d("99.9")));
            let asked = t.w.st().lefts.clone();
            assert_eq!(asked.len(), 2, "при нажатии и перед записью");
            assert!(asked.iter().all(|x| x.since == since && x.after.is_none() && x.tx.is_some() == hash), "{asked:?}");
        }
    });
}

/// Хеш прежнего известен, а его место в очереди кошелька занял новый обмен: это не «прежний исполнился». Извещения нет, строка о прежнем снята, учёт нового цел.
#[test]
fn new_swap_on_the_old_nonce_is_not_the_old_one() {
    pressing(async {
        let t = Desk::lost("770-hand-nonce", true).await;
        t.w.st().seized = true;
        t.press("swap_no").await.unwrap();
        t.over().await;
        until("строка снята", &t.core, || t.deal().cash.unwrap().priors.is_empty()).await;
        a_while().await;
        assert_eq!((t.w.sent(), t.back().amount()), (2, d("99.9")));
        let told = t.deal().timeline;
        assert!(!told.iter().any(|(_, x)| x.contains("всё-таки исполнился") || x.contains("дважды")), "{told:#?}");
    });
}

/// USDC ушла чужим боту хешем — хеш обмена потерян или его заместили: это не «нет». Человек видит все уходы; уход с тем же nonce — «похоже на наш обмен». Нажал «Проверено» — обмен идёт. Тем временем ушло ещё —
/// снова вопрос.
#[test]
fn unknown_departure_is_shown_to_the_person() {
    pressing(async {
        let t = Desk::lost("770-hand-gone", false).await;
        t.answers(|_| only(vec![gone("0xaa", "100", false), gone("0xbb", "3", false)], None));
        let e = t.press("swap_no").await.unwrap_err();
        assert!(e.contains("100.00 USDC") && e.contains("транзакция 0xaa") && e.contains("3.00 USDC") && e.contains("транзакция 0xbb") && !e.contains("похоже на наш"), "{e}");
        t.still(1).await;
        t.answers(|_| only(vec![gone("0xaa", "100", false), gone("0xbb", "3", false), gone("0xcc", "60", true)], None));
        let e = t.press("swap_sure").await.unwrap_err();
        assert!(e.contains("0xcc") && !e.contains("0xaa") && e.contains("похоже на наш обмен, хеш другой"), "{e}");
        t.still(1).await;
        t.answers(|_| only(vec![gone("0xcc", "60", true)], None));
        t.press("swap_sure").await.unwrap();
        t.over().await;
        assert_eq!(t.w.sent(), 2);
    });
}

/// Отправил наш кошелёк с тем же nonce, и ушло ровно столько, сколько отдавал обмен: это он, с другим хешем. Отказ на обеих кнопках, хотя вторую уже показали, и она снята.
#[test]
fn replaced_swap_is_not_asked_about() {
    pressing(async {
        let t = Desk::lost("770-hand-replaced", false).await;
        t.answers(|_| only(vec![gone("0xcc", "60", true)], None));
        t.press("swap_no").await.unwrap_err();
        let sure = t.button("swap_sure").unwrap();
        t.answers(|_| only(vec![gone("0xcc", "100", true)], None));
        for action in [sure, t.button("swap_no").unwrap()] {
            let e = t.core.command(ManualCommand { action, source: CommandSource::Ui, by: None, at: chrono::Utc::now() }).await.unwrap_err();
            assert!(e.contains("прежний обмен вошёл другой транзакцией — 0xcc") && e.contains("100.00 USDC"), "{e}");
            assert!(t.button("swap_sure").is_none());
            t.still(1).await;
        }
    });
}

/// Ордер был на часть остатка: сравнивают и называют его сумму, а не остаток.
#[test]
fn replaced_swap_is_named_by_its_own_sum() {
    pressing(async {
        let t = Desk::new("770-hand-replaced-part", ETHEREUM).await;
        t.w.st().free = d("60");
        t.w.act(&[Act::Bare]);
        t.w.st().remembers = false;
        t.go().await;
        until("человек", &t.core, || matches!(t.step(), Swap::Sent { ask: Some(_), .. })).await;
        t.answers(|_| only(vec![Left { whole: true, ..gone("0xcc", "60", true) }], None));
        let e = t.press("swap_no").await.unwrap_err();
        assert!(e.contains("ушла ровно сумма ордера — 60.00 USDC") && !e.contains("100.00"), "{e}");
    });
}

/// Денег на кошельке нет — до проверки перед записью обмен не доходит, и прежний ищут на самой остановке. Вошёл — обмен ждёт его, итог один; не вошёл — ждём денег, и новый обмен идёт.
#[test]
fn empty_wallet_looks_for_the_old_swap() {
    pressing(async {
        let t = Desk::lost("770-hand-poor", true).await;
        t.w.st().free = d("0");
        t.answers(|n| if n == 1 { only(vec![], None) } else { only(vec![gone("0x1", "100", false)], None) });
        t.press("swap_no").await.unwrap();
        until("снова ждёт", &t.core, || t.deal().timeline.iter().any(|(_, x)| x.contains("прежний обмен вошёл: 0x1 — нового ордера не будет"))).await;
        let req = t.w.st().sent[0].clone();
        let r = t.w.filled(&req, None);
        t.w.st().row.as_mut().unwrap().2 = Some(r);
        t.over().await;
        assert_eq!((t.w.sent(), t.back().amount()), (1, d("99.9")));

        let t = Desk::lost("770-hand-poor-none", true).await;
        t.w.st().free = d("0");
        t.press("swap_no").await.unwrap();
        until("денег нет", &t.core, || t.why().contains("на кошельке свободно 0 USDC")).await;
        t.still(1).await;
        t.core.inner.swaps.pairs();
        t.still(1).await;
        assert_eq!(t.w.st().lefts.len(), 2, "нажатие и одна остановка");
        t.w.st().free = d("100");
        t.core.inner.swaps.pairs();
        t.over().await;
        assert_eq!(t.w.sent(), 2);
        assert_eq!(t.w.st().lefts.len(), 3, "и перед записью");
    });
}

/// Уход покупкой или продажей, чей хеш в учёте, — не обмен. Свой хеш среди уходов — обмен вошёл: отказ.
#[test]
fn recorded_hashes_are_told_apart() {
    pressing(async {
        let t = Desk::lost("770-hand-known", true).await;
        let mut y = deal("b2", way(Some(ETHEREUM.chain()), "mexc", t.w.id), vec![]);
        let sent = t.w.st().sent[0].clone();
        let mut sale = t.w.filled(&sent, None);
        t.w.st().free = d("100");
        let mine = alloy_primitives::B256::repeat_byte(0xee);
        sale.chain.as_mut().unwrap().hash = mine;
        (y.step, y.sells) = (Step::Closed, vec![sale]);
        keep(&t.core, &[y]).await;
        let name = mine.to_string();
        // Второй раз — ровно та же сумма и наш же nonce: место прежнего освободилось, и прошла продажа. Деньги обмена целы.
        t.answers(move |n| only(vec![if n == 1 { gone(&name, "50", false) } else { gone(&name, "100", true) }], None));
        t.press("swap_no").await.unwrap();
        t.over().await;
        assert_eq!(t.w.sent(), 2);

        // Вывод другой сделки, принятый площадкой, и обмен другой сделки — тоже не он: их хеши лежат в сделках.
        for other in ["вывод", "обмен", "никто"] {
            let t = Desk::lost(&format!("770-hand-other-{other}"), true).await;
            let mut y = deal("b2", way(Some(ETHEREUM.chain()), "mexc", t.w.id), vec![t.back()]);
            match other {
                "вывод" => {
                    let clue = arb::core::cash_transfer::clue::Clue { tx: Some("0xff".into()), ..Default::default() };
                    let out = Accepted { relay: "b2u1".into(), from: v(t.w.id), qty: d("100"), part: d("100"), clue, checking: false, cur: None, no: None };
                    (y.usdt_return, y.usdt_accepted) = (None, vec![out]);
                }
                "обмен" => {
                    if let Some(UsdtReturn::Converting { step: Swap::Sent { pending, ask, .. }, .. }) = &mut y.usdt_return {
                        (pending.venue_ref, *ask) = (Some("0xff".into()), None);
                    }
                }
                _ => y.usdt_return = None,
            }
            y.step = Step::Closed;
            t.core.inner.deals.lock().unwrap().insert("b2".into(), y);
            // Деньги того обмена на кошельке держатся за ним.
            t.w.st().free = d("200");
            t.answers(|_| only(vec![gone("0xff", "100", true)], None));
            let got = t.press("swap_no").await;
            if other == "никто" {
                assert!(got.unwrap_err().contains("прежний обмен вошёл другой транзакцией — 0xff"));
                t.still(1).await;
            } else {
                got.unwrap();
                t.over().await;
                assert_eq!(t.w.sent(), 2, "{other}");
            }
        }

        // Прежний обмен этой же части, о котором уже сказали «не было», — не «другая операция»: нашёлся его уход — вопрос человеку.
        let t = Desk::lost("770-hand-prior", true).await;
        let mut sent = t.step();
        if let Swap::Sent { pending, .. } = &mut sent {
            pending.venue_ref = Some("0xdd".into());
        }
        let x = Prior { from: t.spot().at, no: None, at: v(t.w.id), give: "USDC".into(), take: "USDT".into(), n: 0, given: d("0"), sent, seen: vec![], sure: false, same_id: false, by: "тест".into() };
        t.core.inner.deals.lock().unwrap().get_mut("a1").unwrap().cash.as_mut().unwrap().priors.push(x);
        t.w.st().free = d("100");
        t.answers(|_| only(vec![gone("0xdd", "100", false)], None));
        let e = t.press("swap_no").await.unwrap_err();
        assert!(e.contains("транзакция 0xdd") && t.button("swap_sure").is_some(), "{e}");
        t.still(1).await;

        let t = Desk::lost("770-hand-own", true).await;
        t.answers(|_| only(vec![gone("0x1", "100", false)], None));
        let e = t.press("swap_no").await.unwrap_err();
        assert!(e.contains("прежний ордер есть — 0x1"), "{e}");
        t.still(1).await;
    });
}

/// Ещё может войти (у кошелька есть отправленные и не вошедшие) или узел не ответил — отказ с причиной, второй кнопки нет.
#[test]
fn unsure_node_does_not_allow_the_swap() {
    pressing(async {
        for (open, said) in [(true, "обмен ещё может войти: не вошли: 1"), (false, "узел молчит")] {
            let t = Desk::lost(&format!("770-hand-unsure-{open}"), false).await;
            t.answers(move |_| if open { only(vec![], Some("не вошли: 1")) } else { Err(GatewayError::new(ErrorCode::Unreachable, None, "узел молчит")) });
            let e = t.press("swap_no").await.unwrap_err();
            assert!(e.contains(said) && t.button("swap_sure").is_none(), "{e}");
            t.still(1).await;
        }
    });
}

/// Узел старых блоков не помнит, а обмен ещё может войти: адаптер говорит второе. Отказ на обеих кнопках, а если в путь он вышел только к записи нового ордера — и там: нового нет.
#[test]
fn swap_on_the_way_beats_the_answer_of_the_person() {
    pressing(async {
        let blind = || Err(GatewayError::new(ErrorCode::NotApplicable, None, "узел не хранит блоки от 7"));
        let t = Desk::lost("770-hand-way", false).await;
        t.answers(move |_| blind());
        t.press("swap_no").await.unwrap_err();
        t.answers(|_| only(vec![], Some("не вошли: 1")));
        for code in ["swap_sure", "swap_no"] {
            let e = t.press(code).await.unwrap_err();
            assert!(e.contains("обмен ещё может войти: не вошли: 1"), "{code}: {e}");
            t.still(1).await;
        }

        let t = Desk::lost("770-hand-way-late", false).await;
        t.answers(move |n| if n <= 2 { blind() } else { only(vec![], Some("не вошли: 1")) });
        t.press("swap_no").await.unwrap_err();
        t.press("swap_sure").await.unwrap();
        until("ждёт прежний", &t.core, || t.why().contains("прежний обмен проверяем ещё раз: обмен ещё может войти: не вошли: 1")).await;
        t.still(1).await;
        t.answers(move |_| blind());
        t.over().await;
        assert_eq!(t.w.sent(), 2);
    });
}

/// Ключ кошелька сменили после отправки: с нового адреса USDC не уходила — это не «обмена не было». Отказ, второй кнопки нет; прежний ключ вернули — обмен идёт. Сменили между нажатием и записью —
/// нового нет. Адрес при отправке не записан — второй вопрос.
#[test]
fn another_address_proves_nothing() {
    pressing(async {
        let t = Desk::lost("770-hand-key", false).await;
        t.w.st().account = Some("0xnew");
        let e = t.press("swap_no").await.unwrap_err();
        assert!(e.contains("ключ кошелька сменён после отправки обмена") && t.button("swap_sure").is_none(), "{e}");
        assert!(t.w.st().lefts.is_empty(), "с чужого адреса и не спрашивали");
        t.still(1).await;
        t.w.st().account = Some("0xw");
        t.press("swap_no").await.unwrap();
        t.over().await;
        assert_eq!(t.w.sent(), 2);

        let t = Desk::lost("770-hand-key-late", false).await;
        let w = t.w.clone();
        t.answers(move |n| {
            if n == 1 {
                w.st().account = Some("0xnew");
            }
            only(vec![], None)
        });
        t.press("swap_no").await.unwrap();
        until("ждёт прежний ключ", &t.core, || t.why().contains("прежний обмен проверяем ещё раз: ключ кошелька сменён")).await;
        t.still(1).await;

        let t = Desk::lost_by("770-hand-key-none", false, None).await;
        t.w.st().account = Some("0xw");
        let e = t.press("swap_no").await.unwrap_err();
        assert!(e.contains("с какого адреса отправляли обмен, не записано") && t.button("swap_sure").is_some(), "{e}");
        t.still(1).await;
        t.press("swap_sure").await.unwrap();
        t.over().await;
        assert_eq!(t.w.sent(), 2);
    });
}

/// Старых блоков узел не хранит: доказать нечем — второй вопрос, и после него обмен идёт, хотя и перед записью узел ответит так же.
#[test]
fn node_without_old_blocks_leaves_it_to_the_person() {
    pressing(async {
        let t = Desk::lost("770-hand-old", false).await;
        t.answers(|_| Err(GatewayError::new(ErrorCode::NotApplicable, None, "узел не хранит блоки от 7")));
        let e = t.press("swap_no").await.unwrap_err();
        assert!(e.contains("узел не хранит блоки от 7") && e.contains("нажмите «Проверено"), "{e}");
        t.still(1).await;
        t.press("swap_sure").await.unwrap();
        t.over().await;
        assert_eq!(t.w.sent(), 2);
    });
}

/// Прежний обмен вошёл между нажатием и новой записью: нового нет, обмен снова ждёт прежний, и его итог — в учёте один раз. Узел перед записью молчит — новый ждёт ответа.
#[test]
fn old_swap_that_lands_after_the_answer_stops_the_new_one() {
    pressing(async {
        let t = Desk::lost("770-hand-late", true).await;
        t.answers(|n| if n == 1 { only(vec![], None) } else { only(vec![gone("0x1", "100", false)], None) });
        t.press("swap_no").await.unwrap();
        until("снова ждёт", &t.core, || t.deal().timeline.iter().any(|(_, x)| x.contains("прежний обмен вошёл: 0x1 — нового ордера не будет"))).await;
        t.still(1).await;
        assert!(t.deal().cash.unwrap().priors.is_empty());
        let req = t.w.st().sent[0].clone();
        let r = t.w.filled(&req, None);
        t.w.st().row.as_mut().unwrap().2 = Some(r);
        t.over().await;
        assert_eq!((t.w.sent(), t.back().amount()), (1, d("99.9")));

        let t = Desk::lost("770-hand-mute", false).await;
        t.answers(|n| if n == 1 { only(vec![], None) } else { Err(GatewayError::new(ErrorCode::Unreachable, None, "узел молчит")) });
        t.press("swap_no").await.unwrap();
        until("ждёт узла", &t.core, || t.why().contains("прежний обмен проверяем ещё раз: узел молчит")).await;
        t.still(1).await;
        t.answers(|_| only(vec![], None));
        t.over().await;
        assert_eq!(t.w.sent(), 2);
    });
}

/// Часть меняли двумя обменами: первый, на 40, вошёл в блоке 1000, у второго ответа нет. О первом не спрашивают — смотрят после его блока.
#[test]
fn counted_swap_of_the_same_money_is_not_asked_about() {
    pressing(async {
        let t = Desk::new("770-hand-second", ETHEREUM).await;
        t.w.st().most = Some(d("40"));
        t.w.act(&[Act::Tip("0", "0"), Act::Lost(false)]);
        // Та же часть меняла и в другой сети: номера её блоков этой сети не граница.
        let other = Swapped { from: v(t.w.id), at: v("base_dex"), no: None, block: 5_000 };
        let mut x = t.sold(ready());
        x.cash.as_mut().unwrap().swapped.push(other.clone());
        keep(&t.core, &[x]).await;
        cash_swap::start(&t.core, "a1", &t.spot());
        until("человек", &t.core, || matches!(t.step(), Swap::Sent { ask: Some(_), .. })).await;
        assert!(t.deal().cash.unwrap().swapped.contains(&other));
        t.w.st().most = None;
        t.press("swap_no").await.unwrap();
        t.over().await;
        let after: Vec<_> = t.w.st().lefts.iter().map(|x| x.after).collect();
        assert_eq!((after, t.w.sent()), (vec![Some(1000); 2], 3));
    });
}
