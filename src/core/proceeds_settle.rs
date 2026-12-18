//! Файл: core/proceeds_settle.rs
//! Что делает: решение 571 — исход сделки обмена выручки (C5a/C5b/C5c автомата design 5.3; вынесено из proceeds_deal.rs —
//! размер файла): исполнен — вложено = оценка снятых строк копилки, выручка = получено, газ и разрешения — затраты курсом
//! натива из копилки, Closed, строки сняты, счёт неудач 0; отказ до отправки — discard (запись снимается), копилка цела;
//! откат / не попала / nonce занят отменой — газ в затраты, Closed «не исполнен», копилка цела, +1 неудача кошелька;
//! исход неизвестен — правило шлюза (пауза кошелька «исход неизвестен», решение 496) и выяснение (решение 233,
//! Venue::dex_convert_resolve); не выяснено — Halted, converting остаётся до человека.
//! Кто вызывает: core/proceeds_deal.rs (run), core/restart_convert.rs.
//! От чего зависит: proceeds_pot.rs, proceeds_convert.rs, ledger.rs, deal_book.rs, deal_gas.rs, gas_ticker.rs,
//! outcome_resolve.rs, rules_apply.rs, persist.rs, proceeds_view.rs (последний обмен — экран), gateway.
//! Настройки: risk.outcome_poll_s / risk.outcome_max_s (через outcome_resolve.rs), dex.gas_ticker.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{Asset, CostKind, TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::deal::{Deal, Step};
use super::engine::Core;
use super::proceeds_convert::tell;
use super::proceeds_deal::OP;

/// Ссылки для выяснения неизвестного исхода: адаптер, валюта, запрос.
pub type Ask<'a> = (
    &'a Arc<dyn crate::gateway::contract::Venue>,
    &'a Asset,
    &'a TradeRequest,
);

/// Что делает: исход сделки обмена (C5a/C5b/C5c, см. шапку). Принимает: ядро, сделку, (копилка, строки плана), курс натива,
/// итог, ссылки для выяснения (None — не выяснять). Ошибок нет.
pub async fn settle(
    core: &Core,
    deal: &mut Deal,
    (pot, spent): (&str, &[String]),
    native: Decimal,
    res: GatewayResult<TradeResult>,
    ask: Option<Ask<'_>>,
) {
    let v = deal.direction.buy_on.clone();
    let wallet = deal.dex_account.clone().map(|a| a.0).unwrap_or_default();
    let found = match res {
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let who = super::rules_apply::Who {
                acc: deal.dex_account.as_ref(),
                exit: false,
                polled: true,
            };
            let _ = super::rules_apply::on_error_as(core, OP, &v, who, Some(&deal.id), &e, 1).await;
            let got = match (ask, e.pending.as_deref()) {
                (Some((x, cur, req)), Some(p)) => {
                    let p = p.clone();
                    super::outcome_resolve::poll(core, OP, &deal.id, &v, &e, || {
                        x.dex_convert_resolve(cur, req.clone(), &p)
                    })
                    .await
                }
                _ => None,
            };
            if got.is_some() {
                super::outcome_resolve::done(
                    core,
                    OP,
                    &deal.id,
                    &v,
                    &e,
                    "обмен выручки выяснен ботом",
                )
                .await;
            }
            match got {
                Some(r) => r,
                None => {
                    let why = format!(
                        "обмен выручки: исход неизвестен — ручная проверка ({})",
                        e.message
                    );
                    return super::ledger::finish(core, deal, Step::Halted, &why).await;
                }
            }
        }
        other => other,
    };
    match found {
        Ok(r) if r.filled_qty > Decimal::ZERO => {
            let est: Decimal = super::proceeds_pot::get(core, pot)
                .map(|p| {
                    p.rows
                        .iter()
                        .filter(|r| spent.contains(&r.cycle))
                        .map(|r| r.usd)
                        .sum()
                })
                .unwrap_or_default();
            deal.invested = est;
            deal.proceeds = r.filled_qty * r.avg_price;
            gas_of(core, deal, &r, native);
            let text = format!(
                "Обмен выручки исполнен: {} {} → {} ({})",
                r.filled_qty, deal.direction.asset.ticker, deal.proceeds, r.venue_ref
            );
            deal.note(text.clone());
            deal.sells.push(r);
            super::ledger::finish(core, deal, Step::Closed, "обмен выручки исполнен").await;
            super::proceeds_pot::done(core, pot, &deal.id, spent);
            super::proceeds_convert::ok(core, &v, &wallet);
            super::proceeds_view::remember(core, pot, &deal.id, text);
        }
        Err(e) if e.tx.is_none() && e.code != ErrorCode::OutcomeUnknown => {
            super::ledger::discard(core, &deal.id);
            super::persist::remove_nowait(&core.inner.deps.db, super::ledger::KIND, &deal.id);
            super::proceeds_pot::done(core, pot, &deal.id, &[]);
            tell(
                core,
                &v,
                pot,
                format!("копится: обмен не отправлен — {}", e.message),
            );
        }
        other => {
            let why = match &other {
                Ok(_) => "обмен выручки не исполнен".to_string(),
                Err(e) => format!("обмен выручки не исполнен: {}", e.message),
            };
            if let Err(e) = &other
                && let Some(tx) = &e.tx
            {
                let gas = tx.gas_bnb.unwrap_or_default() + tx.cancel_gas_bnb.unwrap_or_default();
                super::deal_book::spend(deal, CostKind::Gas, gas * native);
            }
            super::ledger::finish(core, deal, Step::Closed, &why).await;
            super::proceeds_pot::done(core, pot, &deal.id, &[]);
            super::proceeds_convert::failed(core, &v, &wallet).await;
        }
    }
}

/// Газ и разрешения исполненного обмена — затраты курсом натива из копилки. Ошибок нет.
fn gas_of(core: &Core, deal: &mut Deal, r: &TradeResult, native: Decimal) {
    if let Ok(g) = super::gas_ticker::at(&core.inner.deps.settings, &deal.direction.buy_on) {
        super::deal_book::spend(deal, CostKind::Gas, r.fee_in(&g) * native);
    }
    for w in super::deal_gas::of_filled(r) {
        super::deal_book::spend(deal, w.kind, w.bnb * native);
    }
}

