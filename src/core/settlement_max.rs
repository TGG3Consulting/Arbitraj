//! Файл: core/settlement_max.rs
//! Что делает: величины без бюджета денежного круга (settlement_market::mixed) — той же моделью круга, что сигнал и
//! сделка (settlement_model.rs point_in: конверсия по книге исходной биржи, все расходы, запас на движение цены):
//! «Без бюджета» карточки сигнала (card_max.rs, решение 74) и «упущено без потолка» кандидата (uncapped.rs, решение 141).
//! Живой бот 29.11.2026 (сборка e8fe375c5, VVV bingx → base_dex): сигнал и «прибыль на бюджете» посчитаны моделью круга,
//! а «Без бюджета» и «без потолка» собирали DirCtx::build — у круга он отказывает («Разные валюты площадок требуют
//! dex.settlement_contract…»), и величины не считались с вводящей в заблуждение причиной.
//! Кривая — CalcCurve: точка модели круга → Calc (calc_of — тот же вид, что план сделки settlement_entry::decide).
//! Пороги — как у решения о сделке круга (settlement_entry::thresholds без предела бюджета: предел — у поиска).
//! Не определено для круга: «без потолка» по снимку рынка момента решения (решение 217) — модель круга считает только по
//! живым данным (costs_source::Live без снимка); сделка круга идёт через settlement_run, запись «без потолка» по ней не
//! ставится (executor.rs) — на случай вызова честная причина SNAPSHOT_NA.
//! Кто вызывает: core/card_max.rs (card), core/uncapped.rs (CalcCurve, passes, guess_price, SNAPSHOT_NA),
//! core/settlement_entry.rs (calc_of).
//! От чего зависит: settlement_model.rs, settlement_market.rs, size_max.rs, size_params.rs, card_max.rs (passes), venue_dir.rs.
//! Настройки: card.max_search_usdt, money.min_profit_usd, money.min_profit_pct, size.* (через size_params::params).

use rust_decimal::Decimal;

use crate::core::types::{Direction, Side};
use crate::settings::read::At;

use super::costs::Calc;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::settlement_model::{self, Model};
use super::size::{Curve, Fail, Point};
use super::size_max::{MaxVolume, max_volume};

/// Причина: «без потолка» по снимку рынка момента решения для круга не считается.
pub const SNAPSHOT_NA: &str = "для денежного круга «без потолка» по сделке не считается: модель круга считает только по \
живым данным, расчёта по снимку рынка момента решения (решение 217) у неё нет";

/// Что делает: план (Calc) из точки модели круга — тот же вид, что у settlement_entry::decide (без выбора объёма:
/// size = None). Принимает: модель, контекст направления круга (единицы, σ, время в пути, коридор A).
/// Возвращает: Calc. Ошибки: «Прибыль вне диапазона» — процент не вычисляется (вложение 0).
pub(super) fn calc_of(m: Model, cx: &DirCtx) -> Result<Calc, String> {
    let pct = m
        .profit_quote
        .checked_div(m.invested_quote)
        .and_then(|x| x.checked_mul(Decimal::ONE_HUNDRED))
        .ok_or("Прибыль вне диапазона")?;
    Ok(Calc {
        direction: m.direction,
        units_b_per_a: cx.units_b_per_a,
        transfer_sent_a: Some(m.withdrawal_qty),
        qty: m.buy.qty,
        arrive: m.credited_target,
        sell_qty: m.sell_qty,
        buy_avg: m.buy.avg_price,
        sell_avg: m.sell.avg_price,
        invested: m.invested_quote,
        proceeds: m.proceeds_quote,
        costs: m.cost_lines,
        costs_usdt: m.other_costs_quote + m.reserve_quote,
        profit_usd: m.profit_quote,
        profit_pct: pct,
        transit_s: cx.transit_s,
        sigma: cx.sigma,
        sigma_check: cx
            .sigma_check
            .as_ref()
            .map(super::reserve_check::Pending::unpriced),
        buy_quote: m.buy,
        sell_quote: m.sell,
        at: chrono::Utc::now(),
        spend_max: m.capital_quote,
        buy_worst: m.buy_limit,
        buy_band: cx.band_a.is_some(),
        spend_fee: Decimal::ZERO,
        size: None,
    })
}

