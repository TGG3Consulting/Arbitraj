//! Файл: core/usdt_return_circle_cost.rs
//! Что делает: затраты возврата выручки путём денежного круга (решение арбитра 29.11.2026) для оценки: газ и удержания вывода USDC с кошелька (withdraw_cost адаптера) в
//! USDT, минимум депозита биржи круга; конверсия USDC→USDT уже в выручке цели (relay_value.rs — ledger_rate).
//! relay_cost — для перегона застрявшей монеты на площадку DEX в другой монете (relay.rs, manual_relay.rs).
//! Решение 03.12.2026 (шаг 4, часть 1): сам возврат путём круга (usdt_return_circle.rs) удалён; relay_cost остаётся,
//! пока его читает оценка перегона (relay.rs, manual_relay.rs) — удаляется в части 2. На BSC relay_cost = 0.
//! Кто вызывает: relay.rs, manual_relay.rs (relay_cost).
//! От чего зависит: settlement_market.rs (Market, network), ledger_rate.rs, fills.rs (usdt), deposit_min_ask.rs,
//! usdt_return_deal.rs (wanted), manual_price.rs (needs_individual_return).
//! Настройки: нет своих (usdt_return.mode — через usdt_return_deal::wanted).

use rust_decimal::Decimal;

use super::deal::Deal;
use super::engine::Core;
use super::settlement_market::Market;
use super::types::{Asset, Cost, DexAccountId, VenueId};
use crate::settings::evm_profiles::LEDGER_QUOTE;

/// Актив и имя сети отправляющего кошелька для оценки того же вывода, который исполняет settlement_transfer.
pub(super) fn wallet_leg(core: &Core, m: &Market) -> Result<(Asset, String), String> {
    let asset = m.asset_on(core, &m.asset, &m.dex);
    let network = m.transfer_network(core, &asset, &m.dex)?;
    Ok((asset, network))
}

/// Что делает: затраты возврата `cash` (монета DEX `dex`) путём круга на биржу `cex` — для оценки продажи и перегона.
/// Газ и удержания вывода с кошелька (withdraw_cost адаптера) — в USDT; минимум депозита биржи круга. Принимает: ядро,
/// (площадка DEX, биржа возврата), кошелёк, сумму. Возвращает: USDT. Ошибки: рынок круга не собран, нет кошелька,
/// минимум депозита неизвестен или больше суммы, нет курса затрат.
pub async fn cost(
    core: &Core,
    (dex, cex): (&VenueId, &VenueId),
    wallet: Option<&DexAccountId>,
    cash: Decimal,
) -> Result<Decimal, String> {
    let m = Market::new(core, dex, cex)?;
    m.accounting()?;
    let net = m.network(core, false)?;
    match net.deposit_min {
        None => {
            super::deposit_min_ask::ask(core, &m.cex, &net.asset.ticker);
            return Err(format!(
                "{}: минимум депозита {} неизвестен",
                m.cex.0, net.asset.ticker
            ));
        }
        Some(min) if cash < min => {
            return Err(format!(
                "выручка {cash} {} меньше минимума депозита {min} на {}",
                net.asset.ticker, m.cex.0
            ));
        }
        Some(_) => {}
    }
    let wallet = wallet.ok_or("нет кошелька DEX для возврата путём денежного круга")?;
    let gw = core
        .inner
        .deps
        .gw
        .get_as(dex, Some(wallet))
        .await
        .map_err(|e| e.message)?;
    let (asset, network) = wallet_leg(core, &m)?;
    let costs = gw
        .withdraw_cost(&asset, &network, cash)
        .await
        .map_err(|e| e.message)?;
    let mut total = Decimal::ZERO;
    for c in costs.iter().filter(|c| !c.in_price && !c.amount.is_zero()) {
        total += value(core, dex, &m, c).await?;
    }
    Ok(total)
}

/// Что делает: затраты будущего возврата выручки при перегоне сделки на площадку `to` (relay.rs, manual_relay.rs).
/// 0 — возврат не нужен (usdt_return.mode / флаг сделки), цель — площадка покупки, монета цели — единица учёта, или
/// затраты считает отдельный возврат группы (manual_price::needs_individual_return). Цель — DEX в другой монете:
/// путь круга собирается — его затраты (cost); не собирается — ошибка: вернуть выручку оттуда нечем.
/// Принимает: ядро, сделку, цель, кошелёк цели, выручку цели в её монете. Возвращает: USDT. Ошибки: как cost.
pub async fn relay_cost(
    core: &Core,
    deal: &Deal,
    to: &VenueId,
    wallet: Option<&DexAccountId>,
    cash: Decimal,
) -> Result<Decimal, String> {
    let buy = &deal.direction.buy_on;
    let quote = super::settlement_market::ticker(core, to);
    if to == buy
        || !quote.as_ref().is_ok_and(|q| q != LEDGER_QUOTE)
        || !super::daily_venue::is_dex(core, &to.0)
        || !super::usdt_return_deal::wanted(core, deal)
        || super::manual_price::needs_individual_return(core, deal)
    {
        return Ok(Decimal::ZERO);
    }
    if let Err(e) = Market::new(core, to, buy) {
        let q = quote.unwrap_or_default();
        return Err(format!(
            "возврат выручки {q} с {} на {}: путь денежного круга не собирается ({e})",
            to.0, buy.0
        ));
    }
    cost(core, (to, buy), wallet, cash).await
}

/// Затрата в USDT: в монете DEX — по курсу конверсии круга, прочие (газ) — по живой цене (fills::usdt). Ошибки: нет курса.
async fn value(core: &Core, dex: &VenueId, m: &Market, c: &Cost) -> Result<Decimal, String> {
    if c.asset == m.asset.ticker {
        return super::ledger_rate::to_ledger(core, dex, c.amount).await;
    }
    super::fills::usdt(core, dex, &m.asset.ticker, Decimal::ONE, c).await
}
