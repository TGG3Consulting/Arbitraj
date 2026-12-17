//! Файл: core/cycle_fact.rs
//! Что делает: учёт факта сделки цикла DEX ↔ DEX (вынесено из cycle_deal.rs — размер файла, решение 257): исполненный
//! цикл — вложено, выручка, газ, approve и чаевые курсами адаптера, Closed; газ транзакции ошибки (и отмены, чаевые,
//! approve) — в затраты. Затраты — статьями по виду (deal_book.rs, решение 257).
//! Решение 567: режим займа (итог с кредитором) — вложено 0, выручка — прибыль, комиссия займа ProtocolFee (cycle_fact_flash.rs).
//! Решение 571: перед Closed — приход прибыли цикла в копилку выручки кошелька (proceeds_pot.rs credit, без ожидания).
//! Кто вызывает: core/cycle_deal.rs.
//! От чего зависит: deal.rs, deal_book.rs, deal_gas.rs (of_filled), gas_stats.rs, ledger.rs, convert.rs, core/types,
//! gateway/errors.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{CostKind, CycleTradeResult};
use crate::gateway::errors::GatewayError;

use super::deal::{Deal, Step};
use super::engine::Core;

/// Цикл исполнен: учёт по факту (вложено, выручка, газ — курсами адаптера), сделка Closed. Принимает: ядро, сделку,
/// итог. Ошибок нет.
pub(super) async fn filled(core: &Core, deal: &mut Deal, r: CycleTradeResult) {
    // Решение арбитра 29.11.2026: курсы адаптера в монете кассы сети — в USDT курсом плана (cycle_ledger.rs; BSC — 1).
    let k = super::cycle_ledger::of_deal(deal);
    let (base_usdt, bnb_usdt) = (r.base_usdt * k, r.bnb_usdt * k);
    if let Some(tx) = &r.trade.chain {
        super::gas_stats::record_cycle_tx(core, &deal.direction.asset, tx, bnb_usdt).await;
    }
    deal.invested = r.input * base_usdt;
    deal.proceeds = r.output * base_usdt;
    // Решение 567: режим займа — вложено 0, выручка — прибыль, комиссия займа (cycle_fact_flash.rs).
    if r.lender.is_some() {
        let cash = super::net_cash::label_venue(core, &deal.direction.buy_on);
        super::cycle_fact_flash::book(deal, &r, base_usdt, &cash);
    }
    // Решение 571: прибыль цикла в базе — в копилку выручки кошелька (приход — до записи Closed, без ожидания коммита).
    let gain = super::cycle_fact_flash::gain(&r);
    // Решение 219: комиссия — список; у цикла DEX — газ в BNB.
    // Решение 416: тикер газа — dex.gas_ticker площадки цикла (core/gas_ticker.rs). Не задана — газ не учтён, причина в
    // хронологии (после исполнения учёт не останавливается; адаптер без настройки до исполнения не доходит).
    let gas = match super::gas_ticker::at(&core.inner.deps.settings, &r.trade.request.venue) {
        Ok(g) => r.trade.fee_in(&g),
        Err(e) => {
            deal.note(format!("газ цикла не учтён: {e}"));
            Decimal::ZERO
        }
    };
    // Решение 236, дополнение: approve перед циклом, чаевые канала и газ их перевода (п. 6; факт транзакции) — тем же
    // курсом BNB адаптера.
    let extra_list = super::deal_gas::of_filled(&r.trade);
    let extra: Decimal = extra_list.iter().map(|w| w.bnb).sum();
    // Решение 257: статьи затрат по виду (газ цикла, approve, чаевые) — тем же курсом.
    super::deal_book::spend(deal, CostKind::Gas, gas * bnb_usdt);
    if bnb_usdt > Decimal::ZERO
        && let Some(tx) = &r.trade.chain
    {
        super::channel_cost_recovery::charged(deal, tx.hash, true, gas);
    }
    for w in &extra_list {
        if bnb_usdt > Decimal::ZERO
            && let Some(h) = w.tx_hash
        {
            super::channel_cost_recovery::charged(deal, h, w.what != "чаевые канала", w.bnb);
        }
        super::deal_book::spend(deal, w.kind, w.bnb * bnb_usdt);
    }
    let by = r.trade.executor.clone().unwrap_or_default();
    // Аудит Base/Ethereum: тикер газа площадки цикла (dex.gas_ticker), как deal_gas.rs.
    let g = gas_name(core, deal);
    let extra_t = if extra.is_zero() {
        String::new()
    } else {
        format!(", approve, чаевые канала и газ их перевода {extra} {g}")
    };
    deal.note(format!(
        "Цикл исполнен: вход {} → выход {} {} (газ {} {g}{extra_t}); исполнил: {by}",
        r.input, r.output, deal.direction.asset.ticker, gas
    ));
    deal.buy = Some(r.trade);
    super::proceeds_pot::credit(core, deal, gain, gain * base_usdt, bnb_usdt);
    super::ledger::finish(core, deal, Step::Closed, "цикл DEX ↔ DEX исполнен").await;
}

