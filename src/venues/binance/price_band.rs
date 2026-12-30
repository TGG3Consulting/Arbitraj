//! Файл: venues/binance/price_band.rs
//! Что делает: решение 392 (t180) — ценовые коридоры лимитного ордера Binance: разбор фильтров PERCENT_PRICE_BY_SIDE
//! и PERCENT_PRICE из exchangeInfo (filters) и границы сейчас (контракт price_band): множители × опорная цена фильтра.
//! Запросы опорной цены идут одновременно (ревью t180, Н3).
//! Кто вызывает: symbols_parse.rs (filters), symbols.rs (summary — правило в SpotPairState), mod.rs (read — контракт
//! price_band; ядро — перед покупкой, core/price_band.rs), sell_band.rs (now).
//! От чего зависит: rest.rs (публичный GET), num.rs, errors.rs, symbols.rs, exec_rules.rs, ctx.rs, gateway/price_band.rs.
//! Настройки: нет своих (venue.symbols_stale_s — срок правил, exec_rules.rs).
//!
//! Официально (https://github.com/binance/binance-spot-api-docs/blob/master/filters.md#percent_price_by_side):
//! - PERCENT_PRICE_BY_SIDE: «A BUY order will pass … price <= average of previous trade prices * bidMultiplierUp,
//!   price >= … * bidMultiplierDown»; «A SELL order … price <= … * askMultiplierUp, price >= … * askMultiplierDown».
//!   PERCENT_PRICE: «price <= average of previous trade prices * multiplierUp», «price >= … * multiplierDown».
//! - Опорная цена обоих фильтров: «When a non-null reference price for the symbol exists, it is used in the filter
//!   evaluation. When a non-null reference price for the symbol does not exist, then the volume weighted average price
//!   over the preceding avgPriceMins minutes is used … If avgPriceMins is 0, then the last price is used».
//! - Референсная цена — GET /api/v3/referencePrice?symbol= (вес 2): referencePrice «Can be null»; −2043 «This symbol
//!   doesn't have a reference price» (https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#referenceprice).
//! - Средняя цена — GET /api/v3/avgPrice?symbol= (вес 2): {mins «Average price interval (in minutes)», price}
//!   (rest-api.md#avgprice). Средняя берётся, только если mins ответа равен avgPriceMins фильтра: иначе это средняя
//!   за другой срок — границы не известны, ошибка (ядро считает без коридора, как раньше).
//! - Последняя цена — GET /api/v3/ticker/price?symbol= (вес 2): «Latest price for a symbol» (rest-api.md#tickerprice).
//!
//! Правило исполнения PRICE_RANGE (faqs/price_range_execution_rules.md) ордер не отклоняет: часть taker-исполнения вне
//! диапазона истекает (EXPIRED, EXECUTION_RULE_PRICE_RANGE_EXCEEDED). Решение 662: предпроверка сделки (read) учитывает его
//! множители из памяти (exec_rules.rs): у покупки — обе границы, у продажи — только нижнюю (with_range); граница ручных кнопок — своя (sell_band.rs); пробный ордер его тоже не
//! ловит (до движка не доходит).

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Pair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::{PriceBand, PriceBandRule, tighter_max, tighter_min};

use super::ctx::Ctx;
use super::symbols::Symbols;
use super::{num, rest};

/// Один фильтр коридора пары: правило (множители) и срок средней цены avgPriceMins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub rule: PriceBandRule,
    pub avg_mins: i64,
}

/// Что делает: фильтры коридора пары (сначала PERCENT_PRICE_BY_SIDE, затем PERCENT_PRICE). Принимает: поиск фильтра
/// пары по filterType. Возвращает: список (пусто — фильтров нет). Ошибка BadResponse — поле не число или нет
/// avgPriceMins.
pub fn filters<'a>(f: impl Fn(&str) -> Option<&'a Value>) -> GatewayResult<Vec<Filter>> {
    let mut out = Vec::new();
    let names = [
        (
            "PERCENT_PRICE_BY_SIDE",
            [
                "bidMultiplierUp",
                "bidMultiplierDown",
                "askMultiplierUp",
                "askMultiplierDown",
            ],
        ),
        (
            "PERCENT_PRICE",
            [
                "multiplierUp",
                "multiplierDown",
                "multiplierUp",
                "multiplierDown",
            ],
        ),
    ];
    for (kind, [bu, bd, su, sd]) in names {
        let Some(v) = f(kind) else { continue };
        let rule = PriceBandRule {
            buy_up: num::dec_opt(v, bu)?,
            buy_down: num::dec_opt(v, bd)?,
            sell_up: num::dec_opt(v, su)?,
            sell_down: num::dec_opt(v, sd)?,
            reference: format!(
                "{kind}: референсная цена (GET /api/v3/referencePrice), её нет — средняя за avgPriceMins = {} мин \
                 (GET /api/v3/avgPrice; 0 — последняя цена GET /api/v3/ticker/price)",
                num::int(v, "avgPriceMins")?
            ),
            ..PriceBandRule::default()
        };
        out.push(Filter {
            avg_mins: num::int(v, "avgPriceMins")?,
            rule,
        });
    }
    Ok(out)
}

