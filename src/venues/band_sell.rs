//! Файл: venues/band_sell.rs
//! Что делает: решение 688 — биржа отклонила лимитную продажу по НИЖНЕМУ пределу цены: тот же IOC на то же количество ставится
//! снова с ценой внутри предела, биржа берёт всё, что в него помещается. Новая цена: число из отказа → официальный предел
//! биржи (один запрос) → цена по свежему стакану для половины объёма, четверти и так далее. Факт уходит ядру, остаток оно
//! ведёт обычным путём частичной продажи. Обёртка одна на 12 бирж; свой ID, правила пары и поиск ордера — прежний trade.rs.
//! До первого ордера здесь ничего не читается и не проверяется; покупка, рыночная продажа и другие коды — как раньше.
//! Цена нового ордера всегда выше отклонённой: порог убытка, с которым ядро решило продавать, не обходится.
//! Двойной продажи нет: следующий ордер — только после отказа, при котором продано ноль; «исход неизвестен» кончает подбор.
//! Кто вызывает: venues/<биржа>/mod.rs trade (Poloniex и CoinEx — внутри venues/cut_sell.rs).
//! От чего зависит: band_low.rs (что сказала биржа), band_price.rs (следующая цена), gateway/{frozen,price_band,sell_band,step_meter}.rs,
//! settings/read.rs, storage/journal.rs.
//! Настройки: stuck.unsent_retries_max — сколько ордеров сверх первого можно поставить; не задана или 0 — ничего не меняется.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use rust_decimal::Decimal;

use super::band_low::Low;
use super::band_price::{Pair, next};
use crate::core::types::{Asset, PriceLevel, Side, TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::frozen::QuoteSnapshot;
use crate::gateway::price_band::{Miss, PriceBand};
use crate::gateway::sell_band::SellBand;
use crate::gateway::step_meter;
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::storage::journal::{Journal, Level};

/// Что у биржи своё.
pub struct Band<'a> {
    pub settings: &'a Store,
    pub journal: &'a Journal,
    /// ID площадки — для журнала.
    pub venue: &'static str,
    /// Запрос постановки ордера, «метод путь», как его пишет gateway/step_meter.rs.
    pub post: &'static str,
    /// Отказ по нижнему пределу цены (errors.rs low или band_low.rs any_price).
    pub low: fn(&GatewayError) -> Low,
    /// Ордера сверх первого за этот вызов trade — общий счёт с делением объёма (686).
    pub spent: &'a AtomicU64,
}

/// Покупатели из снимка стакана в памяти биржи. None — стакан устарел или его нет. Ошибок нет.
pub fn bids(s: GatewayResult<QuoteSnapshot>) -> Option<Vec<PriceLevel>> {
    s.ok()?.book().map(|b| b.bids.clone())
}

/// Предел из коридора ручных кнопок (решение 521): только граница лимитной продажи. Ошибок нет.
pub fn from_sell(b: SellBand) -> PriceBand {
    PriceBand {
        sell_min: b.limit_min,
        note: b.note,
        ..PriceBand::default()
    }
}

/// Официального предела запросом у биржи нет (или он не подтверждён). Ошибок нет.
pub async fn no_limit(_: Asset) -> GatewayResult<Option<PriceBand>> {
    Ok(None)
}

/// Что делает: ставит ордер; продажу, отклонённую по нижнему пределу цены, ставит снова внутри предела.
/// Принимает: своё у биржи, запрос ядра, правила пары монеты, официальный предел, свежих покупателей, постановку ордера.
/// Возвращает: факт одного исполненного ордера; в request — исходные количество и цена. Ошибки: другой отказ — как у
/// постановки; после подбора — again.
pub async fn trade<F, L, B>(
    band: Band<'_>,
    req: TradeRequest,
    pair: impl Fn(&Asset) -> Option<Pair>,
    limit: impl Fn(Asset) -> L,
    bids: impl Fn(Asset) -> B,
    order: impl Fn(TradeRequest) -> F,
) -> GatewayResult<TradeResult>
where
    F: Future<Output = GatewayResult<TradeResult>>,
    L: Future<Output = GatewayResult<Option<PriceBand>>>,
    B: Future<Output = Option<Vec<PriceLevel>>>,
{
    let sale = (req.side == Side::Sell).then(|| req.clone());
    match (order(req).await, sale) {
        (Err(e), Some(req)) if (band.low)(&e) != Low::No => {
            again(band, req, e, pair, limit, bids, order).await
        }
        (res, _) => res,
    }
}

