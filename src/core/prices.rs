//! Файл: core/prices.rs
//! Что делает: цены направления для грубого спреда (шаг 3): котировки шлюза на объём сравнения
//! на обеих сторонах. Объём сравнения — МАКСИМАЛЬНО вливаемый (меньшая из глубин обеих сторон), но не
//! выше потолка money.max_per_trade_usd площадки A / опорная цена (решение 87). Потолок — это предел,
//! а не обязательный размер: грубый спред НЕ требует заполнить его целиком, иначе тонкие пулы/стаканы
//! отбрасывались как NoPrice ещё на шаге 3 и не доходили до подбора объёма (решение 66), который сам
//! ужал бы вход до прибыльного. Опорная цена — лучший ask монеты в стакане любой биржи (market_state).
//! Почему котировка, а не только лучшая цена: у пула DEX в стыке нет «лучшей цены» (нужны decimals
//! токенов — запрос в Issue #8), а котировка адаптера заодно проверяет свежесть данных:
//! устарели — ошибка, сигнала нет («не торгуем вслепую»).
//! Решение 109: на тике котировка DEX может браться из памяти (quote_cache.rs) — пулы не менялись, тот же объём,
//! не старше signal.dex_quote_cache_ms.
//! Решение 241: котировка стороны DEX направления в открытом окне — точкой цены в окно (window_dex.rs, только память).
//! Решение 260: задан signal.probe_usd — котировки на объём проверки сигнала min(probe, потолок) / опорная цена, не ниже
//! минимумов площадок из памяти (signal_probe.rs) вместо потолка; не задан — побайтно прежний расчёт.
//! Решение 317 (страховка): в Prices — время котировки каждой стороны (Quote.at; у биржи — кадр стакана адаптера).
//! Решение 348: котировки сигнала — с назначением «сигнал» (gateway/quote_purpose.rs, только замер).
//! Решение 352: при signal.book_same_skip = да сторона DEX — из памяти по отпечатку входов (signal_dex.rs).
//! Решение 510: ошибки сигнала — NoPriceReason (core/no_price.rs): код шлюза / свой вид, сторона, площадка, прежний текст.
//! Решение 582 (часть D): одна сторона на тике — core/side_quote.rs (вынесено отсюда; котировка DEX — под сроком
//! прохода монеты, signal_deadline.rs).
//! Решение 770: курсы и котировки DEX прохода — в Round (pass_quote.rs): вторая пара монеты берёт котировку DEX первой.
//! Решение 622: котировки сторон — prices_quotes.rs, глубина и комиссии — prices_math.rs (вынесено без изменений).
//! Кто вызывает: core/evaluate_order.rs (for_books — проход монеты под сроком), core/evaluate.rs.
//! От чего зависит: gateway (реестр, котировка), market_state.rs, side_quote.rs, signal_probe.rs, settings.
//! Настройки: money.max_per_trade_usd (по площадке A; решение 242 — площадка + тип направления, venue_dir.rs), venue.quote_asset (по площадке), signal.dex_quote_cache_ms,
//! signal.probe_usd (решение 260, та же область, что у потолка).

use rust_decimal::Decimal;

use crate::core::types::{Direction, Side, VenueId};
use crate::settings::read::At;

use super::engine::Core;
use super::no_price::{NoPriceReason, OwnKind};
use super::pass_quote::Round;
use super::prices_math::{common_depth, fee_usdt, protocol_payments, quoted_prices};
pub use super::prices_quotes::quotes;
use super::prices_quotes::tick_quotes;
use super::settlement_unit::{self, UnitRatio};
use super::signal::Prices;
use crate::gateway::quote_purpose::Purpose::Signal;

/// Причина «нет опорной цены» (решение 622 — своим видом). Ошибок нет.
fn no_ref(text: &str) -> NoPriceReason {
    NoPriceReason::own(OwnKind::NoRefPrice, None, None, text.into())
}

