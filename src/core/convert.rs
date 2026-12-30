//! Файл: core/convert.rs
//! Что делает: перевод затрат в USDT по живым ценам (решения 35, 52): котируемая монета — как есть,
//! монета сделки — по её цене в этой сделке, любая другая валюта (BNB — газ и чаевые; промежуточная
//! монета маршрута, например на шаге «USDT → BNB») — котировкой шлюза по живому стакану биржи на нужное
//! количество (для BNB — стакан BNB-USDT BingX). Живой цены нет — затрату не перевести, сделки нет.
//! Решение 770: `unit` — валюта сети того, кто спрашивает (сделка, контекст расчёта); None — валюта одна, прежний счёт.
//! Кто вызывает: core/costs.rs, trade_ops.rs, fills.rs, relay.rs, gas_stats.rs.
//! От чего зависит: core/types, deps.rs (шлюз).
//! Настройки: нет своих (котируемая монета — venue.quote_asset читают вызывающие).

use std::collections::HashMap;

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cost, CostKind, Side, Unit, VenueId};

use super::deps::Deps;

// Решение 416 (ревью шага 1): тикер газа — настройка площадки DEX dex.gas_ticker (core/gas_ticker.rs), а не «BNB» в
// коде; `Cost.asset` газа и чаевых адаптер DEX пишет этим же тикером.

/// Монета газа как актив для подписки на стакан биржи (у нативной монеты нет адреса контракта). Принимает: тикер газа
/// (dex.gas_ticker). Ошибок нет.
pub fn gas_asset(gas: &str) -> Asset {
    Asset {
        chain: None,
        ticker: gas.to_string(),
        contract: None,
    }
}

/// Газ сети и чаевые канала: платятся монетой газа сети с кошелька (dex.gas_ticker; резерв на газ, risk.min_bnb_balance),
/// а не из монеты сделки — даже когда монета сделки сама монета газа (BNB на BSC, решение 62). Ошибок нет.
pub fn is_gas(k: CostKind) -> bool {
    matches!(
        k,
        CostKind::Gas
            | CostKind::ProtocolFee
            | CostKind::ApproveGas
            | CostKind::TransferGas
            | CostKind::WrapGas
            | CostKind::ChannelTip
    )
}

/// Затрата в монете сделки — уменьшает количество (комиссия биржи в монете, налог): та же валюта и не газ.
/// Газ в монете газа у сделки с этой же монетой — не в количестве, а в затратах (решение 62). Ошибок нет.
pub fn in_coin(c: &Cost, coin: &str) -> bool {
    c.asset == coin && !is_gas(c.kind)
}

/// Затрата перегона USDT (решение 34) в расчёте: вид UsdtReturn — кроме газа: газ перевода остаётся газом (платится из
/// резерва монеты газа кошелька, в количество монет не идёт — in_coin; предпроверка резерва его видит — решение 62). Обмен валют (решение 770) — своим видом.
/// Принимает: затрату стоимости вывода USDT. Возвращает: затрату для строки «возврат USDT». Ошибок нет.
pub fn usdt_return(mut c: Cost) -> Cost {
    if !is_gas(c.kind) && !matches!(c.kind, CostKind::SwapCex | CostKind::SwapDex) {
        c.kind = CostKind::UsdtReturn;
    }
    c
}

/// Курсы для перевода затрат одной сделки.
pub struct Rates {
    /// Котируемые монеты площадок сделки (venue.quote_asset) — равны валюте сети сделки (решение 530, net_cash::gate).
    pub quote: Vec<String>,
    /// Тикер монеты сделки и её цена в валюте учёта.
    pub coin: String,
    pub coin_price: Decimal,
    /// Живые цены остальных валют затрат (монета газа сети, промежуточные монеты), в валюте учёта за единицу.
    pub prices: HashMap<String, Decimal>,
}

/// Затрата в валюте учёта. Принимает: затрату, курсы. Ошибки: нет курса валюты затраты («не торгуем вслепую»).
pub fn to_usdt(c: &Cost, r: &Rates) -> Result<Decimal, String> {
    // rates и PlanCosts::rates намеренно не запрашивают курс для нулевой суммы.
    if c.amount.is_zero() {
        Ok(Decimal::ZERO)
    } else if r.quote.iter().any(|q| q == &c.asset) {
        Ok(c.amount)
    } else if c.asset == r.coin {
        Ok(c.amount * r.coin_price)
    } else if let Some(p) = r.prices.get(&c.asset) {
        Ok(c.amount * p)
    } else {
        Err(format!(
            "затрата {:?} в {} — нет живой цены для пересчёта в {}",
            c.kind,
            c.asset,
            r.quote
                .first()
                .map_or(super::net_cash::UNSET_LABEL, String::as_str)
        ))
    }
}

