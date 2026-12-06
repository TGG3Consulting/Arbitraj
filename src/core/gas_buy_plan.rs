//! Файл: core/gas_buy_plan.rs
//! Что делает: решение 497 (spec-T Б, Р13.2) — план «Купить газ» до вопроса «Да»: купить монету газа (dex.gas_ticker
//! площадки DEX; она же нативная монета сети dex.native_ticker, решение 62) на бирже на заданную сумму USDT и вывести
//! её по сети BSC на кошелёк DEX. Все данные — от биржи и из справочников ядра (данные API бирж): стакан для ордера
//! (exec_book.rs — тот же снимок и та же свежесть, что у ордера), правила пары (шаг, minQty, minNotional — справочник
//! пар биржи), комиссия тейкера (план комиссии снимка), сеть вывода, минимум, комиссия, точность и «вывод включён» —
//! coin_networks_of биржи (свежий запрос). Количество — наибольшее, при котором списание по худшему уровню стакана
//! (qty × худшая цена) не больше суммы (решение 66: бюджет по наибольшему списанию), вниз до шага пары.
//! Ожидаемое зачисление = количество − торговая комиссия в монете − комиссия вывода, вниз до точности вывода.
//! Отказы — с числами биржи: меньше минимума ордера, меньше минимума вывода, вывод закрыт, нет данных.
//! Кто вызывает: core/gas_buy.rs (перед покупкой — заново), notify (вопрос «Да» — tg_commands.rs).
//! От чего зависит: exec_book.rs, dirctx_venue.rs (pair_rules), transfers.rs (network), costs_withdraw.rs,
//! native.rs, gas_ticker.rs, chain.rs, venue_ticker.rs, gateway/frozen.rs (deepest), settings/accounts.
//! Настройки: свои — нет (через вызываемые: venue.book_stale_ms, venue.bsc_network, dex.gas_ticker,
//! dex.native_ticker, dex.native_wrapped).

use rust_decimal::Decimal;

use crate::core::types::{
    Asset, CoinNetworkInfo, CostKind, DexAccountId, PriceLevel, Side, VenueId,
};
use crate::gateway::contract::VenueKind;

use super::engine::{Core, rd};

/// План покупки газа.
#[derive(Debug, Clone)]
pub struct Plan {
    pub cex: VenueId,
    pub dex: VenueId,
    pub wallet: DexAccountId,
    /// Имя кошелька (маппинг кошельков).
    pub name: String,
    /// Монета газа в виде ядра (нативная монета сети: тикер и адрес обёртки).
    pub asset: Asset,
    /// Тикер монеты газа у биржи.
    pub ticker: String,
    pub usdt: Decimal,
    /// Количество покупки (вниз до шага пары).
    pub qty: Decimal,
    /// Средняя цена по стакану.
    pub avg: Decimal,
    /// Худший уровень (лимит ордера, решение 262).
    pub worst: Decimal,
    /// Торговая комиссия в монете газа.
    pub trade_fee: Decimal,
    /// Сеть вывода биржи.
    pub net: CoinNetworkInfo,
    /// Комиссия вывода.
    pub withdraw_fee: Decimal,
    /// Сколько придёт на кошелёк.
    pub arrives: Decimal,
}

/// Что делает: наибольшее количество, при котором списание по худшему уровню (qty × цена самого глубокого нужного
/// уровня) не больше суммы. Принимает: уровни продажи (asks, от лучшей цены), сумму, шаг пары. Возвращает:
/// (количество вниз до шага, худшая цена); None — ни одного шага не купить. Ошибок нет.
pub fn size(asks: &[PriceLevel], usdt: Decimal, step: Decimal) -> Option<(Decimal, Decimal)> {
    if step <= Decimal::ZERO || usdt <= Decimal::ZERO {
        return None;
    }
    let mut cum = Decimal::ZERO;
    let mut best: Option<(Decimal, Decimal)> = None;
    for l in asks {
        if l.price <= Decimal::ZERO {
            continue;
        }
        let q = ((cum + l.qty).min(usdt / l.price) / step).floor() * step;
        if q > cum {
            best = Some((q, l.price));
        }
        cum += l.qty;
        if usdt / l.price <= cum {
            break;
        }
    }
    best.filter(|(q, _)| *q > Decimal::ZERO)
}

/// Что делает: сколько придёт на кошелёк. Принимает: сумму вывода (уже вниз до точности), комиссию вывода, минимум
/// вывода биржи. Возвращает: Ok(придёт); Err(придёт, не меньше нуля) — меньше минимума вывода или ничего. Ошибок нет.
pub fn arrival(wire: Decimal, fee: Decimal, min: Decimal) -> Result<Decimal, Decimal> {
    let r = wire - fee;
    if wire < min || r <= Decimal::ZERO {
        Err(r.max(Decimal::ZERO).normalize())
    } else {
        Ok(r)
    }
}

/// Площадка — биржа по реестру ядра. Ошибок нет.
fn is_cex(core: &Core, v: &VenueId) -> bool {
    rd(&core.inner.kinds)
        .iter()
        .any(|(id, k)| id == v && *k == VenueKind::Cex)
}

