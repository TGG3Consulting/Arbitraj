//! Файл: venues/bsc_dex/venue_sell_for.rs
//! Что делает: решение 770, раздел 6.4 проекта — продажа монеты сделки за валюту возврата R, а не за расчётную монету площадки D (Pair.cash,
//! TradeRequest.cash = Cash::Token). Путь тот же: Parts::quoting и настройки площадки, котировка quote::Quoting, сделка exec::trade::trade, факт по
//! балансу, исход resolve::trade; другие только цель маршрута, её подпись и промежуточные (tokens_convert.rs sold_for): R из них уходит, D приходит.
//! - Только свои пулы. KyberSwap, «лучший из двух», RFQ, агрегаторы и заявки (venue.rs consider…) считают в D — в выборе их нет, причина — в Quote.pick;
//!   маршрут такого источника в запросе — отказ, а не продажа за D.
//! - R — только из промежуточных монет сети (К9): её пулы читаются, налог проверен. Нет — причина «добавьте … в промежуточные».
//! - Бюджета прибыли для чаевых нет: он в D. Канал получает свои постоянные чаевые (channel.tip_bnb) или обмен идёт без них.
//! - Память котировок подбора и отпечаток сигнала — про D: для R их нет (venue.rs quote_for_size, signal_epoch).
//! - Адрес R — сама D: обычная продажа (None). Покупка за R — отказ: на DEX бот покупает за валюту сети.
//!
//! Кто вызывает: venue.rs — ветка «за R» каждого метода с ценой, сделкой и предпроверкой продажи.
//! От чего зависит: parts.rs (quoting, env), tokens_convert.rs, pools/mids.rs, exec/{trade, balance_fact}.rs, resolve.rs.
//! Настройки: dex.intermediate_enabled, dex.intermediate_tokens (через pools/mids.rs), venue.quote_asset; через вызываемые — как у продажи за D.

use crate::core::types::{Cash, Side, TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::pending::PendingRef;
use crate::gateway::urgency::{Urgency as Class, scope};

use super::parts::Parts;
use super::pools::mids::Mid;
use super::quote::Quoting;
use super::{exec, resolve};

/// Окружение продажи за валюту `cash`. Принимает: части адаптера, валюту пары, сторону. None — за расчётную монету площадки, прежний путь. Ошибки:
/// NotApplicable — покупка; NotConfigured — R нет в промежуточных монетах, расчётная монета площадки не известна.
pub fn quoting(p: &Parts, cash: &Cash, side: Side) -> GatewayResult<Option<Quoting>> {
    let Cash::Token(x) = cash else { return Ok(None) };
    let (ctx, (r, addr)) = (&p.ctx, (&*x.0, x.1));
    let d = p.tokens.usdt(ctx)?;
    if addr == d {
        return Ok(None);
    }
    let home = Mid { address: d, ticker: p.tokens.cash_label(ctx)? };
    if side == Side::Buy {
        return Err(ctx.err(ErrorCode::NotApplicable, format!("покупка на DEX — только за {}, а не за {r}", home.ticker)));
    }
    let mut q = p.quoting();
    if !q.mids.active(ctx).iter().any(|m| m.address == addr) {
        let why = format!("продажа за {r}: добавьте {r} в промежуточные монеты сети");
        return Err(ctx.not_set("dex.intermediate_tokens", why));
    }
    let note = format!("продажа за {r} — только свои пулы: KyberSwap, RFQ и агрегаторы считают в {} и в выборе не участвуют", home.ticker);
    q.tokens = q.tokens.sold_for((r, addr), note);
    q.mids = q.mids.sold_for(addr, home);
    Ok(Some(q))
}

/// Продажа за R. Принимает: части адаптера, окружение (quoting), запрос. Ошибки: NoRoute — маршрут запроса не своими пулами; прочее — как у
/// exec::trade::trade, с фактом транзакции и «чем найти».
pub(super) async fn trade(p: &Parts, q: &Quoting, req: TradeRequest) -> GatewayResult<TradeResult> {
    p.ctx.bound()?;
    own(p, &req)?;
    // Решение 627: прошлая покупка вошла поздно — стоп до человека, как у продажи за D.
    super::closed::stop::late(&p.ctx, &req)?;
    let asked = req.clone();
    let env = p.env();
    let run = async {
        // Бюджет прибыли ядра — в D, а выход обмена — в R, и K адаптер не знает: чаевых от прибыли у такой продажи нет, остаются постоянные канала.
        let work = Box::pin(crate::gateway::tip_budget::scope(None, exec::trade::trade(q, &env, &p.nonces, req)));
        let r = super::send::legacy_tip::scope(&asked, work).await;
        exec::balance_fact::apply(&q.ctx, &q.tokens, r).await
    };
    let r = scope(Class::Trade, run).await.map_err(resolve::attach);
    p.checks.forget_after_sale(&asked, &r);
    r
}

/// Исход продажи за R с неизвестным исходом: контекст разбора несёт адреса токенов, поэтому механизм прежний. None — пока нет. Ошибки: как у resolve::trade.
pub(super) async fn resolve(p: &Parts, q: &Quoting, req: TradeRequest, pend: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    p.ctx.bound()?;
    let work = async {
        match resolve::trade(p, req, pend).await? {
            Some(t) => exec::balance_fact::apply(&q.ctx, &q.tokens, Ok(t)).await.map(Some),
            None => Ok(None),
        }
    };
    scope(Class::Trade, work).await
}

/// Маршрут запроса — своими пулами. Ошибки: NoRoute — внешний источник: он платит расчётной монетой площадки.
pub(super) fn own(p: &Parts, req: &TradeRequest) -> GatewayResult<()> {
    use crate::core::types::RouteMode as M;
    match req.route.as_ref().map(|r| r.mode) {
        Some(M::Direct | M::Smart | M::Graph) => Ok(()),
        None => Err(p.ctx.err(ErrorCode::NoRoute, "продажа за другую валюту: в запросе нет маршрута")),
        Some(_) => Err(p.ctx.err(ErrorCode::NoRoute, "продажа за другую валюту: маршрут внешнего источника платит расчётной монетой площадки")),
    }
}