/// Цены направления для сигнала.
/// Принимает зависимости, направление и опорную цену за торговую единицу площадки покупки A.
/// Возвращает: Prices на максимально вливаемом объёме (≤ потолка; решение 260 — ≤ объёма проверки signal.probe_usd).
/// Ошибки: текст причины (нет опорной цены, не задан лимит сделки, signal.probe_usd в неверном виде, нет котировки,
/// нет исполнимого объёма ни на сколько — глубина 0, комиссия в валюте, которую не перевести без convert.rs).
pub async fn for_direction(
    core: &Core,
    dir: &Direction,
    ref_price: Option<Decimal>,
) -> Result<Prices, NoPriceReason> {
    let units = settlement_unit::ratio(core, dir).map_err(NoPriceReason::of(OwnKind::UnitRatio))?;
    let ref_price = ref_price
        .filter(|p| *p > Decimal::ZERO)
        .ok_or_else(|| no_ref("нет опорной цены: стакан монеты не пришёл ни с одной биржи"))?;
    compare(core, dir, ref_price, units, Round::default()).await
}

/// Книга, как и её цена, принадлежит площадке. Берём A или B, затем проверенный стык A с третьей биржей. Решение 770: цены книг — в валюте сети;
/// `round` — курсы и котировки DEX этого прохода монеты (пусто — валюта одна).
pub(super) async fn for_books(
    core: &Core,
    dir: &Direction,
    books: &[(VenueId, Decimal)],
    round: Round<'_>,
) -> Result<Prices, NoPriceReason> {
    let units = settlement_unit::ratio(core, dir).map_err(NoPriceReason::of(OwnKind::UnitRatio))?;
    let price_at = |v: &VenueId| {
        books
            .iter()
            .find(|(id, p)| id == v && *p > Decimal::ZERO)
            .map(|(_, p)| *p)
    };
    let px = if let Some(p) = price_at(&dir.buy_on) {
        p
    } else if let Some(p) = price_at(&dir.sell_on) {
        units.to_sell(p)?
    } else {
        books
            .iter()
            .find_map(|(venue, p)| {
                let reference = Direction {
                    asset: dir.asset.clone(),
                    buy_on: dir.buy_on.clone(),
                    sell_on: venue.clone(),
                    buy_cash: crate::core::types::Cash::Base,
                    sell_cash: crate::core::types::Cash::Base,
                };
                let unit = settlement_unit::ratio(core, &reference).ok()?;
                unit.to_sell(*p).ok().filter(|p| *p > Decimal::ZERO)
            })
            .ok_or_else(|| no_ref("нет опорной цены в подтверждённых единицах покупки"))?
    };
    compare(core, dir, px, units, round).await
}

/// Решение 561 (правка критика П5): каждый путь цены сигнала проходит проверку единицы тикера после расчёта цен
/// (ticker_unit_check.rs) — её нельзя обойти новым вызовом. Ошибки: как у compare_raw; цены сторон расходятся на
/// порядок при неподтверждённой единице тикера — OwnKind::UnitUnconfirmed.
async fn compare(
    core: &Core,
    dir: &Direction,
    ref_price: Decimal,
    units: UnitRatio,
    round: Round<'_>,
) -> Result<Prices, NoPriceReason> {
    let p = compare_raw(core, dir, ref_price, units, round).await?;
    super::ticker_unit_check::check(core, dir, p)
}