/// Газ транзакции ошибки (и отмены, занявшей nonce) — в затраты по курсу BNB плана и в статистику газа. Решение 236,
/// дополнение: и чаевые канала с газом их перевода (факт транзакции, п. 6), и газ approve до ошибки (GatewayError::approve_gas_bnb). Ошибок нет.
pub(super) async fn spend(core: &Core, deal: &mut Deal, bnb_usdt: Decimal, e: &GatewayError) {
    let g = gas_name(core, deal);
    if let Some(tx) = &e.tx {
        if bnb_usdt > Decimal::ZERO {
            if tx.gas_bnb.is_some() {
                super::channel_cost_recovery::charged(
                    deal,
                    tx.hash,
                    true,
                    tx.gas_bnb.unwrap_or_default(),
                );
            }
            if let Some(h) = tx.cancel_hash.filter(|_| tx.cancel_gas_bnb.is_some()) {
                super::channel_cost_recovery::charged(
                    deal,
                    h,
                    true,
                    tx.cancel_gas_bnb.unwrap_or_default(),
                );
            }
            if let Some(h) = tx.tip_hash.filter(|_| tx.tip_gas_bnb.is_some()) {
                super::channel_cost_recovery::charged(
                    deal,
                    h,
                    true,
                    tx.tip_gas_bnb.unwrap_or_default(),
                );
            }
        }
        super::gas_stats::record_cycle_tx(core, &deal.direction.asset, tx, bnb_usdt).await;
        let gas = tx.gas_bnb.unwrap_or(Decimal::ZERO) + tx.cancel_gas_bnb.unwrap_or(Decimal::ZERO);
        super::deal_book::spend(deal, CostKind::Gas, gas * bnb_usdt);
        deal.note(format!("Газ транзакции цикла: {gas} {g}"));
        if bnb_usdt > Decimal::ZERO
            && let Some(amount) = tx.tip_bnb
        {
            super::channel_cost_recovery::charged(
                deal,
                tx.tip_hash.unwrap_or(tx.hash),
                false,
                amount,
            );
        }
        if let Some(t) = tx.tip_bnb.filter(|t| !t.is_zero()) {
            super::deal_book::spend(deal, CostKind::ChannelTip, t * bnb_usdt);
            deal.note(format!("Чаевые канала цикла: {t} {g}"));
        }
        // Решение 236, дополнение п. 6: газ отдельной транзакции перевода чаевых (её квитанция, адаптер).
        if let Some(t) = tx.tip_gas_bnb.filter(|t| !t.is_zero()) {
            super::deal_book::spend(deal, CostKind::ChannelTip, t * bnb_usdt);
            deal.note(format!("Газ перевода чаевых цикла: {t} {g}"));
        }
    }
    if let Some(a) = e.approve_gas().filter(|a| !a.is_zero()) {
        super::deal_book::spend(deal, CostKind::ApproveGas, a * bnb_usdt);
        deal.note(format!("Газ approve перед циклом: {a} {g}"));
    }
}

/// Тикер газа площадки цикла для подписи (dex.gas_ticker, gas_ticker::at); не задан — «газовой монеты». Принимает: ядро,
/// сделку. Ошибок нет.
fn gas_name(core: &Core, deal: &Deal) -> String {
    super::gas_ticker::at(&core.inner.deps.settings, &deal.direction.buy_on)
        .unwrap_or_else(|_| "газовой монеты".into())
}
