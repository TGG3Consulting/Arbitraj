//! Файл: core/exit_gap_late.rs
//! Что делает: решение 609, поздняя комиссия вывода. MEXC сообщает её в статусе вывода — уже после зачисления по
//! блокчейну и первой продажи, поэтому при замере выхода недостача зачисления ещё не доказывала налог (core/remeasure.rs
//! tax_fee_known) и разрыв записывался как движение цены. Здесь замер сделки ждёт её факт, а факт — её замер: сошлись в
//! любом порядке — замер разбирается заново тем же путём (core/exit_gap.rs on_gap) с налогом «по зачислению» и той же
//! модельной ставкой, что была у этой продажи (ExitGap.tax.model_pct).
//! Почему факт без неудачной продажи монету не закрывает: налог перевода — не налог продажи. У SMARS в Transfer 10 %, а
//! до пары не доходит 8.83 % (tests/data/exit_tax_609) — при верной модели факт закрывал бы её на каждом выводе.
//! Ключ — id сделки; площадка и монета тоже должны совпасть. Только память: после перезапуска ждать нечего. Запись —
//! одна на сделку с недостачей или разрывом. Нативная монета сюда не доходит: её замер ядру не шлют (exec/exit_gap.rs).
//! Кто вызывает: core/exit_gap.rs (meet), core/transfer_chain_fee.rs (credit_tax, on_fact).
//! От чего зависит: credit_shortfall.rs (shortfall_pct), blacklist.rs, engine.rs.
//! Настройки: через exit_gap.rs — guard.exit_gap_pct.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cost, CostKind, ExitGap, ExitTax, VenueId};

use super::engine::Core;

/// Что известно о сделке: замер продажи, ждущий факта, и налог перевода по факту (площадка, монета, %).
#[derive(Default)]
struct Wait {
    gap: Option<ExitGap>,
    fact: Option<(VenueId, Asset, Decimal)>,
}

static WAIT: LazyLock<Mutex<HashMap<String, Wait>>> = LazyLock::new(Default::default);

/// Налог перевода по факту, %: недостача зачисления сверх комиссии вывода, которую удержала биржа (не справочник).
/// Принимает: отправлено, комиссию из статуса вывода, тикер монеты, зачислено. None — комиссии нет, она не в монете или
/// недостачи нет. Ошибок нет.
pub fn credit_tax(
    sent: Decimal,
    fee: Option<&Cost>,
    coin: &str,
    credited: Decimal,
) -> Option<Decimal> {
    let f = fee.filter(|f| {
        f.kind == CostKind::WithdrawFee && f.paid_in.is_none() && !f.in_price && f.asset == coin
    })?;
    super::credit_shortfall::shortfall_pct(sent - f.amount, credited)
}

/// Замер с налогом по факту: факт этой площадки и монеты больше измеренного пробой. None — факт ничего не меняет.
fn with(g: &ExitGap, (venue, asset, pct): &(VenueId, Asset, Decimal)) -> Option<ExitGap> {
    let t = g.tax.as_ref()?;
    let ours = *venue == g.venue && *asset == g.asset && *pct > t.real_pct;
    ours.then(|| ExitGap {
        tax: Some(ExitTax {
            model_pct: t.model_pct,
            real_pct: *pct,
            by_credit: true,
        }),
        ..g.clone()
    })
}

/// Замер продажи сделки: факт уже пришёл — с ним; нет — замер запоминается до факта. Налог не измерен или уже по
/// зачислению — как есть. Ошибок нет.
pub(super) fn meet(g: ExitGap) -> ExitGap {
    if g.tax.as_ref().is_none_or(|t| t.by_credit) {
        return g;
    }
    let mut all = WAIT.lock().unwrap_or_else(|p| p.into_inner());
    let w = all.entry(g.deal_id.clone()).or_default();
    if let Some(f) = &w.fact {
        return with(&g, f).unwrap_or(g);
    }
    w.gap = Some(g.clone());
    g
}

/// Факт перевода сделки: налог по фактической комиссии (credit_tax). Замер её продажи уже был — разбирается заново;
/// нет — факт ждёт замера. Монета уже закрыта — второй заметки и уведомления нет. Ошибок нет.
pub async fn on_fact(core: &Core, deal: &str, venue: &VenueId, asset: &Asset, pct: Decimal) {
    let fact = (venue.clone(), asset.clone(), pct);
    let gap = {
        let mut all = WAIT.lock().unwrap_or_else(|p| p.into_inner());
        let w = all.entry(deal.to_string()).or_default();
        let gap = w.gap.take().and_then(|g| with(&g, &fact));
        w.fact = Some(fact);
        gap
    };
    if let Some(g) = gap
        && super::blacklist::manual(&core.inner.deps.settings, asset, &[]).is_none()
    {
        super::exit_gap::on_gap(core, g).await;
    }
}

#[cfg(test)]
#[path = "exit_gap_late_tests.rs"]
mod tests;
