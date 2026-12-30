//! Файл: venues/gate/trade.rs
//! Что делает: покупка или продажа на Gate лимитным ордером с худшей допустимой ценой и временем жизни ioc или fok
//! (venue.order_time_in_force, решение 135 — Тигран 04.11; что не исполнилось сразу — снимает биржа) и проверка факта (количество, средняя цена, комиссия — order_state.rs).
//! Правила пары, округление и пределы — order_rules.rs: та же функция у проверки ордера без исполнения (решение 134).
//! Кто вызывает: mod.rs (trade из контракта).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! От чего зависит: order_rules.rs, order_state.rs, rest.rs, symbols.rs, num.rs, ctx.rs.
//! Настройки: venue.order_time_in_force [gate] (ioc или fok); ожидание итога и поиск — order_state.rs (проверяются до
//! отправки).
//!
//! Официальная документация: POST /spot/orders https://www.gate.com/docs/developers/apiv4/en/ (SDK: docs/SpotApi.md
//! #create_order) — ответ 201 «Order created. The execution result depends on the time-in-force policy», тело — ордер
//! (id, status, filled_amount, filled_total, fee, fee_currency, finish_as; action_mode по умолчанию FULL — «Full mode»).
//! Лимит — «10r/s (UID+Market)» на постановку и изменение; правило доли исполнения (fill-ratio) — не больше 10
//! запросов за 10 с, если доля исполнения за 24 ч мала («Frequency limit rule»): бот ставит ордера только ioc/fok по худшей
//! цене, отказ лимита — RateLimited (правила шлюза).

use reqwest::Method;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{num, order_rules, order_state, rest};

/// Срок ордера обмена, мс: 60 с (проект 6.6); предела у x-gate-exptime официальная страница SDK не называет.
const EXPIRE_MS: i64 = 60_000;

/// Ставит ордер и возвращает фактический результат. Ошибки: OrderRejected (правила, отказ Gate), OutcomeUnknown —
/// ордер мог быть принят, итог не получен (решение 64).
/// Решение 268: `prepared` — уже подготовленный ордер (рыночная продажа, market_sell.rs): постановка и итог — тем же
/// кодом; None — обычный лимитный ордер по правилам order_rules::ready.
pub async fn trade(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
    prepared: Option<order_rules::Prepared>,
) -> GatewayResult<TradeResult> {
    let p = match prepared {
        Some(p) => p,
        None => order_rules::ready(ctx, symbols, &req).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?,
    };
    crate::venues::own_id::unchanged(&req, p.qty).map_err(|e| ctx.tag(e))?;
    let started_s = chrono::Utc::now().timestamp();
    let pending = found(&p, &req, started_s);
    crate::gateway::settlement_intent::before_send(&pending).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?;
    let post = rest::signed(
        ctx,
        Method::POST,
        "/spot/orders",
        vec![],
        Some(p.body.clone()),
        Op::Trade,
    );
    // Решение 770: ордер обмена — со сроком, обычный — прежним запросом.
    let placed = if crate::venues::own_id::fixed(&req) {
        let until = chrono::Utc::now().timestamp_millis() + EXPIRE_MS;
        rest::until(until, post).await
    } else {
        post.await
    };
    // HTTP успешен, а id нет — итог неизвестен (повтор дал бы второй ордер).
    let placed = placed.and_then(|r| match num::text_opt(&r, "id") {
        Some(id) => Ok((id, r)),
        None => {
            let m = format!(
                "{}: ордер принят без id в ответе — итог неизвестен",
                p.symbol
            );
            Err(ctx
                .tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, m))
                .with_raw(r.to_string()))
        }
    });
    // Решение 231: «чем найти» — к любому «итог неизвестен» ниже (ядро выяснит исход само, outcome_resolve.rs).
    let (order_id, first) = match placed {
        Ok((id, r)) => (id, Some(r)),
        // Итог неизвестен — поиск по своему text; не найден — отмена по нему и поиск в истории (как MEXC, А-🟠4).
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            match order_state::recover(ctx, &p.symbol, &p.text, started_s).await {
                Some(id) => (id, None),
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(e, &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&order_id);
    let by_id = pending.with_ref(&order_id);
    let state = match first.filter(order_state::is_final) {
        Some(s) => s,
        None => order_state::settle(ctx, &p.symbol, &order_id)
            .await
            .map_err(|e| e.pending(by_id.clone()))?,
    };
    order_state::result(ctx, req, &state, order_id, p.qty).map_err(|e| e.pending(by_id))
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest, started_s: i64) -> PendingRef {
    PendingRef {
        sent_at_s: Some(started_s),
        ..PendingRef::order(&p.symbol, &p.text, p.qty, &req.cash)
    }
}

/// Решение 770: ордер обмена до отправки — те же правила и округление, что у trade; ордера нет. Возвращает: запрос со своим ID для trade и «чем найти» для
/// базы. Ошибки: как у проверки ордера — ордер не ставился.
pub async fn prepare(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
) -> GatewayResult<(TradeRequest, PendingRef)> {
    let p = order_rules::ready(ctx, symbols, &req).await?;
    let found = found(&p, &req, chrono::Utc::now().timestamp());
    Ok(crate::venues::own_id::prepared(req, found))
}
