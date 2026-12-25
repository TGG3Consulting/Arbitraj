//! Файл: venues/bsc_dex/closed/path.rs
//! Что делает: решение 627 — выбор пути обмена. Путь выбирается один раз, до расчёта минимумов (enter), по цели, которую место
//! вызова называет явно, и действует до конца сделки; отправка (submit) второй раз его не выбирает. Закрытый путь — только сеть
//! Ethereum и только если включён и готов хотя бы один строитель; иначе, а также у всего, для чего цель не названа (продажи,
//! разрешения, выводы, отмены), — прежний путь exec/txs.rs, байт в байт.
//! Всегда прежний путь: поручения со своей бронью (settlement_intent — Hashflow, Hanji) и прямые модули с бронью на диске
//! (exec/solidly_direct.rs SENDING) — этой брони в closed/send.rs нет.
//! Широкий минимум (closed/price.rs) бывает только у закрытого пути. Прямой модуль узнаётся уже при отправке: цена посчитана для
//! закрытого, а путь открытый — отказ до подписи; следующая покупка этой монеты — сразу открытый путь с прежними минимумом и ценой.
//! Граница 591 (exec.dex_buy_bound_max_pct) в Ethereum действует только у закрытой покупки с заданной send.private_buy_min_usd.
//! Путь открытый или порог не задан — покупка идёт без признака 591 и с прежней границей цены «средняя плана ×
//! (1 + exec.dex_slippage_pct)»: ослабленной цены в открытом канале нет. Другие сети — 591 как есть.
//! Чаевые от прибыли у покупок Base и Arbitrum — тем же правилом (closed/price.rs) в прежнем канале; Ethereum в открытом канале
//! чаевых не поднимает.
//! Кто вызывает: exec/trade.rs (trade), exec/leg_min.rs (lower), exec/{swap_send, executor/trade}.rs (submit).
//! От чего зависит: closed/{builders, price, send, stop}.rs, exec/{txs, restart_row, solidly_direct}.rs, gateway/{buy_bound,
//! settlement_intent}.rs. Настройки: exec.dex_slippage_pct; через builders.rs и price.rs.

use std::cell::Cell;
use std::collections::HashSet;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};

use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;

use crate::core::coin_key::scope_id;
use crate::core::types::{Side, TradeRequest};
use crate::gateway::buy_bound;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::exec::chain::Step;
use super::super::exec::swap_ctx::SwapCtx;
use super::super::exec::txs::{self, Done, Env};
use super::super::exec::{restart_row, solidly_direct};
use super::super::send::gas_mode;
use super::super::wallet::{inflows::SwapGuard, nonce::Slot};
use super::builders::{self, Lane};
use super::price::{self, Rules, Tip};

/// Цель закрытой отправки. Других целей у закрытого пути нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Покупка монеты на DEX (CEX ↔ DEX).
    Buy,
    /// Круг DEX ↔ DEX одной транзакцией (closed/cycle.rs).
    Cycle,
}

impl Purpose {
    /// Настройка строителя «выключен для этой цели»: её ставит защита от отката (closed/guard.rs), решение 667.
    pub fn off(self) -> &'static str {
        match self {
            Self::Buy => "channel.off_for_buys",
            Self::Cycle => "channel.off_for_cycles",
        }
    }

    /// Цель словами: «для покупок», «для кругов». Ошибок нет.
    pub fn words(self) -> &'static str {
        match self {
            Self::Buy => "для покупок",
            Self::Cycle => "для кругов DEX ↔ DEX",
        }
    }
}

/// Закрытый путь: цель и строители, готовые в момент выбора.
#[derive(Debug, Clone)]
pub struct Closed {
    pub purpose: Purpose,
    pub lanes: Arc<[Lane]>,
}

/// Как идёт эта покупка.
struct Way {
    closed: Option<Closed>,
    rules: Rules,
    /// Чаевые последней сборки сверх нижних.
    tip: Cell<Option<Tip>>,
    /// Признак 591 снят: покупка идёт по прежней границе цены.
    unmark: bool,
}

tokio::task_local! { static WAY: Way; }

/// Монеты, чьи покупки идут прямым модулем: путь у них открытый. Память процесса.
static MODULES: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

fn module_key(ctx: &Ctx, req: &TradeRequest) -> String {
    format!("{}|{}", ctx.place.id, scope_id(&req.asset))
}

/// Выбор закрытого пути. Принимает: окружение, цель. Возвращает: None — прежний путь. Ошибок нет.
pub fn choose(ctx: &Ctx, purpose: Purpose) -> Option<Closed> {
    if !builders::here(ctx) || crate::gateway::settlement_intent::active() {
        return None;
    }
    let lanes: Vec<Lane> = builders::ALL.iter().filter_map(|b| b.lane_for(ctx, purpose).ok()).collect();
    (!lanes.is_empty()).then(|| Closed { purpose, lanes: lanes.into() })
}