/// Правило для справочника ядра (SpotPairState.price_band): первый фильтр; при двух — в тексте опорной цены оба
/// (множители — первого: у фильтров могут быть разные сроки средней, складывать их нельзя). None — фильтров нет.
/// Ошибок нет.
pub fn summary(list: &[Filter]) -> Option<PriceBandRule> {
    let first = list.first()?;
    let mut rule = first.rule.clone();
    if list.len() > 1 {
        let all: Vec<&str> = list.iter().map(|f| f.rule.reference.as_str()).collect();
        rule.reference = all.join("; ");
    }
    Some(rule)
}

/// Что делает: коридор пары сейчас — контракт price_band (ядро — перед покупкой). Принимает: окружение, справочник пар,
/// пару, лучшего покупателя из стакана в памяти (None — свежего стакана нет). Возвращает: None — у пары нет фильтров; Some —
/// границы фильтров с правилом исполнения PRICE_RANGE (with_range). Ошибки: как у now.
/// Решение 662: PRICE_RANGE считается по референсной цене того же чтения (лишнего запроса нет); её нет, правил нет или они
/// старше срока — только фильтры. На среднюю и последнюю цену правило не переходит. У пары только с PRICE_RANGE — None.
pub async fn read(
    ctx: &Ctx,
    symbols: &Symbols,
    on: &Pair,
    bid: Option<Decimal>,
) -> GatewayResult<Option<PriceBand>> {
    let Some(n) = now(ctx, symbols, on).await? else {
        return Ok(None);
    };
    Ok(Some(
        match symbols.exec.get(ctx, &n.symbol).zip(n.reference) {
            Some((rule, price)) => with_range(n.band, &rule, price, bid),
            None => n.band,
        },
    ))
}

/// Что делает: решение 662 — границы фильтров вместе с правилом исполнения PRICE_RANGE. Покупка на Binance идёт сразу: обе
/// границы — от референсной цены. Продажа идёт после перевода, а предел биржа пересчитает в момент исполнения
/// (https://github.com/binance/binance-spot-api-docs/blob/master/faqs/price_range_execution_rules.md): верхняя граница вход не
/// запрещает (резкий рост сделку не закрывает), нижняя — от меньшей из референсной цены и лучшего покупателя (отсекает мусорный
/// хвост, но не рынок, который опустился раньше референсной). Границы фильтров не ослабляются.
/// Принимает: границы фильтров, правило, референсную цену, лучшего покупателя (None — нижней границы PRICE_RANGE у продажи
/// нет). Возвращает: границы. Ошибок нет.
pub fn with_range(
    mut band: PriceBand,
    rule: &PriceBandRule,
    reference: Decimal,
    bid: Option<Decimal>,
) -> PriceBand {
    let buy = rule.at(Some(reference), String::new());
    band.buy_max = tighter_max(band.buy_max, buy.buy_max);
    band.buy_min = tighter_min(band.buy_min, buy.buy_min);
    let low = bid.map(|b| b.min(reference));
    let min = rule.at(low, String::new()).sell_min;
    band.sell_min = tighter_min(band.sell_min, min);
    band.note.push_str(&match (min, low) {
        (Some(_), Some(p)) => format!(
            ", PRICE_RANGE: продажа — нижняя граница от цены {}",
            p.normalize()
        ),
        (_, None) => ", PRICE_RANGE у продажи не учтён: нет свежего стакана".to_string(),
        (None, _) => ", PRICE_RANGE у продажи не учтён: нет множителя".to_string(),
    });
    band
}

/// Коридор фильтров пары сейчас и референсная цена того же чтения (решение 662: по ней же считается PRICE_RANGE).
pub(super) struct Now {
    pub symbol: String,
    pub band: PriceBand,
    /// None — референсной цены у пары нет (границы — от средней или последней).
    pub reference: Option<Decimal>,
}

