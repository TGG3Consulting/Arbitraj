//! Файл: core/settlement_model.rs.
//! Что делает: считает прибыль полного маршрута в валюте учёта.
//! Кто вызывает: API и выбор исполнимого маршрута.
//! От чего зависит: снимки обеих сторон, комиссии и оценка расходов.
//! signal — ранний сигнал (prices.rs) без σ и запаса (найдено в живом боте 28.11.2026); evaluate/point_in — вход;
//! evaluate_in / point_in — с пределами предпроверки (коридор цены, предел продажи — settlement_limits.rs).
//! Минимум депозита расчётной монеты на бирже неизвестен — Stop и запрос deposit_min_ask (как check_deposit BSC).
//! Настройки: пара целевой сделки и расчётная пара исходной биржи.
pub use super::settlement_values::{Model, signal_amounts};
use super::settlement_values::{add, mul};
use super::{
    costs_source::{Live, Source},
    settlement,
    settlement_path::Leg,
};
use crate::core::{
    engine::Core,
    types::{Cost, CostKind, Direction, Side},
};
use rust_decimal::Decimal;
/// Строит обе стороны на текущих данных. Учитывает встречные заявки других сделок через Live,
pub async fn evaluate(core: &Core, d: &Direction, qty: Decimal) -> Result<Model, String> {
    evaluate_in(core, d, qty, None).await
}

/// Как evaluate, с пределами предпроверки (коридор цены, предел продажи — settlement_limits.rs). Принимает: ядро,
/// направление, объём, пределы (None — как evaluate). Ошибки: как у evaluate.
pub async fn evaluate_in(
    core: &Core,
    d: &Direction,
    qty: Decimal,
    lim: Option<&super::settlement_limits::Limits>,
) -> Result<Model, String> {
    point_in(core, d, qty, lim).await.map_err(|e| e.to_string())
}

/// Ранний сигнал денежного круга (prices.rs; найдено в живом боте 28.11.2026): та же модель на текущих данных, но без
/// σ и запаса на движение цены (reserve_quote = 0), как грубый спред BSC. Цены сигнала копят ряд σ (evaluate.rs), а
/// σ и запас обязательны для входа и исполнения (evaluate, point). Принимает: ядро, направление, объём.
/// Возвращает: модель с reserve_quote = 0. Ошибки: как у evaluate, кроме «σ ещё не измерена».
pub async fn signal(core: &Core, d: &Direction, qty: Decimal) -> Result<Model, String> {
    crate::gateway::quote_stage::settlement_if(true, model(core, d, qty, true, None, None))
        .await
        .map_err(|e| e.to_string())
}

/// Проверка выхода после покупки (settlement_cycle.rs): монета уже куплена — `bought` фактически на счёте (за вычетом
/// комиссии покупки в монете). Живой GPS 29.11.2026: раньше проверка звала evaluate(bought) — модель входа «покупала»
/// купленное заново: второй раз вычитала комиссию покупки в монете (held = qty − coin_fee) и требовала стакана покупки
/// на весь объём, коридора цены и пределов ордера покупки — выход занижался, отказ мог быть ложным. Теперь продаётся
/// ровно `bought`; цена покупки по стакану — только для единиц (резерв, курсы), без отказов стороны покупки.
/// Принимает: ядро, направление, купленное количество. Ошибки: как у evaluate, кроме проверок стороны покупки.
pub async fn after_buy(core: &Core, d: &Direction, bought: Decimal) -> Result<Model, String> {
    crate::gateway::quote_stage::settlement_if(
        true,
        model(core, d, bought, false, None, Some(bought)),
    )
    .await
    .map_err(|e| e.to_string())
}

