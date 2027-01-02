//! Файл: core/relay_value.rs
//! Что делает: оценка перегона застрявшей монеты на другую площадку (режим «Перегон», решение 37) — чистая выручка в
//! USDT. Решение 118 (Я-14): у биржи-отправителя комиссия вывода, минимум и максимум вывода — из справочника сетей
//! ядра (без запроса к бирже: у MEXC это ~5.6 МБ config/getall на каждую оценку), налог перевода — transfer_tax.rs;
//! у биржи-получателя — минимальный депозит из справочника (неизвестен — перегона туда нет). У кошелька DEX —
//! стоимость перевода через шлюз (газ и налог считает кошелёк, к бирже запроса нет).
//! Решение 222: приход на биржу-цель — пыль по правилам пары (dust.rs) — выручка 0.
//! Кто вызывает: core/relay_part_target.rs, core/relay_target.rs (arrival), core/manual_price.rs (arrival).
//! От чего зависит: deposit_min_ask.rs (решение 387), dirctx_venue.rs (справочник сетей, свежесть), transfers.rs (сеть BSC), transfer_tax.rs,
//! costs_withdraw.rs (точность вывода), trade_ops.rs (выручка продажи), convert.rs.
//! Решение 253 (д), дополнение: затраты вывода с биржи — с поправкой по факту прошлого перевода (withdraw_seen.rs,
//! transfer.seen_cost), как в расчёте сделки. Решение 413: удержание биржи-цели при зачислении (deposit_hold.rs).
//! Решение 417: value_parts — та же оценка и выручка цели до затрат с её средней (для запаса на движение цены за
//! перевод, relay_reserve.rs); value_at — как раньше (кнопка «Продать и перегнать», manual_relay.rs).
//! Аудит Base/Ethereum (28.11.2026): net, proceeds и avg — в единице учёта (ledger_rate.rs, живой курс конверсии);
//! cash — в монете цели. Курса нет — оценки нет.
//! Решение 682: на цель уже едут или там продаются наши монеты — выручка после них (return_depth.rs).
//! Решение 770: value_in — за валюту пары, в которой монету там продадут (relay_target.rs Leg), по курсам сделки; cash — в этой валюте и с комиссией, взятой ею же.
//! Настройки: venue.quote_asset, venue.networks_stale_s (через dirctx_venue.rs), cex_cex.untaxed_ok (через transfer_tax.rs).

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cost, CostKind, DexAccountId, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;

use super::convert;
use super::dirctx_venue as venue;
use super::engine::{Core, rd};
use super::relay_target::Leg;

/// Затраты вывода qty монеты с биржи `from` по справочнику ядра, с проверкой минимума и максимума вывода.
/// Ошибки: текст — сети нет в справочнике или он устарел, комиссия неизвестна, сумма вне пределов, налог не измерен.
fn cex_costs(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
    net: &str,
    qty: Decimal,
) -> Result<(Decimal, Vec<Cost>), String> {
    let info = venue::network(core, from, a, net).ok_or_else(|| {
        format!(
            "{}: сети {net} у {} нет в справочнике сетей",
            from.0, a.ticker
        )
    })?;
    venue::fresh(core, &info)?;
    let amounts =
        super::withdraw_amount::for_network(qty, Some(&info)).map_err(|e| e.to_string())?;
    let qty = amounts
        .as_ref()
        .map(|a| a.debit)
        .unwrap_or_else(|| super::costs_withdraw::floor_precision(qty, Some(&info)));
    let wire = amounts.map_or(qty, |a| a.wire);
    if let Some(min) = info.withdraw_min
        && wire < min
    {
        return Err(format!("вывод {qty} меньше минимума {min}"));
    }
    if let Some(max) = info.withdraw_max
        && !max.is_zero()
        && wire > max
    {
        return Err(format!("вывод {qty} больше максимума {max}"));
    }
    // Решение 199: фиксированная + доля суммы вывода.
    let fee = info.fee_for(qty).ok_or_else(|| {
        format!(
            "{}: комиссия вывода {} в сети {net} неизвестна",
            from.0, a.ticker
        )
    })?;
    // Решение 495: перегон застрявшей монеты — монета сделки (transfers::send_trade), налог по замеру.
    let pct = super::transfer_tax::pct(core, to, a, super::transfer_tax::Carry::Deal)?;
    let tax = (qty - fee).max(Decimal::ZERO) * pct / Decimal::ONE_HUNDRED;
    let dir = vec![
        Cost::new(CostKind::WithdrawFee, fee, a.ticker.clone(), false),
        Cost::new(CostKind::TransferTax, tax, a.ticker.clone(), false),
    ];
    // Решение 253 (д), дополнение: та же поправка по факту прошлого перевода, что в расчёте сделки (withdraw_seen.rs).
    Ok((
        qty,
        super::withdraw_seen::adjust_route(core, (from, Some(to)), a, &info, pct, qty, dir),
    ))
}