/// Что делает: по каждому фильтру пары его опорная цена, итог — строже из границ. Принимает: окружение, справочник пар,
/// пару. Возвращает: None — у пары нет фильтров (запроса нет); Some — границы и референсная цена.
/// Ошибки: BadResponse — пары нет, ответ не разобран, mins средней не равен avgPriceMins; сбои запроса — rest.rs.
pub(super) async fn now(ctx: &Ctx, symbols: &Symbols, on: &Pair) -> GatewayResult<Option<Now>> {
    let rules = symbols.rules(ctx, &on.ticker, on.cash())?;
    if rules.price_bands.is_empty() {
        return Ok(None);
    }
    let q = || vec![("symbol", rules.symbol.clone())];
    // Ревью t180, Н3: запросы — одновременно, а не цепочкой: референсная цена (общая для обоих фильтров) и, если
    // фильтру она понадобится, средняя (один запрос — у пары одна средняя) и последняя цена. Запасные ответы
    // разбираются только если референсной нет.
    let need = |avg: bool| rules.price_bands.iter().any(|f| (f.avg_mins != 0) == avg);
    let get = |path: &'static str, on: bool| async move {
        if on {
            Some(rest::public(ctx, path, q()).await)
        } else {
            None
        }
    };
    let (r, avg, last) = tokio::join!(
        rest::public(ctx, "/api/v3/referencePrice", q()),
        get("/api/v3/avgPrice", need(true)),
        get("/api/v3/ticker/price", need(false)),
    );
    let reference = match r {
        Ok(v) => reference_price(&v)?,
        Err(e) if super::errors::code_of(&e) == Some(NO_REFERENCE) => None,
        Err(e) => return Err(e),
    };
    let mut band = PriceBand::default();
    let mut notes = Vec::new();
    for f in &rules.price_bands {
        let (price, how) = match (reference, f.avg_mins) {
            (Some(r), _) => (r, "referencePrice"),
            (None, 0) => (num::dec(fallback(&last)?, "price")?, "последняя цена"),
            (None, m) => (avg_price(fallback(&avg)?, m)?, "средняя цена"),
        };
        let b = f.rule.at(Some(price), String::new());
        band.buy_max = tighter_max(band.buy_max, b.buy_max);
        band.buy_min = tighter_min(band.buy_min, b.buy_min);
        band.sell_max = tighter_max(band.sell_max, b.sell_max);
        band.sell_min = tighter_min(band.sell_min, b.sell_min);
        notes.push(format!("{how} {}", price.normalize()));
    }
    band.note = format!("Binance {}: {}", rules.symbol, notes.join(", "));
    Ok(Some(Now {
        symbol: rules.symbol,
        band,
        reference,
    }))
}

/// Ответ запасного запроса (средняя или последняя цена). Принимает: итог запроса (None — не запрашивался). Возвращает:
/// тело ответа. Ошибки: ошибка запроса как есть; Internal — ответа нет, хотя он нужен (не должно случаться: запрос
/// делается для каждого вида фильтра пары).
fn fallback(r: &Option<GatewayResult<Value>>) -> GatewayResult<&Value> {
    match r {
        Some(Ok(v)) => Ok(v),
        Some(Err(e)) => Err(e.clone()),
        None => Err(crate::gateway::errors::GatewayError::new(
            crate::gateway::errors::ErrorCode::Internal,
            None,
            "Binance: запасная цена коридора не запрошена",
        )),
    }
}

/// Код Binance «у пары никогда не было референсной цены» (rest-api.md#referenceprice).
const NO_REFERENCE: i64 = -2043;

/// Референсная цена из ответа GET /api/v3/referencePrice. Возвращает: None — referencePrice null; Some — цена > 0.
/// Ошибка BadResponse — поле не число или не больше нуля.
pub fn reference_price(v: &Value) -> GatewayResult<Option<Decimal>> {
    match num::dec_opt(v, "referencePrice")? {
        Some(p) if p > Decimal::ZERO => Ok(Some(p)),
        Some(_) => Err(super::errors::bad(
            "referencePrice не больше нуля",
            &v.to_string(),
        )),
        None => Ok(None),
    }
}

/// Средняя цена из ответа GET /api/v3/avgPrice — только если её срок (mins) равен avgPriceMins фильтра. Принимает:
/// ответ, avgPriceMins. Ошибка BadResponse — срок другой (это не та средняя, что у фильтра), нет полей, цена ≤ 0.
pub fn avg_price(v: &Value, avg_mins: i64) -> GatewayResult<Decimal> {
    let mins = num::int(v, "mins")?;
    if mins != avg_mins {
        return Err(super::errors::bad(
            &format!(
                "avgPrice за {mins} мин, а у фильтра avgPriceMins = {avg_mins} — границы коридора неизвестны"
            ),
            &v.to_string(),
        ));
    }
    let p = num::dec(v, "price")?;
    if p <= Decimal::ZERO {
        return Err(super::errors::bad(
            "avgPrice не больше нуля",
            &v.to_string(),
        ));
    }
    Ok(p)
}