/// Проходит ли план круга пороги прибыли — как settlement_entry::thresholds без предела бюджета: прибыль больше 0, не
/// меньше money.min_profit_usd, процент не меньше money.min_profit_pct. Ошибок нет.
pub(super) fn passes(c: &Calc, min_usd: Decimal, min_pct: Decimal) -> bool {
    c.profit_usd > Decimal::ZERO && super::card_max::passes(c, min_usd, min_pct)
}

/// Цена для начального объёма поиска — как у settlement_entry::decide: лучшая цена покупки монеты на исходной бирже
/// круга; нет — `fallback`. Принимает: ядро, направление, запасную цену. Возвращает: цену больше 0 или None.
pub(super) fn guess_price(core: &Core, d: &Direction, fallback: Decimal) -> Option<Decimal> {
    let book = super::settlement_market::Market::direction(core, d)
        .ok()
        .and_then(|m| {
            let t = super::venue_ticker::ticker_on(core, &d.asset, &m.cex);
            crate::market_rd!(core.inner.market).best(&m.cex, &t, Side::Buy)
        });
    book.filter(|p| *p > Decimal::ZERO)
        .or(Some(fallback))
        .filter(|p| *p > Decimal::ZERO)
}

/// Кривая модели круга: точка — settlement_model::point_in на живых данных без пределов предпроверки, данные — Calc.
/// По одной точке (как CashCurve подбора круга, settlement_entry.rs).
pub(super) struct CalcCurve<'a> {
    pub core: &'a Core,
    pub dir: &'a Direction,
    pub cx: &'a DirCtx,
}

#[async_trait::async_trait]
impl Curve for CalcCurve<'_> {
    type Data = Calc;

    /// Модель круга на объём. Ошибки: Fail модели (TooLarge — ликвидность; Stop — расчёт невозможен).
    async fn at(&mut self, qty: Decimal) -> Result<Point<Calc>, Fail> {
        let m = settlement_model::point_in(self.core, self.dir, qty, None).await?;
        let c = calc_of(m, self.cx).map_err(Fail::Stop)?;
        Ok(Point {
            qty,
            invested: c.spend_max,
            arrive: c.arrive,
            profit: c.profit_usd,
            data: c,
        })
    }

    /// Процент прибыли от вложенного (как CashCurve::pct). Ошибок нет.
    fn pct(data: &Calc) -> Option<Decimal> {
        Some(data.profit_pct)
    }

    /// База процента — вложение в валюте учёта (Model.invested_quote). Ошибок нет.
    fn pct_base(data: &Calc) -> Option<Decimal> {
        Some(data.invested)
    }
}

/// Что делает: «Без бюджета» карточки для круга (card_max.rs): поиск size_max::max_volume моделью круга до
/// card.max_search_usdt (в валюте учёта круга). Принимает: ядро, план на бюджете (его объём — заведомо проходящий).
/// Возвращает: MaxVolume. Ошибки: текст — настройка, контекст круга, нет цены, расчёт невозможен.
pub async fn card(core: &Core, calc: &Calc) -> Result<MaxVolume, String> {
    let s = &core.inner.deps.settings;
    let cap = s
        .decimal("card.max_search_usdt", At::default())
        .map_err(|e| e.message)?;
    let d = &calc.direction;
    let (min_usd, min_pct) = super::venue_dir::thresholds(s, super::venue_dir::of(core, d))?;
    let cx = DirCtx::for_settlement(core, d)?;
    let price = guess_price(core, d, calc.buy_avg).ok_or("нет цены покупки на исходной бирже")?;
    let p = super::size_params::params(core, &cx, cap, price, None)?;
    let mut curve = CalcCurve {
        core,
        dir: d,
        cx: &cx,
    };
    max_volume(&mut curve, &p, calc.qty, |pt| {
        passes(&pt.data, min_usd, min_pct)
    })
    .await
    .map_err(|e| e.to_string())
}