/// Минимальный депозит биржи `to` по справочнику ядра. У DEX ограничений нет.
/// Ошибки: текст — сети нет в справочнике, минимум неизвестен, приход меньше минимума.
fn deposit_ok(core: &Core, to: &VenueId, a: &Asset, arrive: Decimal) -> Result<(), String> {
    if is_dex(core, to) {
        return Ok(());
    }
    let net = super::transfers::network(core, a, to)?;
    let info = venue::network(core, to, a, &net).ok_or_else(|| {
        format!(
            "{}: сети {net} у {} нет в справочнике сетей",
            to.0, a.ticker
        )
    })?;
    match info.deposit_min {
        None => {
            // Решение 387: сведения монеты у биржи-получателя — запросом сразу (deposit_min_ask.rs).
            super::deposit_min_ask::ask(core, to, &info.asset.ticker);
            Err(format!("{}: минимальный депозит неизвестен", to.0))
        }
        Some(min) if arrive < min => Err(format!(
            "приход {arrive} меньше минимального депозита {min} на {}",
            to.0
        )),
        Some(_) => Ok(()),
    }
}

/// Площадка — DEX. Ошибок нет.
fn is_dex(core: &Core, v: &VenueId) -> bool {
    rd(&core.inner.kinds)
        .iter()
        .any(|(id, k)| id == v && *k == VenueKind::Dex)
}

/// Чистая выручка (USDT) при перегоне qty с `from` на `to` и продаже там. Решение 220: продажа на `to` котируется
/// кошельком, которым она пойдёт (`acc_to` — dex_account::for_relay; None — `to` биржа). Ошибка — текст причины.
pub async fn value_at(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
    qty: Decimal,
    acc_to: Option<&DexAccountId>,
) -> Result<Decimal, String> {
    value_parts(core, from, to, a, qty, acc_to)
        .await
        .map(|p| p.net)
}

/// Решение 417: оценка перегона по частям — для запаса на движение цены за перевод (relay_reserve.rs).
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    /// Чистая выручка (USDT) — то же, что value_at.
    pub net: Decimal,
    /// Выручка продажи на цели до затрат: приход × средняя котировки цели (приход-пыль — 0), в единице учёта.
    pub proceeds: Decimal,
    /// Quote-currency cash available on the target after its sale fee (в монете цели — бюджет возврата; решение 770: в валюте пары, за которую продали).
    pub cash: Decimal,
    /// Средняя котировки продажи на цели в USDT за единицу отправителя (для сравнения с продажей здесь).
    pub avg: Decimal,
    /// Решение 682: выручки нет только потому, что глубину цели займут наши же сделки (return_depth.rs), — не пыль.
    pub crowded: bool,
}

/// Как value_at, с выручкой цели до затрат и средней (решение 417). Принимает и ошибки: как value_at.
pub async fn value_parts(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
    qty: Decimal,
    acc_to: Option<&DexAccountId>,
) -> Result<Parts, String> {
    value_parts_s(core, from, to, a, qty, acc_to, None, None)
        .await
        .map(|(p, _)| p)
}

/// Решение 528: как value_parts, но продаётся на цели только часть `sell` (монет отправителя, ≤ qty): min(приход
/// всего qty, sell в единицах цели); затраты перевода — на всё qty, непроданное — 0. None — всё (как
/// value_parts, байт в байт). Принимает и ошибки: как value_parts.
/// Решение 682: `ahead` — сколько на цели раньше нас продадут другие наши сделки; None — никого, расчёт прежний. Второе в
/// ответе — сколько монет отправителя достанется глубины, если меньше прихода (только при соседях).
#[allow(clippy::too_many_arguments)]
pub async fn value_parts_s(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
    qty: Decimal,
    acc_to: Option<&DexAccountId>,
    sell: Option<Decimal>,
    ahead: Option<&super::return_depth::Ahead>,
) -> Result<(Parts, Option<Decimal>), String> {
    value_in(core, from, to, a, qty, acc_to, sell, ahead, &Leg::default()).await
}

