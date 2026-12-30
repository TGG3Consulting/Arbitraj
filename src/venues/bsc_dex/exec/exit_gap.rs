//! Файл: venues/bsc_dex/exec/exit_gap.rs
//! Что делает: решение 248 (кейс SMARS 10.11) — замер реального выхода продажи выхода после отката «мало на выходе»
//! (исполнитель — exec/executor/remeasure.rs, Universal Router — exec/ur_remeasure.rs) ядру: MarketEvent::ExitGap с
//! выходом модели (сумма ожидаемых долей), границей по замеру, модельным налогом монеты и налогом, измеренным в той же
//! пробе (решение 609, exec/exit_tax.rs). Закрыть монету для входа или нет — решает ядро (core/exit_gap.rs).
//! Решение 607 (дополнение): у нативной монеты сети и её обёртки налога нет, закрывать нечего (на Ethereum бот торгует
//! только Ether) — событие ядру не уходит, числа разрыва — в журнал dex.remeasure.
//! Кто вызывает: exec/executor/remeasure.rs, exec/ur_remeasure.rs.
//! От чего зависит: send/stats.rs (канал событий ядру), gateway/events.rs, pools/stable_native.rs (NATIVE), ctx.rs.
//! Настройки: dex.native_wrapped.

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{Asset, ExitGap, ExitTax, TradeRequest};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::pools::stable_native::NATIVE;
use super::super::send::stats::Stats;

/// Нативная монета сети или её обёртка — по адресу (dex.native_wrapped; без адреса, 0x0 и 0xEeee… — нативный вид), не
/// по тикеру: налога продажи у неё нет. Ошибок нет (обёртка не задана — только нативный вид).
pub fn untaxed(ctx: &Ctx, a: &Asset) -> bool {
    a.contract
        .filter(|c| *c != Address::ZERO && *c != NATIVE)
        .is_none_or(|c| ctx.addr("dex.native_wrapped").is_ok_and(|w| w == c))
}

/// Модельный налог всей продажи, %: доли сложены по входу (вход доли ~ ожидаемый выход / (1 − её налог)). Одна доля —
/// её налог. None — долей нет или налог доли ≥ 100 %. Ошибок нет.
pub fn model_tax(exp: &[(Decimal, Decimal)]) -> Option<Decimal> {
    let h = Decimal::ONE_HUNDRED;
    if let [(_, t)] = exp {
        return (*t < h).then_some(*t);
    }
    let sum: Decimal = exp.iter().map(|(e, _)| *e).sum();
    let input = exp.iter().try_fold(Decimal::ZERO, |acc, (e, t)| {
        (*t < h).then(|| acc + *e * h / (h - *t))
    })?;
    (input > Decimal::ZERO).then(|| h - sum * h / input)
}

/// Подпись валюты, за которую шла продажа: расчётная монета площадки или другая валюта запроса (решение 770). Ошибок нет.
pub fn sold_in(ctx: &Ctx, req: &TradeRequest) -> String {
    match &req.cash {
        crate::core::types::Cash::Token(x) => x.0.to_string(),
        _ => super::super::place_label::quote(ctx),
    }
}

/// Шлёт ядру замер выхода. Принимает: окружение, канал, запрос, по долям (ожидаемый выход, модельный налог %),
/// границу по замеру (USDT), налог по событиям той же пробы (None — не измерен). Недостача
/// зачисления (TradeRequest.remeasure.tax_seen_pct) сюда не идёт: она меряет налог ПЕРЕВОДА, а не продажи (SMARS — 10 % и
/// 8.83 %), и закрыла бы монету с верной моделью. Нативная монета — только журнал.
/// Ошибок нет (нет канала — ничего).
pub async fn report(
    ctx: &Ctx,
    stats: &Stats,
    req: &TradeRequest,
    exp: &[(Decimal, Decimal)],
    real: Decimal,
    probed: Option<Decimal>,
) {
    let model: Decimal = exp.iter().map(|(e, _)| *e).sum();
    if untaxed(ctx, &req.asset) {
        let unit = sold_in(ctx, req);
        let r6 = |d: Decimal| d.round_dp(6).normalize();
        let gap = crate::core::exit_gap::gap_pct(model, real).unwrap_or_default();
        let text = format!(
            "{} {}: реальный выход продажи {} {unit}, модель {} {unit} (ниже на {}%) — нативная монета сети, налога нет: движение цены, вход не закрывается (решение 607)",
            req.deal_id,
            req.asset.ticker,
            r6(real),
            r6(model),
            gap.round_dp(4).normalize()
        );
        ctx.log(Level::Info, "dex.remeasure", text, None).await;
        return;
    }
    let tax = probed
        .zip(model_tax(exp))
        .map(|(real_pct, model_pct)| ExitTax {
            model_pct,
            real_pct,
        });
    let top = exp
        .iter()
        .map(|(_, t)| *t)
        .fold(Decimal::ZERO, Decimal::max);
    stats.emit(MarketEvent::ExitGap(ExitGap {
        venue: ctx.venue(),
        asset: req.asset.clone(),
        deal_id: req.deal_id.clone(),
        model_usdt: model,
        real_usdt: real,
        model_tax_pct: top,
        tax,
    }));
}