/// Что делает: подбор после отказа `first`. Возвращает: факт с исходными количеством и ценой в request. Ошибки: ничего не
/// продано, предел не понят, попытки кончились — `first` (пробовали — с пояснением); иначе — ошибка нового ордера (keeps_first).
/// Работа — в куче: стек обычной продажи не растёт.
fn again<F, L, B>(
    band: Band<'_>,
    req: TradeRequest,
    first: GatewayError,
    pair: impl Fn(&Asset) -> Option<Pair>,
    limit: impl Fn(Asset) -> L,
    bids: impl Fn(Asset) -> B,
    order: impl Fn(TradeRequest) -> F,
) -> Pin<Box<impl Future<Output = GatewayResult<TradeResult>>>>
where
    F: Future<Output = GatewayResult<TradeResult>>,
    L: Future<Output = GatewayResult<Option<PriceBand>>>,
    B: Future<Output = Option<Vec<PriceLevel>>>,
{
    Box::pin(async move {
        let max = band.settings.integer("stuck.unsent_retries_max", At::default()).unwrap_or(0);
        let full = || band.spent.load(Ordering::Relaxed) >= max;
        let rules = if full() { None } else { pair(&req.asset) };
        let Some(p) = rules.filter(|p| p.ioc) else {
            return Err(first);
        };
        let Some(mut refused) = (p.up)(req.worst_price) else {
            return Err(first);
        };
        let (from, mut half) = (Instant::now(), req.qty);
        let (mut low, mut asked, mut tried) = ((band.low)(&first), false, Vec::<String>::new());
        // Хронология сделки: причина — у самого отклонённого запроса (он в журнале запросов последний).
        step_meter::annotate_response(band.post, &format!("{} — ищем цену внутри предела", first.message));
        let (res, end) = loop {
            if full() {
                break (None, "попытки кончились".to_string());
            }
            let mut floor = low.number();
            if floor.is_none() && !asked {
                asked = true;
                let now = limit(req.asset.clone()).await.ok().flatten();
                match now.and_then(|b| b.miss(Side::Sell, refused)) {
                    Some(Miss::Far(v)) => floor = Some(v),
                    Some(Miss::Wrong(v)) => break (None, format!("цена выше верхнего предела {}", plain(v))),
                    None => {}
                }
            }
            let book = bids(req.asset.clone()).await;
            let price = match next(&p, book.as_deref(), refused, floor, &mut half, req.qty) {
                Ok(v) => v,
                Err(why) => break (None, why.to_string()),
            };
            band.spent.fetch_add(1, Ordering::Relaxed);
            tried.push(plain(price).to_string());
            let part = TradeRequest { worst_price: price, ..req.clone() };
            let e = match order(part).await {
                Ok(mut r) if r.filled_qty > Decimal::ZERO => {
                    let end = format!("исполнено {}", plain(r.filled_qty));
                    r.request.qty = req.qty;
                    r.request.worst_price = req.worst_price;
                    break (Some(Ok(r)), end);
                }
                Ok(_) => break (None, "новый ордер не исполнился".to_string()),
                Err(e) => e,
            };
            low = (band.low)(&e);
            if low != Low::No {
                step_meter::annotate_response(band.post, &e.message);
                refused = price;
                continue;
            }
            if keeps_first(&e) {
                break (None, e.message);
            }
            let why = format!("после отказа по цене отправлено {} по {}", plain(req.qty), plain(price));
            let e = if [ErrorCode::OutcomeUnknown, ErrorCode::OrderRejected].contains(&e.code) { noted(e, &why) } else { e };
            break (Some(Err(e.clone())), e.message);
        };
        let prices = tried.join(", ");
        // Строка журнала — после ордеров: запись в базу их не задерживает.
        let text = format!(
            "{}: биржа не приняла продажу по нижнему пределу цены ({}); просили {} по {}, пробовали цены: {}; {end}; {} мс (решение 688)",
            req.asset.ticker,
            first.message,
            plain(req.qty),
            plain(req.worst_price),
            if tried.is_empty() { "нет" } else { prices.as_str() },
            from.elapsed().as_millis()
        );
        let _ = band.journal.write(Level::Warn, "venue.order", Some(band.venue), text, None).await;
        res.unwrap_or_else(|| {
            let same = tried.is_empty();
            Err(if same { first } else { noted(first, &format!("пробовали и по {prices} — не продано")) })
        })
    })
}

/// Новый ордер ничего не продал, а его ошибка ядру не нужна: оно получает первый отказ и идёт прежним путём. Не так — другой
/// отказ биржи (и при HTTP 5XX: рыночный по такому ответу не ставится), снятие диапазоном исполнения (683), лимит, нет связи.
/// Ошибок нет.
fn keeps_first(e: &GatewayError) -> bool {
    match e.code {
        ErrorCode::PriceOutOfRange | ErrorCode::InsufficientBalance => true,
        ErrorCode::OrderNotFilled => !e.out_of_range,
        ErrorCode::OrderRejected => e.raw.is_none(),
        _ => false,
    }
}

/// Пояснение — перед текстом биржи: известный код уведомление заменяет своей фразой вместе с хвостом (notify/reason.rs).
/// Ошибок нет.
fn noted(mut e: GatewayError, why: &str) -> GatewayError {
    e.message = format!("{why}: {}", e.message);
    e
}

/// Число без хвостовых нулей. Ошибок нет.
fn plain(v: Decimal) -> Decimal {
    v.normalize()
}