/// Объём для подбора (settlement_entry.rs CashCurve) с пределами предпроверки (None — без них).
pub(super) async fn point_in(
    core: &Core,
    d: &Direction,
    qty: Decimal,
    lim: Option<&super::settlement_limits::Limits>,
) -> Result<Model, super::size::Fail> {
    crate::gateway::quote_stage::settlement_if(true, model(core, d, qty, false, lim, None)).await
}
/// signal = true — ранний сигнал: контекст без σ (dirctx.rs for_settlement_signal), запас 0. held = Some — монета уже
/// куплена (after_buy): продаётся ровно held, проверки стороны покупки не применяются.
async fn model(
    core: &Core,
    d: &Direction,
    qty: Decimal,
    signal: bool,
    lim: Option<&super::settlement_limits::Limits>,
    bought: Option<Decimal>,
) -> Result<Model, super::size::Fail> {
    use super::size::Fail;
    let market = super::settlement_market::Market::direction(core, d)?;
    market.accounting()?;
    let dex = market.dex.clone();
    let cex = &market.cex;
    let funding = d.buy_on == dex;
    if qty <= Decimal::ZERO
        || d.asset.contract.is_none()
        || d.asset.contract == market.asset.contract
    {
        return Err("Нужны положительный объём и токен, отличный от расчётного".into());
    }
    let wallet = super::dex_account::of_direction_now(core, d)
        .ok_or("Нет привязанного кошелька этого направления конверсии")?;
    let gw = core
        .inner
        .deps
        .gw
        .get_as(cex, None)
        .await
        .map_err(|e| e.message)?;
    if !gw.supports_settlement_order()
        || !gw.supports_settlement_withdrawal()
        || !gw.supports_settlement_credit()
    {
        return Err("Для биржи отсутствует восстанавливаемая конверсия/вывод".into());
    }
    let mut cx = if signal {
        super::dirctx::DirCtx::for_settlement_signal(core, d)?
    } else {
        super::dirctx::DirCtx::for_settlement(core, d)?
    };
    // Дополнение к аудиту 28.11.2026: коридор цены биржи и предел продажи предпроверки — в контекст этого объёма
    // (price_band::check ниже, costs_exit.rs — band_b и sell_max), как у обычной сделки.
    if let Some(l) = lim {
        l.apply(&mut cx);
    }
    if !cx.units_b_per_a.is_identity() {
        return Err(
            "Единицы целевого токена на двух площадках требуют подтверждённой отдельной сверки"
                .into(),
        );
    }
    market.token_network(core, &d.asset, !funding)?;
    let src = Live { core, src: None };
    let qa = src.quote(d, false, qty).await?;
    let worst = if bought.is_some() {
        // Покупка уже исполнена: сторона покупки только даёт единицы цены, отказов по ней нет.
        src.worst(d, false, qty, qa.avg_price)
            .unwrap_or(qa.avg_price)
    } else {
        if qa.fillable_qty < qty {
            return Err(Fail::TooLarge(
                "Покупка основного токена не покрыта ликвидностью".into(),
            ));
        }
        let worst = src.worst(d, false, qty, qa.avg_price)?;
        super::costs_quote::order_limits(&d.buy_on.0, cx.pair_a.as_ref(), qty, worst)?;
        super::price_band::check(&d.buy_on.0, cx.band_a.as_deref(), Side::Buy, worst)?;
        worst
    };
    let held = match bought {
        Some(b) => b,
        None => qty - super::costs_exit::coin_fee(&qa.costs, &d.asset.ticker),
    };
    let lines = qa.costs.iter().cloned().map(|c| (c, "A")).collect();
    let exit = super::costs_exit::quantities(&cx, &src, held, lines, None).await?;
    let dex_order = if funding { &qa } else { &exit.qb };
    if !crate::gateway::quote_stage::settlement_quote_supported(
        dex_order,
        crate::gateway::quote_stage::is_final(),
    ) {
        return Err(
            "Маршрут требует отдельно подтверждаемых разрешений или другого исполнителя DEX".into(),
        );
    }
    let worst_b = src.worst(d, true, exit.sell_qty, exit.qb.avg_price)?;
    let net = market.network(core, funding)?;
    let principal = mul(qty, qa.avg_price)?;
    let budget = mul(qty, worst)?;
    let proceeds = mul(exit.sell_qty, exit.qb.avg_price)?;
    let mut lines = exit.lines;
    if !funding {
        let wallet_gw = core
            .inner
            .deps
            .gw
            .get_as(&dex, Some(&wallet))
            .await
            .map_err(|e| e.message)?;
        let fee = wallet_gw
            .withdraw_cost(&net.asset, &cx.net_b, proceeds)
            .await
            .map_err(|e| e.message)?;
        lines.extend(
            fee.into_iter()
                .map(|c| (c, super::costs_types::RETURN_STAGE)),
        );
    }
    let cost_lines = lines
        .iter()
        .map(|(c, stage)| super::costs::CostLine {
            kind: c.kind,
            stage,
            amount: c.amount,
            asset: c.asset.clone(),
            usdt: None,
            in_price: c.in_price,
            in_qty: super::convert::in_coin(c, &d.asset.ticker),
            step: c.step.clone(),
        })
        .collect();
    let mut usdc = Decimal::ZERO;
    let mut buy_fee = Decimal::ZERO;
    let mut other = vec![];
    for (cost, stage) in lines {
        if cost.in_price
            || cost.amount.is_zero()
            || cost.kind == CostKind::StepRemainder
            || (super::convert::in_coin(&cost, &d.asset.ticker) && stage != "B")
        {
            continue;
        }
        if cost.amount < Decimal::ZERO || cost.paid_in.is_some() {
            return Err(
                "Нужен подтверждённый дебет монеты скидки или ребейта основной сделки".into(),
            );
        }
        use super::settlement_values::{Charge, charge};
        match charge(&market, d, stage, &cost.asset) {
            Charge::WalletCash => usdc = add(usdc, cost.amount)?,
            Charge::EntryQuote => buy_fee = add(buy_fee, cost.amount)?,
            Charge::Separate => other.push(cost),
        }
    }
    let (conversion, leg, invested, capital, final_quote) = if funding {
        let required = add(budget, usdc)?;
        let q = settlement::fund_for(core, &market, required).await?;
        let invested = add(q.net_quote, buy_fee)?;
        let capital = add(q.limit_quote, buy_fee)?;
        let leg = Leg::Fund {
            quote_budget: q.limit_quote,
            buy_amount: q.order_amount,
            maximum_price: q.limit_price,
            required_wallet_amount: required,
            target_qty: qty,
            sell_qty: exit.sell_qty,
            minimum_target_bid: worst_b,
        };
        (q, leg, invested, capital, proceeds)
    } else {
        let received = proceeds
            .checked_sub(usdc)
            .filter(|x| *x > Decimal::ZERO)
            .ok_or("Расходы превышают выручку расчётного актива")?;
        // Аудит 28.11.2026: как check_deposit у BSC (dirctx_venue.rs) — минимум неизвестен: сделки нет с явной причиной
        // (Stop, не TooSmall) и сразу запрос сведений монеты у биржи (решение 387, deposit_min_ask.rs).
        match net.deposit_min {
            None => {
                super::deposit_min_ask::ask(core, cex, &net.asset.ticker);
                return Err(Fail::Stop(format!(
                    "{}: минимум депозита {} неизвестен — сделки нет",
                    cex.0, net.asset.ticker
                )));
            }
            Some(min) if received < min => {
                return Err(Fail::TooSmall(format!(
                    "Выручка расчётного актива {received} меньше минимума депозита {min} {} на {}",
                    net.asset.ticker, cex.0
                )));
            }
            Some(_) => {}
        }
        let q = super::settlement_quotes::sell_point(core, &market, received).await?;
        let final_quote = q.net_quote;
        let leg = Leg::Return {
            available_amount: received,
            minimum_price: q.limit_price,
        };
        (
            q,
            leg,
            add(principal, buy_fee)?,
            add(budget, buy_fee)?,
            final_quote,
        )
    };
    let buy_unit = invested
        .checked_div(qty)
        .ok_or("Нет цены фактических единиц A в валюты учёта")?;
    let sell_unit = final_quote
        .checked_div(exit.sell_qty)
        .ok_or("Нет цены фактических единиц B в валюты учёта")?;
    let rates = super::convert::rates(
        &core.inner.deps,
        std::slice::from_ref(cex),
        vec![market.quote.clone()],
        &d.asset.ticker,
        buy_unit,
        &other,
    )
    .await?;
    let costs = other.iter().try_fold(Decimal::ZERO, |sum, c: &Cost| {
        let value = if c.asset == d.asset.ticker {
            mul(c.amount, sell_unit)?
        } else {
            super::convert::to_usdt(c, &rates)?
        };
        add(sum, value)
    })?;
    // Ранний сигнал — без запаса на движение цены (σ ещё может копиться); вход и исполнение — с запасом.
    let reserve = if signal {
        Decimal::ZERO
    } else {
        super::reserve::amount(
            cx.keep.ok_or("Нет горизонта перехода")?,
            final_quote,
            cx.closure_share,
            cx.units_b_per_a
                .to_buy(buy_unit)
                .map_err(|e| e.to_string())?,
            sell_unit,
        )
    };
    let profit = final_quote - invested - costs - reserve;
    Ok(Model {
        cost_lines,
        direction: d.clone(),
        source: cex.clone(),
        wallet,
        buy: qa,
        sell: exit.qb,
        buy_limit: worst,
        sell_limit: worst_b,
        sell_qty: exit.sell_qty,
        withdrawal_qty: exit.sent_a,
        credited_target: exit.arrive,
        conversion,
        leg,
        invested_quote: invested,
        capital_quote: capital,
        proceeds_quote: final_quote,
        other_costs_quote: costs,
        reserve_quote: reserve,
        profit_quote: profit,
    })
}