/// Сколько газовой монеты среди затрат (газ, approve, перевод, чаевые). Принимает: затраты, тикер газа. Ошибок нет.
pub fn bnb_total(costs: &[Cost], gas: &str) -> Decimal {
    costs
        .iter()
        .filter(|c| c.asset == gas)
        .map(|c| c.amount)
        .sum()
}

/// Цена валюты в USDT по живому стакану биржи: средняя цена покупки нужного количества. Тикер — один на все биржи:
/// только для валют, у которых площадка возникновения неизвестна (затраты сделки — BNB газа, промежуточные монеты);
/// площадка известна — convert_at::price_at (решение 211, ревью В7).
/// Принимает: зависимости, биржи (по порядку — первая ответившая), тикер, количество, валюту сети (шапка).
/// Возвращает: цену. Ошибки: ни одна биржа не дала свежую котировку (причины перечислены).
pub async fn price_of(
    deps: &Deps,
    cex: &[VenueId],
    ticker: &str,
    qty: Decimal,
    unit: Option<&Unit>,
) -> Result<Decimal, String> {
    let asset = Asset {
        chain: None,
        ticker: ticker.to_string(),
        contract: None,
    };
    let mut why = vec![];
    for v in cex {
        match quote_one(deps, v, &asset, qty, unit).await {
            Ok(p) => return Ok(p),
            Err(e) => why.push(e),
        }
    }
    Err(format!("нет живой цены {ticker}: {}", why.join("; ")))
}

/// Котировка одной биржи: средняя цена покупки qty по живому стакану. Принимает: зависимости, биржу, монету с тикером
/// этой биржи, количество, валюту сети (шапка). Ошибки: текст «биржа: причина» — шлюз, мало глубины, нулевая цена.
pub async fn quote_one(
    deps: &Deps,
    v: &VenueId,
    asset: &Asset,
    qty: Decimal,
    unit: Option<&Unit>,
) -> Result<Decimal, String> {
    let q = match deps.gw.get(v).await {
        Ok(a) => super::ask::Ask::of_coin(a.as_ref(), asset.clone(), &crate::core::types::Cash::Base, unit).price(Side::Buy, qty).await,
        Err(e) => Err(e),
    };
    match q {
        Ok(q) if q.fillable_qty >= qty && !q.avg_price.is_zero() => Ok(q.avg_price),
        Ok(q) => Err(format!(
            "{}: глубины {} {} < {qty}",
            v.0, asset.ticker, q.fillable_qty
        )),
        Err(e) => Err(format!("{}: {}", v.0, e.message)),
    }
}

/// Цена газовой монеты в USDT по живому стакану биржи. Принимает: зависимости, биржи, тикер газа (dex.gas_ticker),
/// количество, валюту сети (шапка). Ошибки: как у price_of.
pub async fn bnb_price(
    deps: &Deps,
    cex: &[VenueId],
    gas: &str,
    qty: Decimal,
    unit: Option<&Unit>,
) -> Result<Decimal, String> {
    price_of(deps, cex, gas, qty, unit).await
}

/// Собирает курсы для набора затрат: живая цена каждой валюты, кроме котируемых и монеты сделки,
/// на всё её количество в этих затратах; `unit` — валюта сети (шапка). Ошибки: нет живой цены хотя бы одной валюты.
pub async fn rates(
    deps: &Deps,
    cex: &[VenueId],
    quote: Vec<String>,
    coin: &str,
    coin_price: Decimal,
    costs: &[Cost],
    unit: Option<&Unit>,
) -> Result<Rates, String> {
    let mut need: HashMap<String, Decimal> = HashMap::new();
    for c in costs
        .iter()
        .filter(|c| !quote.contains(&c.asset) && c.asset != coin)
    {
        *need.entry(c.asset.clone()).or_default() += c.amount;
    }
    let mut prices = HashMap::new();
    for (ticker, qty) in need.into_iter().filter(|(_, q)| !q.is_zero()) {
        let price = price_of(deps, cex, &ticker, qty, unit).await.map_err(|e| {
            let sources = costs
                .iter()
                .filter(|c| c.asset == ticker && !c.amount.is_zero())
                .take(4)
                .map(|c| format!("{:?} {}", c.kind, c.amount.normalize()))
                .collect::<Vec<_>>()
                .join(", ");
            format!("валюта затрат {ticker}, строки расчёта (до 4): {sources}; {e}")
        })?;
        prices.insert(ticker, price);
    }
    Ok(Rates {
        quote,
        coin: coin.to_string(),
        coin_price,
        prices,
    })
}
