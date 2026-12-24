//! Файл: venues/bsc_dex/closed/tip_rule.rs
//! Что делает: сколько прибыли покупки отдать чаевыми сверх нижних. Правило одно из двух, вместе не платятся:
//! - матрица площадки (решение 643) — процент ступени от всей ожидаемой чистой прибыли, как у каналов BSC (send/matrix_plan.rs):
//!   после чаевых остаётся не меньше порога, сумма не больше объёма, на котором взят курс монеты газа; не выходит — чаевых сверх
//!   нижних нет. Предел суммы send.buy_tip_max_usd необязателен;
//! - доля прибыли сверх порога (решение 627) — матрица выключена или не задана; предел суммы обязателен.
//!
//! Кто вызывает: closed/price.rs. От чего зависит: settings/{tip_matrix, venue_tips}.rs, gateway/tip_budget.rs.
//! Настройки: send.tip_matrix_enabled, send.tip_matrix, send.buy_tip_share_pct, send.buy_tip_max_usd [площадка].

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::gateway::tip_budget::ProfitBudget;
use crate::settings::tip_matrix::Matrix;

use super::super::ctx::Ctx;

/// Правило чаевых покупки.
#[derive(Debug, Clone)]
pub enum Pay {
    /// Ступени прибыли и необязательный предел суммы.
    Matrix(Arc<Matrix>, Option<Decimal>),
    /// Доля прибыли сверх порога, %; предел суммы.
    Share(Decimal, Decimal),
}

impl Pay {
    /// Читает правило. None — чаевые нижние. Ошибок нет.
    pub fn read(ctx: &Ctx) -> Option<Self> {
        let max = ctx.dec("send.buy_tip_max_usd").ok();
        if let Some(table) = ctx.settings.venue_tips(ctx.place.id) {
            return Some(Self::Matrix(table, max));
        }
        let pct = ctx.dec("send.buy_tip_share_pct").ok().filter(|p| *p > Decimal::ZERO)?;
        Some(Self::Share(pct, max?))
    }

    /// Сумма чаевых сверх нижних. Принимает: прибыль, порог, бюджет сделки. None — не платятся. Ошибок нет.
    pub fn usd(&self, profit: Decimal, floor: Decimal, budget: &ProfitBudget) -> Option<Decimal> {
        let room = profit.checked_sub(floor)?;
        let usd = match self {
            Self::Share(pct, max) => {
                room.checked_mul((*pct).min(Decimal::ONE_HUNDRED))?.checked_div(Decimal::ONE_HUNDRED)?.min(*max)
            }
            Self::Matrix(table, max) => {
                let tip = table.tip_usdt(profit);
                let tip = max.map_or(tip, |m| tip.min(m));
                Some(tip).filter(|t| *t <= budget.rate_capacity_usdt.map_or(room, |depth| room.min(depth)))?
            }
        };
        (usd > Decimal::ZERO).then_some(usd)
    }
}
