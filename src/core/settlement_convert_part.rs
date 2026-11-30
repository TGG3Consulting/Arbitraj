//! Файл: core/settlement_convert_part.rs.
//! Что делает: решение владельца 30.11.2026 — возврат выручки путём денежного круга (usdt_return_circle.rs) так же, как
//! сделка круга (settlement_convert_miss.rs): конверсия USDC → USDT на бирже не прошла по нашей цене (отказ до ордера
//! по лимиту или IOC с остатком выше пыли) — без повторов сразу часть возврата «не вернулись» с отметкой (план сделки,
//! PARTS по площадке части), запись «Ручного управления» и Telegram (settlement_convert_record::part, usdt.not_returned)
//! с хронологией (что за возврат, сколько USDC зачислено, лимит, стакан) и теми же тремя кнопками
//! (settlement_convert_manual.rs): «Сконвертировано вручную» (предел manual.sold_max_over_pct —
//! settlement_convert_check.rs), «Оставить как USDC» (итог по ledger_rate), «Конвертировать по рынку» (ключ журнала
//! «<путь>m<номер>», номер до POST — settlement_convert_manual::attempt). Частичный IOC — USDT за исполненную часть
//! засчитываются в возврат (credited), в запись идёт только остаток. Итог кнопки — часть «вернулись» (UsdtReturn::Done:
//! ушло — USDT учёта ушедшего USDC, зачислено — все полученные USDT; затраты возврата — в итог сделки).
//! Прямой перегон USDT (BSC) сюда не попадает: отметка ставится только путём круга.
//! Кто вызывает: usdt_return_circle.rs (mark), usdt_return_retry.rs (is_miss), manual_usdt.rs (get),
//! settlement_convert_manual.rs (command).
//! От чего зависит: settlement_convert_miss.rs (Miss, book_text), settlement_convert_manual.rs, settlement_cash.rs,
//! settlement_convert_check.rs, ledger_rate.rs, dust.rs, usdt_return_parts.rs, usdt_return_state.rs, persist.rs, ledger.rs.
//! Настройки: нет своих.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::deal::Deal;
use super::engine::{Core, lk};
use super::op_error::OpError;
use super::settlement_convert_manual::{What, amount, attempt};
use super::settlement_convert_miss::Miss;
use super::settlement_market::Market;
use super::types::VenueId;
use super::usdt_return_state::{self as st, UsdtReturn};

/// Ключ отметок частей в плане сделки (объект: площадка части → PartMiss).
pub const PARTS: &str = "usdt_convert_miss";
/// Начало текста отказа попытки возврата (по нему usdt_return_retry::fail не повторяет).
pub const PREFIX: &str = "конверсия возврата не прошла по нашей цене";

/// Отметка части возврата «конверсия не прошла».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartMiss {
    pub miss: Miss,
    pub market: Market,
    /// Ключ пути возврата («<сделка>u»): база ключей попыток по рынку.
    pub path: String,
    /// Сумма части (монета площадки части).
    pub amount: Decimal,
    pub to: VenueId,
    /// USDT учёта, которыми записан ушедший USDC (proceeds_ledger::ledger_of).
    pub sent: Decimal,
    /// USDT, уже полученные конверсиями этой части.
    pub credited: Decimal,
    #[serde(default)]
    pub fee_usd: Option<Decimal>,
}

/// Что делает: отметка части. Принимает: сделку, площадку части. Ошибок нет (нет или не читается — None).
pub fn get(d: &Deal, at: &VenueId) -> Option<PartMiss> {
    let v = d.plan.get(PARTS)?.get(&at.0)?.clone();
    serde_json::from_value(v).ok()
}

/// Записать (Some) или снять (None) отметку части. Ошибок нет.
fn put(d: &mut Deal, at: &VenueId, pm: Option<&PartMiss>) {
    match pm {
        Some(p) => {
            if !d.plan.get(PARTS).is_some_and(|v| v.is_object()) {
                d.plan[PARTS] = serde_json::json!({});
            }
            d.plan[PARTS][&at.0] = serde_json::to_value(p).unwrap_or_default();
        }
        None => {
            if let Some(o) = d.plan.get_mut(PARTS).and_then(|v| v.as_object_mut()) {
                o.remove(&at.0);
            }
        }
    }
}