/// Как пойдёт обмен — до верификации и минимумов. Возвращает: запрос (у покупки Ethereum без закрытого пути или порога — с прежней
/// границей цены) и путь; None — всё как до решения 627: продажи, BSC, ничего из решения 627 не настроено. Ошибки: NotApplicable —
/// покупки этой монеты на паузе (closed/stop.rs); NotConfigured (exec.dex_slippage_pct).
fn enter(ctx: &Ctx, mut req: TradeRequest) -> GatewayResult<(TradeRequest, Option<Way>)> {
    if req.side != Side::Buy || gas_mode::endpoint_chain(ctx).is_none() {
        return Ok((req, None));
    }
    let ethereum = builders::here(ctx);
    if ethereum {
        super::stop::paused(ctx, &req.asset)?;
    }
    // Монета прямого модуля всё равно уйдёт открытым каналом — и цена у неё как в открытом (К10).
    let module = MODULES.lock().unwrap_or_else(|p| p.into_inner()).contains(&module_key(ctx, &req));
    let closed = choose(ctx, Purpose::Buy).filter(|_| !module);
    let rules = Rules::read(ctx, closed.is_some(), closed.is_some() || !ethereum);
    // Граница 591 в Ethereum — только под закрытый канал с порогом прибыли send.private_buy_min_usd; иначе цена прежняя.
    let plan = buy_bound::plan_price(&req).filter(|_| ethereum && rules.wide.is_none());
    if let Some(avg) = plan {
        let slip = ctx.dec("exec.dex_slippage_pct")? / Decimal::ONE_HUNDRED;
        req.worst_price = req.worst_price.min(avg * (Decimal::ONE + slip));
    }
    if closed.is_none() && plan.is_none() && !rules.tips() {
        return Ok((req, None));
    }
    let way = Way { closed, rules, tip: Cell::new(None), unmark: plan.is_some() };
    Ok((req, Some(way)))
}

/// Выбирает путь и выполняет обмен (`run` получает запрос из enter). Ошибки: enter — обмен не начат; обмена.
pub async fn trade<T, F>(ctx: &Ctx, req: TradeRequest, run: impl FnOnce(TradeRequest) -> F) -> GatewayResult<T>
where
    F: Future<Output = GatewayResult<T>>,
{
    let (req, way) = enter(ctx, req)?;
    let run = run(req);
    match way {
        Some(w) if w.unmark => buy_bound::scope(None, WAY.scope(w, run)).await,
        Some(w) => WAY.scope(w, run).await,
        None => run.await,
    }
}

/// Идёт ли эта сделка закрытым путём. Ошибок нет.
pub fn current() -> Option<Closed> {
    WAY.try_with(|w| w.closed.clone()).ok().flatten()
}

/// Минимумы долей покупки по правилам решения 627 (closed/price.rs) — после прежних (exec/leg_min.rs). Принимает: запрос,
/// (вход, ожидаемый выход), decimals выхода, ожидаемое долей в единицах, доли шагов. Возвращает: новую сумму минимумов; None — прежние.
pub fn lower(req: &TradeRequest, money: (Decimal, Decimal), dec: u8, parts: &[U256], slip: Decimal, legs: &mut [Vec<Step>]) -> Option<U256> {
    let done = WAY.try_with(|w| {
        let (tip, sum) = price::apply(&w.rules, req, money, dec, parts, slip, legs);
        w.tip.set(tip);
        sum
    });
    done.ok().flatten()
}

/// Отправка обмена выбранным путём. Принимает: окружение, место в очереди, (адрес, данные, сумма), отметку «идёт обмен»,
/// предел цены газа пары, запрос и контекст разбора. Ошибки: как exec/txs.rs send_tipped и closed/send.rs; NotApplicable —
/// цена посчитана для закрытого канала, а путь открытый (не подписано).
pub async fn submit(
    env: &Env,
    slot: &Slot,
    call: (Address, Bytes, U256),
    keep: Option<SwapGuard>,
    cap: Option<U256>,
    trade: (&TradeRequest, &SwapCtx),
) -> GatewayResult<Done> {
    let reserved = solidly_direct::SENDING.try_with(|_| ()).is_ok() || crate::gateway::settlement_intent::active();
    // Цена и минимум такой покупки разрешены под закрытый канал (граница 591 и широкий минимум) — в открытый она не идёт.
    let bound = buy_bound::of(trade.0).is_some();
    let read = |w: &Way| (bound && w.closed.is_some() && w.rules.wide.is_some(), w.tip.get());
    let (private, tip) = WAY.try_with(read).unwrap_or_default();
    match current().filter(|_| !reserved) {
        Some(path) => {
            // Запрос и контекст — в строку попыток до отправки, в том числе у исполнителя (правка Р3 решения 627).
            let out = Box::pin(super::send::send(env, slot, &path, call, (keep, cap), (tip, None), trade.0));
            restart_row::scope(trade.0.clone(), trade.1.clone(), out).await
        }
        None if private => {
            MODULES.lock().unwrap_or_else(|p| p.into_inner()).insert(module_key(&env.ctx, trade.0));
            let why = "цена покупки посчитана для закрытого канала, а обмен идёт прямым модулем в открытый — не отправлено; \
                       следующая покупка этой монеты пойдёт открытым каналом с прежней ценой";
            Err(env.ctx.err(ErrorCode::NotApplicable, why))
        }
        None => {
            // Ethereum в открытом канале чаевых не поднимает: там и правил чаевых нет (enter).
            let gas = trade.0.route.as_ref().map_or(0, |r| r.gas_units);
            let own = match tip.filter(|_| current().is_none()) {
                Some(t) => t.open(env, gas, cap).await?,
                None => None,
            };
            txs::send_tipped(env, slot, call, true, keep, cap, (own, None)).await
        }
    }
}