/// Объёмы и комиссия каждой котировки остаются нативными вплоть до сравнения на стороне A.
async fn compare_raw(
    core: &Core,
    dir: &Direction,
    ref_price: Decimal,
    units: UnitRatio,
    round: Round<'_>,
) -> Result<Prices, NoPriceReason> {
    let deps = &core.inner.deps;
    let unit = round.unit;
    if ref_price <= Decimal::ZERO {
        return Err(NoPriceReason::own(
            OwnKind::RefPriceZero,
            Some(Side::Buy),
            Some(&dir.buy_on),
            "опорная цена в единицах покупки округлена до нуля".into(),
        ));
    }
    // Найдено арбитром 28.11.2026: равные имена USDT без денежного круга — адрес USDT сети подтверждён (cash_same.rs),
    // иначе явная причина до котировок.
    // Решение 516: денежного круга нет — разные валюты сторон отказывает контекст направления (dirctx.rs).
    super::cash_same::check(core, dir).map_err(NoPriceReason::of(OwnKind::CashUnconfirmed))?;
    let at = At {
        venue: Some(&dir.buy_on.0),
        coin: None,
    };
    // Решение 242: потолок — площадки и типа направления (venue_dir.rs), иначе площадка A, иначе вся система.
    let vd = super::venue_dir::of(core, dir);
    let usd = deps
        .settings
        .decimal_dir("money.max_per_trade_usd", vd, at)
        .map_err(|e| NoPriceReason::setting(&dir.buy_on, &e))?;
    // Решение 260: объём проверки сигнала (signal.probe_usd, та же область); не задан — потолок, как раньше.
    let want = match super::signal_probe::probe_usd(&deps.settings, vd, at)? {
        None => usd / ref_price,
        Some(p) => {
            let floor = super::signal_probe::floor_of(core, dir, ref_price, units, unit)?;
            super::signal_probe::qty(usd, Some(p), ref_price, floor)
        }
    };
    let want = if let Some(qty) = super::signal_probe::measured_share(core, dir, units)? {
        if qty > want || qty < super::signal_probe::floor_of(core, dir, ref_price, units, unit)? {
            return Err(NoPriceReason::own(
                OwnKind::ShareOutOfRange,
                None,
                None,
                "Одна измеренная акция выходит за бюджет или минимум направления".into(),
            ));
        }
        qty
    } else {
        want
    };
    // Решение 241: поколение пулов монеты — до котировки (событие пула во время котировки не потеряется).
    let generation = super::window_dex::generation(core, dir);
    // Решение 348: котировки сигнала помечены назначением (замер «кто вызвал»; на расчёт не влияет).
    let (qa, qb) =
        crate::gateway::quote_purpose::scope(Signal, tick_quotes(core, dir, want, units, round.quotes)).await?;
    // Грубый спред — на максимально вливаемом объёме, не выше потолка (решение 87; решение 260 — не выше объёма
    // проверки). fillable_qty ≤ запрошенного, поэтому меньшая из глубин обеих сторон уже в его пределах. Требовать
    // полного заполнения потолка нельзя: тонкие пулы тогда умирают здесь и не доходят до подбора объёма (66).
    let qty = common_depth(qa.fillable_qty, qb.fillable_qty, units)?;
    if qty <= Decimal::ZERO {
        // Решение 510: сторона — та, где глубина 0; обе или округление — без стороны.
        let (side, venue) = match (
            qa.fillable_qty <= Decimal::ZERO,
            qb.fillable_qty <= Decimal::ZERO,
        ) {
            (true, false) => (Some(Side::Buy), Some(&dir.buy_on)),
            (false, true) => (Some(Side::Sell), Some(&dir.sell_on)),
            _ => (None, None),
        };
        return Err(NoPriceReason::own(
            OwnKind::NoFillableQty,
            side,
            venue,
            format!(
                "нет исполнимого объёма: покупка {} / продажа {}",
                qa.fillable_qty, qb.fillable_qty
            ),
        ));
    }
    // Запрошенный объём не влез целиком — пересчитать обе стороны на реально доступный объём, чтобы цены и спред
    // были согласованы по одному объёму (у сторон разная глубина — берём меньшую).
    let (qa, qb) = if qty < want {
        crate::gateway::quote_purpose::scope(Signal, tick_quotes(core, dir, qty, units, round.quotes)).await?
    } else {
        (qa, qb)
    };
    super::window_dex::note(core, dir, &qa, &qb, generation);
    // Решение 770: до сих пор нужны были только объёмы; дальше — цены, и обе стороны в валюте сети.
    let (qa, qb) = (super::ask::quote_in(qa, unit)?, super::ask::quote_in(qb, unit)?);
    let mut fees = fee_usdt(deps, &qa, Side::Buy, unit)? + fee_usdt(deps, &qb, Side::Sell, unit)?;
    for quote in [&qa, &qb] {
        for fee in protocol_payments(quote) {
            fees += super::fills::usdt_in(
                core,
                &quote.venue,
                &quote.asset.ticker,
                quote.avg_price,
                fee,
                unit,
            )
            .await?;
        }
    }
    quoted_prices(&qa, &qb, qty, fees, units)
}

#[cfg(test)]
#[path = "prices_unit_tests.rs"]
mod unit_tests;
