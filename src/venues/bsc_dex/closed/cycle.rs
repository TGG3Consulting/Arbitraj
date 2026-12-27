//! Файл: venues/bsc_dex/closed/cycle.rs
//! Что делает: решения 627, 670 — отправка круга DEX ↔ DEX (исполнитель и заём). Ethereum — только строителям: круг берут те же, кто
//! нас обгоняет, а откат там газа не стоит. Другая сеть — прежний вызов exec/txs.rs send_tipped с теми же чаевыми и условием пулов,
//! байт в байт. Минимум и чаевые круга считают прежние места
//! (exec/{cycle_steps, tip_cycle}.rs), здесь они не меняются. Условие пулов — только у секвенсора, строителям его не шлют.
//! Готового для кругов строителя нет — не включён, не задан адрес или закрыт защитой от отката (channel.off_for_cycles, 667) — круг не
//! уходит никуда (check). Причина — в журнале, владельцу — одно событие на смену.
//! Не вошёл — исход «не вошла» без газа: ошибкой подряд не считается (core/cycle_errors.rs), стопа и паузы монеты нет.
//! Кто вызывает: exec/{cycle_exec, cycle_flash_send}.rs — внутри restart_row::scope: запрос и «чем найти» уже там; check — ещё
//! exec/cycle_trade.rs, до перечтения пулов и разрешений.
//! От чего зависит: closed/{path, send, builders}.rs, exec/txs.rs. Настройки: channel.enabled, channel.off_for_cycles [строитель].

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::{Address, Bytes, U256};
use serde_json::{Map, Value};

use crate::core::types::TradeRequest;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::settings::closed_channels::way;
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::txs::{self, Done, Env};
use super::super::send::stats::Stats;
use super::super::wallet::nonce::Slot;
use super::builders;
use super::path::{self, Purpose};
use super::send::Fees;

/// Чаевые круга: (за газ, посчитаны ли для строителей) и условие пулов.
type Tips<'a> = (Option<(u128, bool)>, Option<&'a Map<String, Value>>);

/// Почему круги стоят: защита закрыла всех включённых строителей.
const SHUT: &str = "Круги DEX ↔ DEX стоят: все включённые строители Ethereum выключены для них защитой от отката, а открытым каналом обмен \
                    не уходит. Вернуть — очистить channel.off_for_cycles у строителя на экране «Каналы отправки». Покупок это не касается";
/// То же: готового строителя нет вовсе.
const NONE: &str = "Круги DEX ↔ DEX стоят: в Ethereum обмен уходит только строителям блоков, а готового для кругов нет. Экран «Каналы \
                    отправки»: включить строителя, задать channel.url; у площадки — send.private_miss_max и send.private_miss_pause_s";

/// Площадки, о которых уже сказано, что круги стоят. Память процесса.
static TOLD: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Default::default);

/// Почему кругу некуда уходить; None — есть готовый строитель или сеть не Ethereum. Ошибок нет.
fn shut(ctx: &Ctx) -> Option<(&'static str, &'static str)> {
    if !builders::here(ctx) || path::choose(ctx, Purpose::Cycle).is_some() {
        return None;
    }
    let all = builders::ALL.iter().map(|b| way(&ctx.settings, &Scope::Channel(b.id.into())));
    let mut on = all.filter(|w| w.enabled == Some(true)).peekable();
    let guarded = on.peek().is_some() && on.all(|w| w.off_for_cycles);
    Some(if guarded { ("send.private_reverted", SHUT) } else { ("send.no_builder", NONE) })
}

/// Можно ли кругу уходить (см. шапку). Первый отказ после смены — строка журнала и событие. Ошибки: NotConfigured — круги стоят,
/// ничего не отправлено.
pub async fn check(ctx: &Ctx, stats: &Stats) -> GatewayResult<()> {
    let shut = shut(ctx);
    let fresh = {
        let mut told = TOLD.lock().unwrap_or_else(|p| p.into_inner());
        if shut.is_some() { told.insert(ctx.place.id) } else { told.remove(ctx.place.id) }
    };
    let Some((code, why)) = shut else {
        return Ok(());
    };
    if fresh {
        ctx.log(Level::Warn, code, why, None).await;
        stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: code.into(), text: why.into() });
    }
    Err(ctx.err(ErrorCode::NotConfigured, why))
}

/// Отправляет круг. Принимает: окружение, место в очереди, (адрес, данные, сумма), предел цены газа пары, (чаевые за газ,
/// условие пулов) — как у send_tipped, запрос круга; у чаевых — ещё и «посчитаны для строителей» (решение 643). Ошибки: check; как
/// exec/txs.rs send_tipped и closed/send.rs send.
pub async fn send(
    env: &Env,
    slot: &Slot,
    call: (Address, Bytes, U256),
    cap: Option<U256>,
    (tip, known): Tips<'_>,
    req: &TradeRequest,
) -> GatewayResult<Done> {
    check(&env.ctx, &env.stats).await?;
    let own = tip.map(|t| t.0);
    match path::choose(&env.ctx, Purpose::Cycle) {
        Some(p) => {
            let fees = Fees { own, ..Fees::default() };
            Box::pin(super::send::send(env, slot, &p, call, (None, cap), fees, Some(req))).await
        }
        None if tip.is_some_and(|t| t.1) => {
            let why = "Все строители выключились, пока собирался круг, а чаевые посчитаны для них — не отправлено";
            Err(env.ctx.err(ErrorCode::NotConfigured, why))
        }
        None => txs::send_tipped(env, slot, call, txs::Goal::Swap, None, cap, (own, known)).await,
    }
}
