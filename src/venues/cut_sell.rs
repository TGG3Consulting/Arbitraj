//! Файл: venues/cut_sell.rs
//! Что делает: решение 686 — биржа отклонила ЛИМИТНУЮ продажу кодом «уменьшите объём»: тот же ордер ставится на половину,
//! снова отказ — ещё на половину. Биржа приняла часть — деление кончилось: её факт уходит ядру, остаток ядро продаёт обычным
//! путём частичной продажи (661, sell.rs filled) по свежей цене и с прежним порогом. Обёртка одна на биржи, чтобы копии не
//! разошлись; постановку, свой id и правила пары каждый раз делает прежний trade.rs биржи. Какой код просит уменьшить, знает
//! только адаптер (errors.rs cut_size).
//! Не делится: покупка, другой код, рыночная продажа (у неё нет предела цены; сюда она не попадает — свой метод контракта).
//! Двойной продажи нет: следующий ордер — только после ответа с кодом отказа, в полёте всегда один.
//! После деления отказ «цена вне диапазона» отдаётся как OrderRejected: иначе ядро поставило бы рыночный на ВЕСЬ объём (268).
//! Кто вызывает: venues/{poloniex,coinex}/mod.rs trade.
//! От чего зависит: settings/read.rs, storage/journal.rs, gateway/step_meter.rs, venues/market_cap.rs (floor).
//! Настройки: stuck.unsent_retries_max — сколько раз делить один ордер; не задана или 0 — деления нет. Решение 688: предел общий
//! с подбором цены (band_sell.rs, он внутри постановки) — ордеров сверх первого вместе не больше этого числа.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Side, TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::step_meter;
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::storage::journal::{Journal, Level};

/// Что у биржи своё.
pub struct Cut<'a> {
    pub settings: &'a Store,
    pub journal: &'a Journal,
    /// ID площадки — для журнала.
    pub venue: &'static str,
    /// Запрос постановки ордера, «метод путь», как его пишет gateway/step_meter.rs.
    pub post: &'static str,
    /// Биржа просит уменьшить объём (errors.rs cut_size).
    pub asks: fn(&GatewayError) -> bool,
    /// Решение 688: ордера сверх первого за этот вызов trade — общий счёт с подбором цены.
    pub spent: &'a AtomicU64,
}

/// Что делает: ставит ордер; продажу, отклонённую «уменьшите объём», ставит на половину — не больше N раз.
/// Принимает: своё у биржи, запрос ядра, шаг количества пары по тикеру (None — без округления здесь), постановку ордера.
/// Возвращает: факт одного принятого ордера; в request — исходное количество. Ошибки: без деления — как у постановки;
/// после деления — finish.
pub async fn trade<F>(
    cut: Cut<'_>,
    req: TradeRequest,
    step: impl Fn(&str) -> Option<Decimal>,
    order: impl Fn(TradeRequest) -> F,
) -> GatewayResult<TradeResult>
where
    F: Future<Output = GatewayResult<TradeResult>>,
{
    // Решение 770: ID ордера обмена один — делить объём на ордера с ним нельзя.
    if super::own_id::fixed(&req) {
        return order(req).await;
    }
    let (mut qty, mut max) = (req.qty, 0);
    let mut last: Option<GatewayError> = None;
    let mut cuts = 0;
    let (res, said) = loop {
        let part = TradeRequest { qty, ..req.clone() };
        let res = order(part).await;
        let e = match (res, last.take()) {
            (Err(e), _) if req.side == Side::Sell && (cut.asks)(&e) => e,
            (res, None) => return res,
            (res, Some(was)) => {
                let said = was.message.clone();
                break (finish(res, was, req.qty, qty), said);
            }
        };
        if cuts == 0 {
            let name = "stuck.unsent_retries_max";
            max = cut.settings.integer(name, At::default()).unwrap_or(0);
        }
        if cut.spent.load(Ordering::Relaxed) >= max {
            if cuts == 0 {
                return Err(e);
            }
            let said = e.message.clone();
            let why = format!("просили {}, уменьшали {cuts} раз, до {qty}", plain(req.qty));
            break (Err(noted(e, &why)), said);
        }
        cuts += 1;
        cut.spent.fetch_add(1, Ordering::Relaxed);
        let half = qty / Decimal::TWO;
        qty = super::market_cap::floor(half, step(&req.asset.ticker).unwrap_or_default());
        // Хронология сделки: причина — у самого отклонённого запроса (он в журнале запросов последний).
        let next = format!("{} — просили {}, пробуем {qty}", e.message, plain(req.qty));
        step_meter::annotate_response(cut.post, &next);
        last = Some(e);
    };
    // Строка журнала — после ордера: запись в базу его не задерживает.
    let end = match &res {
        Ok(r) => format!("принято {qty}, исполнено {}", plain(r.filled_qty)),
        Err(e) => format!("не продано: {}", e.message),
    };
    let text = format!(
        "{}: биржа просила уменьшить объём ({said}); просили {}, {end} (решение 686)",
        req.asset.ticker,
        plain(req.qty)
    );
    let _ = cut
        .journal
        .write(Level::Warn, "venue.order", Some(cut.venue), text, None)
        .await;
    res
}

/// Что делает: итог после хотя бы одного деления. Принимает: ответ на последнюю часть, прежний отказ биржи, сколько просило
/// ядро, количество части. Возвращает: факт с исходным количеством в request. Ошибки: местное правило пары (сырого ответа
/// нет) — прежний отказ биржи с пояснением; «цена вне диапазона» — OrderRejected (рыночного на весь объём не будет);
/// «исход неизвестен» — та же ошибка с количеством части (человек ищет на бирже именно его); прочие — как есть.
fn finish(
    res: GatewayResult<TradeResult>,
    was: GatewayError,
    asked: Decimal,
    qty: Decimal,
) -> GatewayResult<TradeResult> {
    let asked_text = plain(asked);
    let e = match res {
        Ok(mut r) => {
            r.request.qty = asked;
            return Ok(r);
        }
        Err(e) => e,
    };
    Err(match e.code {
        ErrorCode::OrderRejected if e.raw.is_none() => {
            let why = format!(
                "просили {asked_text}, уменьшали до {qty} — меньше минимума или не по правилам пары ({})",
                e.message
            );
            noted(was, &why)
        }
        ErrorCode::PriceOutOfRange => {
            let why = format!("просили {asked_text}, уменьшали до {qty}");
            noted(e.no_price_range(), &why)
        }
        ErrorCode::OutcomeUnknown => noted(e, &format!("просили {asked_text}, отправлено {qty}")),
        _ => e,
    })
}

/// Пояснение — перед текстом биржи: известный код уведомление заменяет своей фразой вместе с хвостом (notify/reason.rs).
/// Ошибок нет.
fn noted(mut e: GatewayError, why: &str) -> GatewayError {
    e.message = format!("{why}: {}", e.message);
    e
}

/// Что делает: отказ биржи на ордер (OrderRejected) с кодом из списка — по полю code сырого ответа, не по тексту.
/// Принимает: ошибку, коды. Возвращает: нет — другой единый код, сырого ответа нет (местное правило), код не из списка.
/// Ошибок нет.
pub fn code_in(e: &GatewayError, codes: &[&str]) -> bool {
    let code = || {
        let body: Value = serde_json::from_str(e.raw.as_deref()?).ok()?;
        match body.get("code")? {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };
    e.code == ErrorCode::OrderRejected && code().is_some_and(|c| codes.contains(&c.as_str()))
}

/// Число без хвостовых нулей. Ошибок нет.
fn plain(v: Decimal) -> Decimal {
    v.normalize()
}
