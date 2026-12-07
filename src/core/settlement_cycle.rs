//! Файл: core/settlement_cycle.rs.
//! Что делает: связывает фактическую покупку целевой монеты, её перевод, продажу и конверсию выручки.
//! Кто вызывает: исполнитель и восстановление ранее открытой сделки.
//! От чего зависит: доказанные количества ордеров, идентичность рынка, журнал до POST; перевод зачисленного на
//! торговый счёт до продажи — settlement_to_trading.rs; отказ вывода монеты и несостоявшаяся продажа круга —
//! settlement_cycle_gate.rs (решение владельца 30.11.2026 «как на BSC»: проверки выгодности после покупки нет);
//! обратная конверсия USDC → USDT не прошла по нашей цене — settlement_convert_miss.rs («Ручное управление», T-SETTLE-IOC).
//! Настройки: допустимые цены исходного решения и актуальные сетевые ограничения.
use super::{
    deal::{Deal, Step},
    engine::Core,
    settlement_market::Market,
    settlement_state::Leg,
    settlement_target as target,
    types::Side,
};
use rust_decimal::Decimal;

pub const FIELD: &str = "settlement_cycle";
pub use super::settlement_mandate::Mandate;

pub(super) async fn save(core: &Core, d: &Deal) -> Result<(), String> {
    super::persist::save_deal(&core.inner.deps.db, d)
        .await
        .map_err(|e| e.to_string())?;
    super::ledger::save(core, d).await;
    crate::gateway::settlement_proofs::verify()
        .await
        .map_err(|e| e.message)
}

