//! Файл: venues/bsc_dex/quote/cycle_bases_gate.rs
//! Что делает: решения 564, 566 (С6, С7) — налоги 0/0/0 каждого токена круга и ручной чёрный список coin.blocked;
//! перенесено дословно из cycle_bases.rs (решение 579, этап 3: cycle_bases.rs не больше 200 строк; поведение то же).
//! Решение 665: верх входа круга cap_usd — пара «DEX ↔ DEX», иначе площадка DEX, иначе система: как у плана сделки
//! (core/cycle_plan.rs), поэтому потолок займа можно поднять, не поднимая потолок сделок с биржами.
//! Решение 667: loan_usd — свой верх входа круга на займе (dex_dex.loan_max_usd); круги за свои деньги его не читают.
//! Кто вызывает: quote/cycle_scan_uni.rs (gate — через cycle_bases::gate), universe_ready.rs (cap_usd), cycle_bases.rs и
//! cycle_uni_memo.rs (top_usd).
//! От чего зависит: ctx.rs, check/state.rs (Checks через Quoting), quote/{cycle_wait, route_paths}.rs.
//! Настройки: money.max_per_trade_usd [пара DEX ↔ DEX, площадка DEX], dex_dex.loan_max_usd [площадка DEX], coin.blocked [монета], dex.chain [площадка DEX].

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::CheckState;
use crate::gateway::errors::GatewayResult;
use crate::settings::scope::Scope;
use crate::settings::venue_dir::{DirKind, VenueDir};

use super::super::ctx::Ctx;
use super::Quoting;
use super::cycle_wait::Kind;
use super::route_paths::RoutePath;

/// Верх входа круга, USD (см. шапку). Пара не задана — прежнее чтение области площадки. Ошибки: NotConfigured, Internal.
pub fn cap_usd(ctx: &Ctx) -> GatewayResult<Decimal> {
    let pair = VenueDir { venue: ctx.place.id, kind: DirKind::DexDex };
    ctx.settings.decimal_dir("money.max_per_trade_usd", Some(pair), ctx.at()).map_err(|e| ctx.tag(e))
}

/// Верх входа круга на займе, USD: dex_dex.loan_max_usd площадки; не задана — `own` (верх кругов за свои деньги). Ошибок нет.
pub fn loan_usd(ctx: &Ctx, own: Decimal) -> Decimal {
    ctx.dec("dex_dex.loan_max_usd").unwrap_or(own)
}

/// Верх входа круга режима, USD: займ — loan_usd, свои деньги — `own`. Одно правило у расчёта (cycle_bases.rs) и у памяти
/// сигналов (cycle_uni_memo.rs). Ошибок нет.
pub fn top_usd(ctx: &Ctx, own: Decimal, flash: bool) -> Decimal {
    if flash { loan_usd(ctx, own) } else { own }
}

/// Налоги 0/0/0 и coin.blocked каждого токена круга (С6, С7). Ошибки: Err(None) — налог не 0 (круг уходит);
/// Err(Some(ожидание)) — не проверен / заблокирован.
pub fn gate(ctx: &Ctx, q: &Quoting, path: &RoutePath) -> Result<(), Option<Kind>> {
    let mut tokens: Vec<Address> = path.steps.iter().map(|s| s.token_in).collect();
    tokens.sort();
    for t in tokens {
        if blocked(ctx, t) {
            return Err(Some(Kind::Blocked(t)));
        }
        match q.checks.coin(&t).map(|c| c.taxes) {
            Some(CheckState::Known(x)) if x.buy_pct.is_zero() && x.sell_pct.is_zero() && x.transfer_pct.is_zero() => {}
            Some(CheckState::Known(_)) => return Err(None),
            _ => return Err(Some(Kind::Tax(t))),
        }
    }
    Ok(())
}

/// Токен в ручном чёрном списке coin.blocked (решение 211 — область по адресу; у сети dex.chain — и «адрес@сеть»).
/// Ошибок нет.
pub fn blocked(ctx: &Ctx, t: Address) -> bool {
    let mut ids = vec![format!("{t:#x}")];
    if let Ok(net) = ctx.text("dex.chain") {
        ids.push(format!("{t:#x}@{net}"));
    }
    ids.into_iter().any(|id| ctx.settings.get_exact("coin.blocked", &Scope::Coin(id)).and_then(|v| v.as_bool()) == Some(true))
}
