//! Файл: venues/bsc_dex/venue_sell_for.rs
//! Что делает: решение 770, раздел 6.4 проекта — продажа монеты сделки за валюту возврата R, а не за расчётную монету площадки D (Pair.cash,
//! TradeRequest.cash = Cash::Token). Путь тот же: Parts::quoting и настройки площадки, котировка quote::Quoting, сделка exec::trade::trade, факт по
//! балансу, исход resolve::trade; другие только цель маршрута, её подпись и промежуточные (tokens_convert.rs sold_for): R из них уходит, D приходит.
//! - Только свои пулы. KyberSwap, «лучший из двух», RFQ, агрегаторы и заявки (venue.rs consider…) считают в D — в выборе их нет, причина — в Quote.pick;
//!   маршрут такого источника в запросе — отказ, а не продажа за D.
//! - R — только из промежуточных монет сети (К9): её пулы читаются, налог проверен. Нет — причина «добавьте … в промежуточные».
//! - Перед отправкой — те же проверки прежних ордеров и живых подписей, что у продажи за D (settled): одна монета дважды не продаётся.
//! - Разбор исхода (resolve) от настроек не зависит.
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
    let asked = req.clone();
    let env = p.env();
    let run = async {
        // Бюджет прибыли ядра — в D, а выход обмена — в R, и K адаптер не знает: чаевых от прибыли у такой продажи нет, остаются постоянные канала.
        let sell = async {
            if let Some(done) = settled(p, &req).await? {
                return Ok(done);
            }
            own(p, &req)?;
            Box::pin(exec::trade::trade(q, &env, &p.nonces, req)).await
        };
        let work = Box::pin(crate::gateway::tip_budget::scope(None, sell));
        let r = super::send::legacy_tip::scope(&asked, work).await;
        exec::balance_fact::apply(&q.ctx, &q.tokens, r).await
    };
    let r = scope(Class::Trade, run).await.map_err(resolve::attach);
    p.checks.forget_after_sale(&asked, &r);
    r
}

/// Прежние ордера, как у продажи за D (venue.rs trade_logs), в том же порядке: исход прежнего внешнего ордера этой сделки, монета не под живой подписью другой,
/// подпись Hanji, стоп после поздно вошедшей покупки (решение 627). Итог прежнего ордера — в валюте, которой заплатил он (TradeRequest::paid_as), а не R. Some — ордер уже исполнен, второй продажи нет. Ошибки: исход не решён, монета занята, стоп.
async fn settled(p: &Parts, req: &TradeRequest) -> GatewayResult<Option<TradeResult>> {
    if let Some(done) = super::ext_source::trade::prior(p, req).await? {
        return Ok(Some(done));
    }
    if let Some(done) = super::hanji::execute::prior(p, req).await? {
        return Ok(Some(done));
    }
    super::closed::stop::late(&p.ctx, req).map(|()| None)
}

/// Продажа за валюту R ли это — по самому запросу: без настроек и списка монет (их может не быть сразу после перезапуска). Адрес — расчётная монета площадки —
/// обычная продажа. Ошибок нет.
pub(super) fn is(p: &Parts, cash: &Cash) -> bool {
    matches!(cash, Cash::Token(x) if p.tokens.usdt(&p.ctx).ok() != Some(x.1))
}

/// Исход продажи за R с неизвестным исходом. Настройки не нужны: адреса, знаки и подписи — в контексте разбора, поэтому R, убранная из промежуточных монет,
/// разбору не мешает. None — пока нет. Ошибки: как у resolve::trade.
pub(super) async fn resolve(p: &Parts, req: TradeRequest, pend: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    p.ctx.bound()?;
    let work = async {
        match resolve::trade(p, req, pend).await? {
            Some(t) => exec::balance_fact::apply(&p.ctx, &p.tokens, Ok(t)).await.map(Some),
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

#[cfg(test)]
#[path = "venue_sell_for_tests.rs"]
mod tests;