/// Решение 770: то же за валюту пары `leg` в валюте сети сделки, по курсам её входа; курсов нет — валюта одна, прежний счёт. Соседи (`ahead`) — со своей парой и курсами: те же, что у
/// `leg`. Ошибки: как у value_parts; нет K.
#[allow(clippy::too_many_arguments)]
pub async fn value_in(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
    qty: Decimal,
    acc_to: Option<&DexAccountId>,
    sell: Option<Decimal>,
    ahead: Option<&super::return_depth::Ahead>,
    leg: &Leg,
) -> Result<(Parts, Option<Decimal>), String> {
    let unit = leg.unit.as_ref();
    let (arrive, costs, units) = leg.arrival(core, (from, to), a, qty).await?;
    // Продаётся min(приход, S в единицах цели): затраты перевода в монете уже вычтены из прихода всего qty.
    let arrive = match sell {
        Some(s) if s < qty => arrive.min(units.to_sell(s)?),
        _ => arrive,
    };
    let full = arrive;
    let (v, q, arrive) = match ahead {
        None if unit.is_some() => {
            let got = super::trade_ops::sell_quote_unit(core, acc_to, to, a, &leg.cash, arrive, None, None, unit).await;
            let (_, (v, q, _)) = got.map_err(|e| e.message)?;
            (v, q, arrive)
        }
        None => {
            let (v, q) = super::trade_ops::sell_value(core, acc_to, to, a, arrive).await?;
            (v, q, arrive)
        }
        Some(x) => x.sell(core, acc_to, to, a, arrive).await?,
    };
    let part = if arrive < full {
        Some(units.to_buy(arrive)?)
    } else {
        None
    };
    // Решение 222: приход меньше шага / minQty / minNotional пары цели (dust.rs, решение 66) — продать там нельзя,
    // выручка 0 (остаются только затраты перевода — перегон не окупается).
    let on_to = super::venue_ticker::ticker_on(core, a, to);
    let (v, proceeds) = if super::dust::is_dust(core, to, &on_to, &leg.cash, arrive, q.own_price().get()) {
        (Decimal::ZERO, Decimal::ZERO)
    } else {
        (v, arrive * q.avg_price)
    };
    let quote = match unit {
        Some(u) => u.d().to_string(),
        None => crate::settings::venue_quotes::base(&core.inner.deps.settings, At { venue: Some(&from.0), coin: None })
            .map_err(|e| e.message)?,
    };
    let cex: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    let rates = convert::rates(
        &core.inner.deps,
        &cex,
        vec![quote],
        &a.ticker,
        units.to_sell(q.avg_price)?,
        &costs,
        unit,
    )
    .await?;
    // Аудит Base/Ethereum (28.11.2026): «здесь против цели» — в единице учёта (ledger_rate.rs). v (sell_value) уже в
    // ней; затраты в монете отправителя — по курсу from, в монете сделки (по цене цели) — по курсу to, прочие валюты
    // convert дал в USDT. Монета площадок = единица учёта (BSC) — курс 1, итог как раньше.
    let (mut at_from, mut at_to, mut other) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for c in costs
        .iter()
        .filter(|c| !c.in_price && !convert::in_coin(c, &a.ticker))
    {
        let amount = convert::to_usdt(c, &rates)?;
        if rates.prices.contains_key(&c.asset) {
            other += amount;
        } else if c.asset == a.ticker {
            at_to += amount;
        } else {
            at_from += amount;
        }
    }
    let out = v - at_from - at_to - other;
    let p = Parts {
        net: out,
        proceeds,
        cash: if proceeds > Decimal::ZERO {
            super::manual_price::paid_cash(core, to, leg.d(), &q, arrive)?.1
        } else {
            Decimal::ZERO
        },
        // relay_reserve сравнивает цену цели с ценой продажи здесь: обе за единицу from, в единице учёта.
        avg: units.to_sell(q.avg_price)?,
        crowded: false,
    };
    Ok((p, part))
}

/// Token quantity after both sides' deductions, together with costs paid outside the token.
pub(super) async fn arrival(
    core: &Core,
    from: &VenueId,
    to: &VenueId,
    a: &Asset,
    qty: Decimal,
    wallet: Option<&DexAccountId>,
) -> Result<(Decimal, Vec<Cost>, super::settlement_unit::UnitRatio), String> {
    let units = super::credit_expect::units(core, from, to, a)?;
    let net = super::transfers::network(core, a, from)?;
    let (send_qty, costs) = if is_dex(core, from) {
        let gw = core
            .inner
            .deps
            .gw
            .get_as(from, wallet)
            .await
            .map_err(|e| e.message)?;
        // Решение 211: площадке — её тикер монеты; затраты — обратно в имя ядра.
        let on = super::venue_ticker::on_venue(core, a, from);
        let c = gw
            .withdraw_cost(&on, &net, qty)
            .await
            .map_err(|e| e.message)?;
        (qty, super::venue_ticker::costs_back(core, a, from, c))
    } else {
        cex_costs(core, from, to, a, &net, qty)?
    };
    // Решение 413 (t198): удержание биржи-цели при зачислении — как в расчёте сделки (deposit_hold.rs).
    let costs = super::deposit_hold::add(core, to, a, send_qty, costs);
    let coin: Decimal = costs
        .iter()
        .filter(|c| !c.in_price && convert::in_coin(c, &a.ticker))
        .map(|c| c.amount)
        .sum();
    let arrive = units.to_sell(send_qty - coin)?;
    deposit_ok(core, to, a, arrive)?;
    Ok((arrive, costs, units))
}