/// Что делает: ошибка попытки — «конверсия не прошла» (без повторов). Принимает: ошибку. Ошибок нет.
pub fn is_miss(e: &OpError) -> bool {
    e.message.starts_with(PREFIX)
}

/// Что делает: отметка и хронология в живой сделке (сохраняет состояние части вызывающий — usdt_return_retry::fail →
/// mark_not_returned). Принимает: ядро, id сделки, площадку части, отметку, сколько USDC зачислено на бирже. Возвращает:
/// ошибку попытки с PREFIX. Ошибок нет.
pub(super) async fn mark(
    core: &Core,
    deal: &str,
    from: &VenueId,
    mut pm: PartMiss,
    credited_usdc: Decimal,
) -> OpError {
    let m = &pm.market;
    pm.miss.value = super::ledger_rate::to_ledger(core, &m.dex, pm.miss.usdc)
        .await
        .ok();
    let (s, q) = (m.cex_symbol(), &m.quote);
    let note = format!(
        "Возврат выручки {} {s} с {} на {} путём круга: зачислено на {} {credited_usdc} {s}, конверсия {s} → {q} по нашему курсу не прошла: {}; наш лимит {}; уже получено {} {q}; стакан {}",
        pm.amount,
        from.0,
        pm.to.0,
        pm.to.0,
        pm.miss.why,
        pm.miss.limit,
        pm.credited,
        super::settlement_convert_miss::book_text(core, m)
    );
    let why = format!("{PREFIX}: {}", pm.miss.why);
    if let Some(d) = lk(&core.inner.deals).get_mut(deal) {
        put(d, from, Some(&pm));
        d.note(note);
    }
    OpError::from(why)
}

/// Что делает: команда кнопки по части возврата. Принимает: ядро, ключ части, действие, кто. Возвращает: текст итога.
/// Ошибки: части нет или она не ждёт решения, ввод, предел, курса нет, конверсия не состоялась.
pub(super) async fn command(
    core: &Core,
    key: &str,
    what: What,
    who: &str,
) -> Result<String, String> {
    let (id, part) = super::usdt_return_parts::parse(key);
    // Под замком: часть «не вернулись» с отметкой → «идёт» (второе нажатие получает отказ).
    let (at, mut pm, back) = {
        let mut deals = lk(&core.inner.deals);
        let d = deals.get_mut(id).ok_or(format!("сделки {id} нет"))?;
        let Some(UsdtReturn::NotReturned {
            amount, at, why, ..
        }) = super::usdt_return_parts::get(d, part.as_ref()).cloned()
        else {
            return Err(format!(
                "возврат {key} не ждёт решения — команда проигнорирована"
            ));
        };
        let pm = get(d, &at).ok_or(format!("у возврата {key} нет записи «конверсия не прошла»"))?;
        let to = pm.to.clone();
        let back = UsdtReturn::NotReturned {
            amount,
            at: at.clone(),
            result_at_failure: None,
            why,
        };
        super::usdt_return_parts::put(
            d,
            UsdtReturn::Pending {
                amount,
                from: at.clone(),
                to,
            },
        );
        (at, pm, back)
    };
    let m = pm.market.clone();
    let (s, q) = (m.cex_symbol().to_string(), m.quote.clone());
    let usdc = pm.miss.usdc;
    let done = match what {
        What::Manual(text) => match amount(&text) {
            Ok(got) => super::settlement_convert_check::check(core, &m, usdc, got)
                .await
                .map(|c| {
                    let c = c.map(|c| format!("; {c}")).unwrap_or_default();
                    let t = format!("Сконвертировано вручную ({who}): {usdc} {s} → {got} {q} (ввод){c}");
                    (got, t, false)
                }),
            Err(e) => Err(e),
        },
        What::Keep => super::ledger_rate::rate(core, &m.dex, usdc).await.map(|r| {
            let v = usdc * r;
            let t = format!(
                "Оставлено как USDC ({who}): {usdc} {s} остаются на балансе {}; в возврат — {} {q} по курсу учёта {}",
                m.cex.0,
                v.round_dp(6),
                r.normalize()
            );
            (v, t, false)
        }),
        What::Market => Box::pin(market(core, id, &at, &mut pm, who)).await,
    };
    let (got, note, left) = match done {
        Ok(v) => v,
        Err(e) => return Err(restore(core, id, &at, back, Some(&pm), e).await),
    };
    pm.credited += got;
    // Остаток после рынка выше пыли — запись остаётся с новым остатком.
    if left {
        let left = format!("{note}; остаток {} {s} ждёт решения", pm.miss.usdc);
        return Ok(restore(core, id, &at, back, Some(&pm), left).await);
    }
    let state = UsdtReturn::Done {
        amount: pm.amount,
        credited: pm.credited,
        from: at.clone(),
        to: pm.to.clone(),
        sent: Some(pm.sent),
        fee_usd: pm.fee_usd,
    };
    if let Some(d) = lk(&core.inner.deals).get_mut(id) {
        put(d, &at, None);
    }
    let text = format!(
        "{note}; возврат {key} закрыт: ушло {} {q}, получено {} {q}",
        pm.sent, pm.credited
    );
    st::set(core, id, state, &text).await;
    Ok(text)
}

