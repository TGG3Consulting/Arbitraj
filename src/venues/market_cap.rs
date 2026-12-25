//! Файл: venues/market_cap.rs
//! Что делает: решение 662 — уменьшение РЫНОЧНОЙ ПРОДАЖИ до рыночного максимума биржи: одна формула на все биржи, чтобы
//! восемь копий не разошлись. Максимум бывает в монетах (Bybit, HTX, Gate, Binance) и в деньгах (BingX, OKX, MEXC,
//! Bitget — coins). Какое поле биржи читать, знает только её адаптер.
//! Предел неизвестен, цены нет, после уменьшения ордер не прошёл бы правила пары — количество прежнее: решает биржа.
//! Местных отказов и запросов здесь нет.
//! Оговорка: правила пары (ok в cut) — это и верхние пределы LIMIT, сумма — по лучшему покупателю. Уменьшенный ордер больше
//! такого предела — уменьшения нет, уходит прежнее количество. На записях бирж рыночный предел ниже лимитного — не встречалось.
//! Кто вызывает: адаптеры бирж (venues/<биржа>/market_sell.rs; top — mod.rs).
//! От чего зависит: gateway/frozen.rs (снимок стакана из памяти), storage/journal.rs (строка о факте).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::PriceLevel;
use crate::gateway::errors::GatewayResult;
use crate::gateway::frozen::FrozenBook;
use crate::storage::journal::{Journal, Level};

/// Лучшие цены стакана из памяти. None — стакан устарел, пуст или ставки комиссии нет.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Top {
    /// Лучший покупатель.
    pub bid: Option<Decimal>,
    /// Лучший продавец.
    pub ask: Option<Decimal>,
}

/// Что делает: лучшие цены из снимка стакана в памяти (books.freeze: копия, без запросов; устаревший — ошибка).
/// Принимает: итог freeze. Возвращает: Top; ошибка снимка — обе цены None. Ошибок нет.
pub fn top(book: GatewayResult<FrozenBook>) -> Top {
    let best = |levels: &[PriceLevel]| levels.first().map(|l| l.price).filter(positive);
    book.map(|f| Top {
        bid: best(&f.book.bids),
        ask: best(&f.book.asks),
    })
    .unwrap_or_default()
}

/// Что делает: предел в деньгах → предел в монетах. Предел нарушен, только если сумма больше него уже по лучшему
/// покупателю; тогда количество — предел ÷ лучший продавец: из двух цен стакана она выше и предел завышает реже (от какой
/// цены считает биржа, документация не говорит). Между двумя оценками решает биржа.
/// Принимает: количество, предел суммы, лучшие цены. Возвращает: монеты; None — не нарушен, неизвестен или нет цены.
/// Ошибок нет.
pub fn coins(qty: Decimal, limit: Option<Decimal>, top: Top) -> Option<Decimal> {
    let (limit, bid, ask) = (limit.filter(positive)?, top.bid?, top.ask?);
    if qty.checked_mul(bid)? <= limit {
        return None;
    }
    limit.checked_div(ask)
}

/// Что делает: количество рыночной продажи под предел в монетах. Принимает: количество после правил пары, предел (None —
/// неизвестен), шаг количества, проверку «ордер с таким количеством прошёл бы правила пары». Возвращает: меньшее
/// количество вниз до шага; то же количество — предел не нарушен, неизвестен или уменьшенный ордер правил не прошёл бы.
/// Ошибок нет.
pub fn cut(
    qty: Decimal,
    cap: Option<Decimal>,
    step: Decimal,
    ok: impl Fn(Decimal) -> bool,
) -> Decimal {
    cap.filter(positive)
        .filter(|c| *c < qty)
        .map(|c| floor(c, step))
        .filter(|q| positive(q) && ok(*q))
        .unwrap_or(qty)
}

/// Вниз до шага (шаг 0 — без округления). Ошибок нет.
pub fn floor(v: Decimal, step: Decimal) -> Decimal {
    if !positive(&step) {
        return v;
    }
    v.checked_div(step)
        .and_then(|n| n.floor().checked_mul(step))
        .map_or(v, |q| q.normalize())
}

/// Что делает: текст «ордер уменьшен». Принимает: символ, сколько просило ядро и сколько ушло, шаг количества, имя и
/// значение правила в справочнике биржи. Возвращает: None — разница только от округления до шага. Ошибок нет.
pub fn note(
    symbol: &str,
    (asked, sent): (Decimal, Decimal),
    step: Decimal,
    name: &str,
    limit: Option<Decimal>,
) -> Option<String> {
    let less = asked - sent;
    (positive(&less) && less >= step).then(|| {
        let limit = limit.map_or(String::new(), |v| format!(" = {}", v.normalize()));
        format!(
            "{symbol}: рыночная продажа уменьшена по рыночному правилу биржи {name}{limit} — просили {}, отправлено {} (решение 662)",
            asked.normalize(),
            sent.normalize()
        )
    })
}

/// Что делает: строка venue.order об уменьшении — ПОСЛЕ ордера, чтобы запись в базу его не задерживала. Принимает:
/// журнал, площадку, текст (None — писать нечего). Ошибок нет (сбой журнала ордер не меняет).
pub async fn log(journal: &Journal, venue: &str, text: Option<String>) {
    if let Some(m) = text {
        let _ = journal
            .write(Level::Info, "venue.order", Some(venue), m, None)
            .await;
    }
}

/// Больше нуля. Ошибок нет.
fn positive(v: &Decimal) -> bool {
    *v > Decimal::ZERO
}