/// Монета газа площадки DEX как монета ядра: тикер dex.gas_ticker, совпадающий с нативной монетой сети (адрес
/// обёртки — решение 62). Ошибки: тикер газа не задан; газ — не нативная монета сети (купить и вывести нечего).
pub fn gas_asset(core: &Core, dex: &VenueId) -> Result<Asset, String> {
    let ticker = super::gas_ticker::for_venue(core, dex)?;
    let chain = super::chain::tag_of_dex(core, dex)?;
    let n = super::native::current_in(core, chain.as_ref()).ok_or_else(|| {
        format!(
            "{}: нативная монета сети не задана (dex.native_ticker, dex.native_wrapped)",
            dex.0
        )
    })?;
    if n.ticker != ticker {
        return Err(format!(
            "{}: монета газа {ticker} — не нативная монета сети {}",
            dex.0, n.ticker
        ));
    }
    Ok(Asset {
        chain,
        ticker,
        contract: Some(n.wrapped),
    })
}

/// Что делает: план (см. шапку). Принимает: ядро, площадку DEX, кошелёк, биржу, сумму USDT. Возвращает: Plan.
/// Ошибки: текст причины для человека (с числами биржи).
pub async fn plan(
    core: &Core,
    dex: &VenueId,
    wallet: &str,
    cex: &VenueId,
    usdt: Decimal,
) -> Result<Plan, String> {
    let w = core
        .inner
        .deps
        .settings
        .accounts()
        .wallet(wallet)
        .ok_or_else(|| format!("кошелька {wallet} нет"))?;
    if !is_cex(core, cex) {
        return Err(format!("{} — не биржа", cex.0));
    }
    if usdt <= Decimal::ZERO {
        return Err("сумма должна быть больше нуля".into());
    }
    let asset = gas_asset(core, dex)?;
    let on = super::venue_ticker::on_venue(core, &asset, cex);
    let t = on.ticker.clone();
    let pair = super::dirctx_venue::pair_rules(core, cex, &t)?
        .ok_or_else(|| format!("{}: пары {t} нет", cex.0))?;
    let book = super::exec_book::book(core, cex, &asset, Side::Buy)
        .await
        .map_err(|e| e.message)?;
    let asks = book
        .snap
        .book()
        .map(|b| b.asks.clone())
        .ok_or_else(|| format!("{}: в снимке нет стакана", cex.0))?;
    let (qty, worst) = size(&asks, usdt, pair.step_size).ok_or_else(|| {
        format!(
            "Купить газ: {usdt} USDT меньше шага пары {t} на {} ({})",
            cex.0, pair.step_size
        )
    })?;
    let q = book.snap.quote(qty).await.map_err(|e| e.message)?;
    if super::dust::below_order(&pair, qty, q.avg_price) {
        let m = pair.min_notional.map_or_else(
            || format!("minQty {}", pair.min_qty.unwrap_or_default()),
            |x| format!("{x} USDT"),
        );
        return Err(format!(
            "Купить газ: {usdt} USDT меньше минимума ордера {} ({m}).",
            cex.0
        ));
    }
    // Торговая комиссия в монете газа: в монете — как есть, в USDT — по средней цене.
    let trade_fee: Decimal = q
        .costs
        .iter()
        .filter(|c| c.kind == CostKind::TradeFee && !c.in_price && c.paid_in.is_none())
        .map(|c| {
            if c.asset == t {
                c.amount
            } else if q.avg_price > Decimal::ZERO {
                c.amount / q.avg_price
            } else {
                Decimal::ZERO
            }
        })
        .sum();
    let network = super::transfers::network(core, &asset, cex)?;
    let gw = core.inner.deps.gw.get(cex).await.map_err(|e| e.message)?;
    let nets = gw
        .coin_networks_of(&t)
        .await
        .map_err(|e| format!("{}: сети {t}: {}", cex.0, e.message))?;
    let net = nets
        .into_iter()
        .find(|i| i.asset.ticker == t && i.network == network)
        .ok_or_else(|| format!("Купить газ: у {} нет сети {network} для {t}", cex.0))?;
    if !net.withdraw_enabled {
        return Err(format!(
            "Купить газ: {} не выводит {t} по {network} сейчас.",
            cex.0
        ));
    }
    let wire = super::costs_withdraw::floor_precision(qty - trade_fee, Some(&net));
    let withdraw_fee = net
        .fee_for(wire)
        .ok_or_else(|| format!("Купить газ: комиссия вывода {t} у {} неизвестна", cex.0))?;
    let arrives =
        arrival(wire, withdraw_fee, net.withdraw_min.unwrap_or_default()).map_err(|r| {
            format!(
                "Купить газ: после комиссий выйдет {r} {t} — меньше минимума вывода {} ({} {t}).",
                cex.0,
                net.withdraw_min.unwrap_or_default()
            )
        })?;
    Ok(Plan {
        cex: cex.clone(),
        dex: dex.clone(),
        wallet: DexAccountId(wallet.to_string()),
        name: w.name,
        asset,
        ticker: t,
        usdt,
        qty,
        avg: q.avg_price,
        worst,
        trade_fee,
        net,
        withdraw_fee,
        arrives,
    })
}

#[cfg(test)]
#[path = "gas_buy_plan_tests.rs"]
mod tests;