/// «Конвертировать по рынку» по части. Принимает: ядро, id сделки, площадку части, отметку (номер попытки и остаток
/// меняются в ней), кто. Возвращает: (получено USDT, строка хронологии, остался ли остаток выше пыли). Ошибки: исход
/// прежней не подтверждён, сбой.
async fn market(
    core: &Core,
    id: &str,
    at: &VenueId,
    pm: &mut PartMiss,
    who: &str,
) -> Result<(Decimal, String, bool), String> {
    let m = pm.market.clone();
    if attempt(core, &m, &pm.path, &mut pm.miss).await? {
        // Номер попытки — в базу до отправки (часть в базе — «не вернулись», в памяти — «идёт»).
        let snap = lk(&core.inner.deals).get(id).cloned();
        if let Some(mut d) = snap {
            put(&mut d, at, Some(pm));
            super::persist::save_deal(&core.inner.deps.db, &d)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    let key = format!("{}m{}", pm.path, pm.miss.market_n);
    let fill = super::settlement_cash::convert_market(core, &key, &m, pm.miss.usdc)
        .await
        .map_err(|e| format!("«Конвертировать по рынку» ({who}), попытка {key}: {e}"))?;
    let rest = (pm.miss.usdc - fill.debit).max(Decimal::ZERO);
    pm.miss.applied_n = pm.miss.market_n;
    pm.miss.usdc = rest;
    let px = if fill.debit.is_zero() {
        pm.miss.limit
    } else {
        fill.credit / fill.debit
    };
    let dust = rest.is_zero() || super::dust::is_dust(core, &m.cex, m.cex_symbol(), rest, px);
    let mut note = format!(
        "Конвертировано по рынку ({who}), ордер {}: {} {} → {} {}",
        fill.order_id,
        fill.debit,
        m.cex_symbol(),
        fill.credit,
        m.quote
    );
    if dust {
        pm.miss.usdc = Decimal::ZERO;
    } else {
        pm.miss.value = super::ledger_rate::to_ledger(core, &m.dex, rest).await.ok();
    }
    note.push_str(&format!("; остаток {rest} {}", m.cex_symbol()));
    Ok((fill.credit, note, !dust))
}

/// Вернуть часть в «не вернулись» (отказ или остаток после рынка) с отметкой и строкой хронологии; сохранить.
/// Возвращает: текст (для ответа). Ошибок нет.
async fn restore(
    core: &Core,
    id: &str,
    at: &VenueId,
    back: UsdtReturn,
    pm: Option<&PartMiss>,
    text: String,
) -> String {
    let d = {
        let mut deals = lk(&core.inner.deals);
        let Some(d) = deals.get_mut(id) else {
            return text;
        };
        super::usdt_return_parts::put(d, back);
        if let Some(p) = pm {
            put(d, at, Some(p));
        }
        d.note(text.clone());
        d.clone()
    };
    super::ledger::save(core, &d).await;
    text
}