/// Результат одного прохода определяется сохранёнными ID. Каждая отправка предшествует только своей сверке.
pub async fn advance(
    core: &Core,
    deal: &mut Deal,
    p: &Mandate,
    retries_exhausted: bool,
) -> Result<(), String> {
    let m = &p.market;
    let d = &p.direction;
    let wallet = &p.wallet;
    if p.target_cex != super::venue_ticker::ticker_on(core, &d.asset, &m.cex)
        || p.target_dex != super::venue_ticker::ticker_on(core, &d.asset, &m.dex)
    {
        return Err("Изменился тикер целевого контракта на исходной площадке".into());
    }
    if d != &deal.direction
        || deal.dex_account.as_ref() != Some(wallet)
        || !m.identical(&Market::direction(core, d)?)
    {
        return Err("Исходный рынок, сделка или привязанный кошелёк изменились".into());
    }
    let funding = d.buy_on == m.dex;
    if !super::settlement_unit::ratio(core, d)?.is_identity() {
        return Err("Для единиц целевой монеты нужен отдельный подтверждённый пересчёт".into());
    }
    let (wallet_cash, mut cash_move, mut cash_sender_remainder) =
        super::settlement_cycle_fund::prepare(core, deal, p, funding).await?;
    let buy = super::settlement_request::request(core, &deal.id, p, Side::Buy, p.qty, p.buy_limit)
        .await?;
    let buy =
        super::settlement_accounts::entry(target::order(core, m, wallet, buy, !funding)).await?;
    let (buy_debit, bought) = target::amounts(
        &buy,
        &buy.trade.request.asset,
        if funding { &m.asset.ticker } else { &m.quote },
    )?;
    if !funding {
        deal.invested = buy_debit;
    }
    deal.buy = Some(buy.trade.clone());
    deal.qty = bought;
    deal.at = d.buy_on.clone();
    deal.step = Step::Transfer;
    save(core, deal).await?;
    if bought <= Decimal::ZERO {
        return Err("Целевая покупка не исполнена".into());
    }
    // Решение владельца 30.11.2026 «как на BSC»: проверки выгодности после покупки нет — монета всегда выводится,
    // решение о продаже — на площадке продажи (продажа круга; не исполнилась — обычная продажа, settlement_stuck.rs).
    let mut gas = Vec::new();
    let moving = super::settlement_transfer::move_token(
        core,
        &deal.id,
        (m, &d.asset),
        wallet,
        !funding,
        bought,
        &mut gas,
    )
    .await;
    // Газ откатов вывода из кошелька — в затраты сделки и при успехе, и при отказе (как у обычной сделки).
    let from = if funding { &m.dex } else { &m.cex };
    super::settlement_cycle_money::waste(core, deal, from, &mut gas).await;
    let moving = match moving {
        Ok(v) => v,
        Err(e) => return Err(super::settlement_cycle_gate::move_failed(core, deal, p, e).await),
    };
    deal.transfers = vec![moving.sent.clone(), moving.credit.clone()];
    deal.at = d.sell_on.clone();
    deal.qty = moving.credit.amount;
    deal.step = Step::Selling;
    save(core, deal).await?;
    if funding {
        // Решение Тиграна 28.11.2026: зачисленное — на торговый счёт до продажи (settlement_to_trading.rs).
        let on = super::settlement_to_trading::Store::Deal(&mut *deal);
        let to = (&m.dex, &m.cex);
        super::settlement_to_trading::ensure(core, on, to, &d.asset, &p.target_cex, &moving.credit)
            .await?;
    }
    // Решение 506: перед продажей круга — свежая котировка и порог BSC (итог ≥ 0); невыгодно — сразу застрявшая.
    if target::previous(core, m, &deal.id, wallet, &d.sell_on, Side::Sell)
        .await?
        .is_none()
    {
        super::settlement_cycle_gate::sell_gate(core, deal).await?;
    }
    let sell = super::settlement_request::request(
        core,
        &deal.id,
        p,
        Side::Sell,
        moving.credit.amount,
        p.sell_limit,
    )
    .await?;
    let sell = match target::order(core, m, wallet, sell, !funding).await {
        Ok(v) => v,
        Err(e) => return Err(super::settlement_cycle_gate::sell_failed(core, deal, p, e).await),
    };
    let (disposed, received) = target::amounts(
        &sell,
        &sell.trade.request.asset,
        if funding { &m.quote } else { &m.asset.ticker },
    )?;
    deal.sells = vec![sell.trade.clone()];
    if disposed.is_zero() {
        save(core, deal).await?;
        return Err(super::settlement_cycle_gate::sell_empty(core, deal).await);
    }
    deal.qty = moving
        .credit
        .amount
        .checked_sub(disposed)
        .filter(|v| *v >= Decimal::ZERO)
        .ok_or("Продажа превысила кредит сделки")?;
    let mut remaining_cash = Decimal::ZERO;
    if funding {
        deal.proceeds = received;
        remaining_cash = wallet_cash
            .checked_sub(buy_debit)
            .filter(|v| *v >= Decimal::ZERO)
            .ok_or("Расход превысил фактическое финансирование")?;
    }
    save(core, deal).await?;
    // Решение владельца 30.11.2026 (T-SETTLE-IOC): конверсия USDC → USDT не прошла по нашей цене — «Ручное управление».
    let mut miss = None;
    if !funding && received > Decimal::ZERO {
        let Leg::Return { minimum_price, .. } = p.leg else {
            return Err("Нет исходной цены обратной конверсии".into());
        };
        let plan = p.plan(
            &deal.id,
            Leg::Return {
                available_amount: received,
                minimum_price,
            },
        );
        let mut gas = Vec::new();
        let path = super::settlement_path::run(core, &plan, &mut gas).await;
        super::settlement_cycle_money::waste(core, deal, &m.dex, &mut gas).await;
        let back = super::settlement_convert_miss::returned(
            core,
            m,
            &plan,
            path,
            minimum_price,
            retries_exhausted,
        )
        .await?;
        deal.proceeds = back.credited;
        remaining_cash = back.held;
        miss = back.miss;
        if let Some(moving) = &back.movement {
            cash_sender_remainder =
                super::settlement_cycle_money::withdrawal_remainder(received, moving)?;
        }
        cash_move = back.movement;
    }
    let source_remainder = super::settlement_cycle_money::withdrawal_remainder(bought, &moving)?;
    deal.plan["settlement_residuals"] = serde_json::json!({"target_sender":source_remainder,"target_receiver":deal.qty,"cash_sender":cash_sender_remainder,"cash_receiver":remaining_cash,"cash_sender_venue":if funding{&m.cex}else{&m.dex},"cash_receiver_venue":if funding{&m.dex}else{&m.cex}});
    deal.spent =
        super::settlement_cycle_money::fees(core, p, &buy, &sell, &moving, cash_move.as_ref())
            .await?
            + super::settlement_cycle_money::wasted(deal);
    let usdc_credited = cash_move
        .as_ref()
        .filter(|_| !funding)
        .map(|x| x.credit.amount);
    if let Some(x) = cash_move {
        deal.transfers.extend([x.sent, x.credit]);
    }
    if let Some(miss) = miss {
        // Остановка — у исполнителя (settlement_run.rs follow → settlement_convert_miss::halt_if_marked).
        let trades = (&buy.trade, &sell.trade);
        let why = super::settlement_convert_miss::mark(
            core,
            deal,
            m,
            trades,
            bought,
            usdc_credited,
            miss,
        )
        .await;
        save(core, deal).await?;
        return Err(why);
    }
    super::settlement_convert_miss::clear(deal);
    save(core, deal).await?;
    // Как у BSC: остатки нормального исполнения — балансы счетов, сделка закрывается итогом (settlement_close.rs);
    // продаваемый остаток монеты — позиция застрявшей монеты (settlement_rest.rs); ошибка — неподтверждённая выручка.
    let residuals = super::settlement_close::Residuals {
        target_sender: source_remainder,
        cash_sender: cash_sender_remainder,
        cash_receiver: remaining_cash,
    };
    super::settlement_close::settle(core, deal, &residuals, sell.trade.avg_price, bought).await?;
    save(core, deal).await
}
