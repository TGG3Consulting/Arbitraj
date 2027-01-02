//! Файл: core/dust.rs
//! Что делает: пыль после продажи (решение 66): остаток меньше шага количества пары биржи, меньше minQty или по цене
//! продажи меньше minNotional — такой ордер биржа не примет, значит это не «застрявшая монета», а пыль: сделка
//! закрывается, остаток пишется в сделку отдельной строкой (Deal.dust) и остаётся на балансе площадки.
//! Остаток DEX после подтверждённой продажи проверяется по минимальным единицам токенов.
//! Решение 713: и по газу — остаток по цене этой же продажи стоит не больше газа (меньшего из заплаченного ею и планового сейчас): ещё одна такая продажа
//! только в убыток. Часть, оставленную намеренно («Продать и перегнать»), это правило не списывает. Раньше несколько минимальных единиц шли в режим застрявшей монеты: убыток считался от их себестоимости
//! (ZEC 26.12.2026 — 951 330 564 258 906 %), порог не проходил, и сделка ждала человека.
//! Пыль не меньше шага (меньше minQty или minNotional — например после частичного исполнения) — событие deal.dust
//! в журнал и Telegram со стоимостью. Сбор пыли не делается — вопрос Тиграну (решение 66).
//! Решение 222: пыль в режиме «Перегон» (relay_dust, write_off) — остаток, перегон которого не окупается, а полная продажа
//! на месте подтверждённо не даёт выручки до вычета затрат; у relay_value.rs приход на биржу-цель меньше шага / minQty / minNotional (is_dust) — продать
//! там нельзя, выручка 0.
//! Кто вызывает: core/sell.rs, core/relay.rs, core/relay_value.rs, core/dust_pair.rs (give_up), core/sell_pair.rs (small).
//! От чего зависит: engine.rs, market_read.rs (правила пары из SpotPairs).
//! Настройки: нет (пределы — из справочника пар биржи).

use rust_decimal::Decimal;

use crate::core::types::{Cash, CostKind, DexRoute, Quote, Side, TradeResult, TxOutcome, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::events::SpotPairState;

use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::{Core, rd};

/// Пыль ли остаток. Принимает: ядро, площадку, тикер, валюту пары, остаток, цену продажи. Возвращает: true — продать нельзя.
/// Ошибок нет: правил пары нет — не пыль.
pub fn is_dust(core: &Core, v: &VenueId, ticker: &str, cash: &Cash, qty: Decimal, price: Decimal) -> bool {
    let m = crate::market_rd!(core.inner.market);
    m.pair(v, ticker, cash)
        .is_some_and(|p| below_order(p, qty, price))
}

/// Пыль не меньше шага количества пары (не продана из-за minQty / minNotional) — о ней уведомление deal.dust.
/// Ошибок нет: правил пары нет — false.
pub fn above_step(core: &Core, v: &VenueId, ticker: &str, cash: &Cash, qty: Decimal) -> bool {
    crate::market_rd!(core.inner.market)
        .pair(v, ticker, cash)
        .is_some_and(|p| qty >= p.step_size)
}

/// Остаток не составляет ордера пары: меньше шага, minQty или minNotional по цене. Ошибок нет.
pub fn below_order(p: &SpotPairState, qty: Decimal, price: Decimal) -> bool {
    qty < p.step_size
        || p.min_qty.is_some_and(|x| qty < x)
        || (price > Decimal::ZERO && p.min_notional.is_some_and(|x| qty * price < x))
}

/// Решение 222: остаток в режиме «Перегон» — пыль: годной цели нет (best — лучшая выручка перегона > 0; None — нет),
/// хотя бы одна цель не окупается, а полная продажа здесь подтверждённо даёт ноль до вычета затрат.
/// Принимает: лучшую выручку перегона, признак «не окупается», выручку продажи здесь. Ошибок нет.
pub fn relay_dust(best: Option<Decimal>, tiny: bool, here: Option<Decimal>) -> bool {
    best.is_none() && tiny && here.is_some_and(|h| h == Decimal::ZERO)
}

/// Списать остаток сделки в пыль (Deal.dust, количество 0, строка в хронологии, журнал deal.dust); остаток остаётся
/// на балансе площадки. Закрытие сделки — у вызывающего. Принимает: ядро, сделку, причину. Ошибок нет.
pub async fn write_off(core: &Core, deal: &mut Deal, why: &str) {
    let qty = deal.qty;
    if qty <= Decimal::ZERO {
        return;
    }
    let text = format!(
        "{}: остаток {qty} {} на {} — {why}; остаётся на балансе",
        deal.id, deal.direction.asset.ticker, deal.at.0
    );
    deal.note(text.clone());
    deal.dust += qty;
    deal.qty = Decimal::ZERO;
    core.inner
        .deps
        .log(Level::Info, "deal.dust", Some(&deal.at.0), &text, None)
        .await;
}

/// Решение 770: `cash` — валюта пары, где продавали: `price` и правила пары — в ней, стоимость в текстах — в валюте сети.
/// Остаток сделки после продажи по цене price: пыль — в Deal.dust, количество 0, запись в хронологию; пыль не меньше
/// шага — событие deal.dust (журнал и Telegram) со стоимостью. Не пыль — без изменений. Ошибок нет.
/// Возвращает: true — этой паре остаток мал, но другая открытая пара сделки возьмёт его прямо сейчас: его продаёт dust_pair.rs.
pub async fn settle(core: &Core, deal: &mut Deal, cash: &Cash, price: Decimal) -> bool {
    settle_as(core, deal, cash, price, super::cash_route::LOCKED).await
}

/// Мал ли остаток сделки паре `cash`: ордера из него не составить. Ошибок нет.
pub(super) fn small(core: &Core, deal: &Deal, cash: &Cash, price: Decimal) -> bool {
    // Решение 211: пара в справочнике — по тикеру площадки; в тексте — имя монеты ядра.
    let on = super::venue_ticker::ticker_on(core, &deal.direction.asset, &deal.at);
    deal.qty > Decimal::ZERO && is_dust(core, &deal.at, &on, cash, deal.qty, price)
}

/// То же, что settle; `locked` — стоит ли замок обменов.
pub async fn settle_as(core: &Core, deal: &mut Deal, cash: &Cash, price: Decimal, locked: bool) -> bool {
    if !small(core, deal, cash, price) {
        return false;
    }
    if super::sell_pair::takes(core, deal, cash, price, locked) {
        return true;
    }
    give_up(core, deal, cash, price).await;
    false
}

/// Остаток — пыль: списан, строка в хронологии, не меньше шага — событие (settle). Ошибок нет.
pub(super) async fn give_up(core: &Core, deal: &mut Deal, cash: &Cash, price: Decimal) {
    let (v, t, qty) = (
        deal.at.clone(),
        deal.direction.asset.ticker.clone(),
        deal.qty,
    );
    let on = super::venue_ticker::ticker_on(core, &deal.direction.asset, &v);
    let worth = super::deal_cash::value(deal, &v, cash, qty * price).unwrap_or(qty * price);
    let u = deal.cash.as_ref().map_or("USDT", |c| c.unit.as_str()).to_string();
    let text = format!(
        "{}: остаток {qty} {t} на {} — пыль (меньше шага или минимума ордера), ≈ {} {u} по цене продажи; остаётся на балансе",
        deal.id,
        v.0,
        worth.round_dp(4)
    );
    deal.note(text.clone());
    deal.dust += qty;
    deal.qty = Decimal::ZERO;
    if above_step(core, &v, &on, cash, qty) {
        let deps = &core.inner.deps;
        deps.log(Level::Info, "deal.dust", Some(&v.0), &text, None)
            .await;
        let tg = crate::notify::human::Msg::new(
            crate::notify::human::INFO,
            "После продажи остался остаток монеты",
        )
        .line(format!(
            "{} {t} на {} ≈ {}",
            crate::notify::human::qty(qty),
            crate::notify::human::venue(&v.0),
            crate::notify::human::amount(worth, &u)
        ))
        .line("Меньше минимального ордера — продать нельзя, остаётся на балансе")
        .id(&deal.id)
        .render();
        // Решение 408: «Продать» (SellBalance с торгового счёта — как «Балансы»; доступность — по нажатию).
        let acts = vec![crate::notify::acts::e::sell(&v.0, &on)];
        deps.notify_acts("deal.dust", Some(&v.0), &tg, acts).await;
    }
}

/// Проверить остаток DEX после продажи с подтверждённой квитанцией.
pub(super) async fn settle_dex(core: &Core, deal: &mut Deal) {
    if let Some(why) = dex_reason(core, deal).await {
        write_off(core, deal, &why).await;
    }
}

/// Оставлен ли остаток намеренно: продажа шла под пределом части («Продать и перегнать», relay_part.rs). Предел гаснет с учётом
/// продажи — смотрим сделку без неё. Ошибок нет.
fn left_on_purpose(deal: &Deal) -> bool {
    let mut before = deal.clone();
    before.sells.pop();
    super::relay_part::capped(&before)
}

/// Решение 713 (шапка): почему остаток не стоит продавать. Газ — меньший из двух: той продажи и плановый в котировке остатка сейчас
/// (в прошлой продаже он бывает всплеском). Принимает: ядро, сделку, её последнюю продажу (в блоке), котировку остатка. Возвращает:
/// причину с долей от купленного; None — остаток намеренный, стоит больше газа или сравнить не с чем. Ошибок нет.
async fn under_gas(core: &Core, deal: &Deal, sale: &TradeResult, quote: &Quote) -> Option<String> {
    if left_on_purpose(deal) {
        return None;
    }
    let gas = super::gas_ticker::at(&core.inner.deps.settings, &deal.at).ok()?;
    let now = |c: &&crate::core::types::Cost| c.kind == CostKind::Gas && !c.in_price && c.asset == gas;
    let planned: Decimal = quote.costs.iter().filter(now).map(|c| c.amount).sum();
    let paid = sale.fee_in(&gas).min(planned);
    let left = deal.qty.checked_mul(super::deal_cash::fill_price(deal, sale))?;
    if paid <= Decimal::ZERO || left <= Decimal::ZERO {
        return None;
    }
    let rate = if super::net_cash::of_deal(core, deal, &deal.at).is_ok_and(|n| n == gas) {
        Decimal::ONE
    } else {
        {
            let unit = super::cash_rate::unit_of_deal(core, deal);
            super::convert::bnb_price(&core.inner.deps, &exchanges(core), &gas, paid, unit.as_ref()).await.ok()?
        }
    };
    let cost = paid.checked_mul(rate)?;
    if left > cost {
        return None;
    }
    let bought = deal.buy.as_ref().map_or(sale.filled_qty, |b| b.filled_qty);
    let part = deal.qty.checked_div(bought).and_then(|x| x.checked_mul(Decimal::ONE_HUNDRED));
    Some(format!(
        "пыль DEX: стоит ≈ {} — не больше газа одной продажи ({}); это {} % купленного (решение 713)",
        left.round_sf(3).unwrap_or(left).normalize(),
        cost.round_dp(4).normalize(),
        part.map_or("—".into(), |x| x.round_sf(3).unwrap_or(x).normalize().to_string())
    ))
}

/// Биржи ядра. Ошибок нет.
fn exchanges(core: &Core) -> Vec<VenueId> {
    let kinds = rd(&core.inner.kinds);
    kinds.iter().filter(|(_, k)| *k == VenueKind::Cex).map(|(id, _)| id.clone()).collect()
}

async fn dex_reason(core: &Core, deal: &Deal) -> Option<String> {
    if deal.qty <= Decimal::ZERO || deal.sale_unsure {
        return None;
    }
    let sale = deal.sells.last()?;
    if sale.filled_qty <= Decimal::ZERO || sale.request.venue != deal.at {
        return None;
    }
    let tx = sale.chain.as_ref()?;
    if tx.outcome != TxOutcome::Included {
        return None;
    }
    let sale_block = tx.block?;
    let asset = deal.held_asset();
    let token = asset.contract?;
    let account = super::dex_account::of(core, deal).ok().flatten()?;
    let venue = core
        .inner
        .deps
        .gw
        .get_as(&deal.at, Some(&account))
        .await
        .ok()?;
    let (_, input_decimals, scale) = venue.settlement_profile(token).await.ok()?;
    if scale.is_some() {
        return None;
    }
    if below_atomic_unit(deal.qty, input_decimals) {
        return Some("пыль DEX: остаток меньше минимальной единицы входного токена".into());
    }
    // Решение 770: выходной токен — тот, за который сделка продаёт.
    let sold = super::deal_cash::sold_at(deal);
    let (paid, cash) = if let Cash::Token(x) = &sold {
        (x.0.to_string(), x.1)
    } else {
        let mut cash_assets = Vec::new();
        if !super::subscribe_assets::add_dex_quote(core, &deal.at, &mut cash_assets) {
            return None;
        }
        let cash_asset = cash_assets.first()?;
        (cash_asset.ticker.clone(), cash_asset.contract?)
    };
    let (_, output_decimals, scale) = venue.settlement_profile(cash).await.ok()?;
    if scale.is_some() {
        return None;
    }
    let on = super::venue_ticker::on_venue(core, asset, &deal.at);
    let unit = super::cash_rate::unit_of_deal(core, deal);
    let ask = super::ask::Ask::of_coin(venue.as_ref(), on, &sold, unit.as_ref());
    let quote = crate::gateway::exit_scope::scope(Some(&deal.id), ask.price(Side::Sell, deal.qty));
    let quote = crate::gateway::patience::exec_scope(quote).await.ok()?;
    if let Some(why) = under_gas(core, deal, sale, &quote).await {
        return Some(why);
    }
    let route = quote.route.as_ref()?;
    if quote.side != Side::Sell
        || quote.venue != deal.at
        || quote.asset.contract != asset.contract
        || quote.qty != deal.qty
        || quote.fillable_qty < deal.qty
        || !route.executable
    {
        return None;
    }
    let output = route_output(route, sale_block)?;
    let best = match quote.signal_route.as_ref() {
        Some(other) => output.max(route_output(other, sale_block)?),
        None => output,
    };
    if below_atomic_unit(best, output_decimals) {
        return Some(
            "пыль DEX: полная котировка остатка даёт меньше минимальной единицы выходного токена".into(),
        );
    }
    // Для одной единицы с подтверждённой ценой газа сравниваем с нижней границей, а не сметой маршрута.
    if Some(deal.qty) == atomic_unit(input_decimals)
        && Some(best) == atomic_unit(output_decimals)
        && super::net_cash::of_deal(core, deal, &deal.at).is_ok_and(|n| paid == n)
        && one_atom_gas_covers(core, deal, &quote, best).await
    {
        return Some(
            "пыль DEX: полная котировка остатка даёт одну минимальную единицу, даже нижняя граница газа покрывает выручку".into(),
        );
    }
    None
}

async fn one_atom_gas_covers(core: &Core, deal: &Deal, quote: &Quote, output: Decimal) -> bool {
    let Ok(gas) = super::gas_ticker::at(&core.inner.deps.settings, &deal.at) else {
        return false;
    };
    // Решение 530: газ в валюте сети — не случай «одна единица» (как раньше с USDT).
    if super::net_cash::of_deal(core, deal, &deal.at).is_ok_and(|n| gas == n) {
        return false;
    }
    let planned: Decimal = quote
        .costs
        .iter()
        .filter(|c| c.kind == CostKind::Gas && !c.in_price && c.asset == gas)
        .map(|c| c.amount)
        .sum();
    // Положительный газ обычного EVM-свопа не может стоить меньше одного wei нативной монеты.
    // Верхняя оценка газа, approve и чаевые для этого вывода не нужны.
    let gas_atom = Decimal::new(1, 18);
    if planned < gas_atom {
        return false;
    }
    let unit = super::cash_rate::unit_of_deal(core, deal);
    let rate = super::convert::bnb_price(&core.inner.deps, &exchanges(core), &gas, planned, unit.as_ref())
        .await
        .ok();
    gas_atom_covers(rate, gas_atom, output)
}

fn gas_atom_covers(rate: Option<Decimal>, gas_atom: Decimal, output: Decimal) -> bool {
    rate.and_then(|price| gas_atom.checked_mul(price))
        .is_some_and(|lower_bound| output > Decimal::ZERO && lower_bound >= output)
}

fn route_output(route: &DexRoute, sale_block: u64) -> Option<Decimal> {
    if route.block < sale_block || route.legs.is_empty() {
        return None;
    }
    let mut share = Decimal::ZERO;
    let mut output = Decimal::ZERO;
    for leg in &route.legs {
        if leg.hops.is_empty() || leg.share <= Decimal::ZERO || leg.expected_out < Decimal::ZERO {
            return None;
        }
        share = share.checked_add(leg.share)?;
        output = output.checked_add(leg.expected_out)?;
    }
    (share == Decimal::ONE).then_some(output)
}

fn below_atomic_unit(amount: Decimal, decimals: u8) -> bool {
    atomic_unit(decimals).is_some_and(|unit| amount >= Decimal::ZERO && amount < unit)
}

fn atomic_unit(decimals: u8) -> Option<Decimal> {
    Decimal::try_from_i128_with_scale(1, u32::from(decimals)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaa_atomic_bounds_use_expected_output_not_protective_minimum() {
        use crate::core::types::{PoolKind, PoolRef, RouteHop, RouteLeg, RouteMode};

        let mut route = DexRoute {
            mode: RouteMode::Direct,
            legs: vec![RouteLeg {
                share: Decimal::ONE,
                hops: vec![RouteHop {
                    family: "v2".into(),
                    kind: PoolKind::V2,
                    pool: PoolRef::Contract(alloy_primitives::Address::ZERO),
                    fee_mode: None,
                }],
                expected_out: Decimal::new(1, 18),
            }],
            block: 100,
            gas_units: 1,
            executable: true,
            exec_note: None,
        };
        let one = Decimal::new(1, 18);
        let subatomic = Decimal::new(9, 19);
        assert!(!below_atomic_unit(route_output(&route, 100).unwrap(), 18));
        route.legs[0].expected_out = subatomic;
        assert!(below_atomic_unit(route_output(&route, 100).unwrap(), 18));
        assert_eq!(route_output(&route, 101), None);
        route.legs[0].share = Decimal::new(9, 1);
        assert_eq!(route_output(&route, 100), None);
        assert!(!below_atomic_unit(one, 18));
        assert!(below_atomic_unit(subatomic, 18));
        assert!(!below_atomic_unit(subatomic, 19));
        assert!(!below_atomic_unit(one, 29));
    }

    #[test]
    fn one_output_atom_needs_live_gas_price_evidence() {
        let one = Decimal::new(1, 18);
        assert!(gas_atom_covers(Some(Decimal::new(610, 0)), one, one));
        assert!(!gas_atom_covers(None, one, one));
        assert!(!gas_atom_covers(Some(Decimal::new(9, 1)), one, one));
    }

    #[test]
    fn invalid_price_cannot_prove_minimum_notional_dust() {
        let pair = SpotPairState {
            ticker: "EVAA".into(),
            status: 0,
            online: true,
            api_buy: true,
            api_sell: true,
            step_size: Decimal::new(1, 2),
            min_qty: Some(Decimal::new(1, 1)),
            min_notional: Some(Decimal::ONE),
            max_qty: None,
            max_notional: None,
            order_block: None,
            price_band: None,
            cash: crate::core::types::Cash::Base,
        };
        assert!(!below_order(&pair, Decimal::ONE, Decimal::ZERO));
        assert!(below_order(&pair, Decimal::ONE, Decimal::new(9, 1)));
        assert!(below_order(&pair, Decimal::new(5, 2), Decimal::ZERO));
        assert!(below_order(&pair, Decimal::new(5, 3), Decimal::ZERO));
    }

    /// Проверка механизма (решение 713): суммы условные, газ — в валюте сети, чтобы цена газа не была нужна. Несколько минимальных
    /// единиц после продажи списываются; остаток дороже газа и продажа без газа — нет.
    #[tokio::test]
    async fn a_few_atoms_after_a_dex_sale_do_not_wait_for_a_human() {
        use crate::settings::scope::Scope;
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("arb-dust-713-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = crate::core::test_core::open(&dir).await;
        let dex = Scope::Venue("bsc_dex".into());
        for (k, v) in [("dex.gas_ticker", "USDT"), ("dex.net_currency", "USDT")] {
            core.inner.deps.settings.set(k, dex.clone(), Some(json!(v)), "тест").await.unwrap();
        }
        let sold = |gas: &str| -> TradeResult {
            serde_json::from_value(json!({
                "request": {"venue": "bsc_dex", "asset": {"ticker": "ZEC", "bsc_contract": null}, "side": "Sell", "qty": "1.2",
                    "worst_price": "480", "deal_id": "713", "route": null},
                "status": "Filled", "filled_qty": "1.2", "avg_price": "500",
                "fees": [{"asset": "USDT", "amount": gas}], "venue_ref": "0x0",
                "chain": {"hash": format!("0x{}", "11".repeat(32)), "nonce": 1, "channels": [], "method": "Single", "outcome": "Included",
                    "block": null, "gas_used": null, "gas_bnb": null, "tip_bnb": null, "updated_at": "2026-12-26T07:57:54Z"},
                "finished_at": "2026-12-26T07:57:54Z"
            }))
            .unwrap()
        };
        let deal = |left: &str, sale: &TradeResult| {
            let d = crate::core::types::Direction {
                asset: sale.request.asset.clone(),
                buy_on: sale.request.venue.clone(),
                sell_on: VenueId("binance".into()),
                buy_cash: crate::core::types::Cash::Base,
                sell_cash: crate::core::types::Cash::Base,
            };
            let mut x = Deal::new("713".into(), d, json!(null), Decimal::ZERO);
            (x.at, x.qty) = (sale.request.venue.clone(), left.parse().unwrap());
            x
        };
        // Котировка остатка с плановым газом `gas`.
        let quote = |gas: &str| -> Quote {
            let cost = crate::core::types::Cost::new(CostKind::Gas, gas.parse().unwrap(), "USDT", false);
            let s = sold("0");
            Quote {
                venue: s.request.venue, asset: s.request.asset, side: Side::Sell, qty: Decimal::ONE, fillable_qty: Decimal::ONE,
                avg_price: Decimal::ONE, costs: vec![cost], route: None, signal_route: None, pick: None, at: s.finished_at,
                cash: crate::core::types::Cash::Base,
                raw: None,
            }
        };
        let atoms = "0.000000000000000004";
        let (s, q) = (sold("0.02"), quote("0.03"));
        let why = under_gas(&core, &deal(atoms, &s), &s, &q).await.expect("пыль");
        assert!(why.contains("газа одной продажи"), "{why}");
        assert!(under_gas(&core, &deal("0.00004", &s), &s, &q).await.is_some(), "ровно газ");
        assert!(under_gas(&core, &deal("0.00005", &s), &s, &q).await.is_none(), "дороже газа — продаём");
        // Продажа попала на всплеск газа 48, сейчас он 2: остаток на 45 не списывается; и наоборот — всплеск сейчас.
        for (then, now) in [("48", "2"), ("2", "48")] {
            let s = sold(then);
            assert!(under_gas(&core, &deal("0.09", &s), &s, &quote(now)).await.is_none(), "{then} / {now}");
        }
        for (s, q) in [(sold("0"), quote("0.03")), (sold("0.02"), quote("0"))] {
            assert!(under_gas(&core, &deal(atoms, &s), &s, &q).await.is_none(), "газ не известен — прежние правила");
        }
        // «Продать и перегнать»: предел части поставлен до продажи — остаток намеренный.
        let before = deal("1.20004", &s);
        let cap = super::super::relay_part::Cap::of(&before, s.filled_qty);
        let mut after = deal("0.00004", &s);
        after.sells.push(s.clone());
        assert!(under_gas(&core, &after, &s, &q).await.is_some(), "без предела — пыль");
        let kept = super::super::relay_part::scoped(Some(cap), async { under_gas(&core, &after, &s, &q).await });
        assert!(kept.await.is_none(), "часть оставлена намеренно");
    }
}
