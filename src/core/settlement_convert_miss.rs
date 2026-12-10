//! Файл: core/settlement_convert_miss.rs.
//! Что делает: решение владельца 30.11.2026 (T-SETTLE-IOC закрыт). Обратная конверсия денежного круга USDC → USDT не
//! прошла по нашей цене (лимит minimum_price) — сделка НЕ висит в повторах, а сразу уходит в «Ручное управление»
//! (Step::Halted; экран и Telegram — тем же механизмом записей с кнопками, решение 156) с хронологией: что купили, где
//! и почём, что продали, сколько USDC получено и зачислено, что конверсия не прошла (лимит, цена стакана, исполнено).
//! Когда это «не прошла»:
//! - до отправки: цена стакана на объём хуже лимита (settlement_cash::price_miss) — ордера не было, весь USDC остался;
//! - IOC отправлен и исполнен не полностью: остаток USDC после него — не пыль пары USDC/USDT (шаг, minQty,
//!   minNotional — dust::is_dust). Решение арбитра (вопрос 6): USDT за исполненную часть уже записаны в сделку, в
//!   «Ручное управление» уходит только остаток USDC. Остаток-пыль (округление до шага) — как раньше, баланс счёта.
//!
//! Отметка MARK в плане сделки хранит остаток USDC, лимит и оценку остатка в USDT.
//! Решение 03.12.2026 (шаг 4, часть 1): «Ручное управление» конверсии (кнопки «Сконвертировано вручную», «Оставить как
//! USDC», «Конвертировать по рынку», своя запись экрана, оценка в итоге дня) удалено. Этот файл — часть исполнения
//! круга (settlement_cycle.rs, settlement_run.rs) и удаляется вместе с ним (шаг 4, часть 2); до тех пор остановленная
//! сделка с отметкой — обычная остановленная сделка экрана «Ручное управление».
//! Кто вызывает: settlement_cycle.rs (returned, mark, clear), settlement_run.rs (halt_if_marked).
//! От чего зависит: settlement_path.rs (get, Progress), settlement_cash.rs (price_miss), dust.rs, ledger_rate.rs,
//! settlement_close.rs (coin_rest), ledger.rs (finish).
//! Решение 508 (Тигран 07.12.2026): перед уходом человеку — автоконвертация по допуску settle.convert_max_loss_pct
//! (settlement_convert_auto.rs); не задана — как раньше.
//! Настройки: нет своих (settle.convert_max_loss_pct — через settlement_convert_auto.rs).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::deal::{Deal, Step};
use super::engine::Core;
use super::settlement_cash::CashFill;
use super::settlement_market::Market;
use super::settlement_path::{Plan, Progress};
use super::settlement_transfer::Movement;
use super::types::{Side, TradeResult};

/// Ключ отметки в плане сделки.
pub const MARK: &str = "settlement_convert_miss";

/// Отметка «конверсия не прошла» (deal.plan[MARK]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Miss {
    /// Сколько USDC (символ биржи) ждёт решения на бирже круга.
    pub usdc: Decimal,
    /// Наш лимит цены конверсии (minimum_price решения).
    pub limit: Decimal,
    /// Причина — для хронологии и записи.
    pub why: String,
    /// Оценка остатка в USDT по ledger_rate на момент остановки (None — курса не было).
    #[serde(default)]
    pub value: Option<Decimal>,
    /// Номер последней начатой попытки «Конвертировать по рынку» (кнопка удалена 03.12.2026; поле — для старых записей).
    #[serde(default)]
    pub market_n: u32,
    /// Номер последней учтённой попытки (её итог уже в сделке).
    #[serde(default)]
    pub applied_n: u32,
    /// Биржа круга, символ расчётного актива на ней и валюта учёта пары (для текстов записи).
    #[serde(default)]
    pub venue: String,
    #[serde(default)]
    pub symbol: String,
    #[serde(default)]
    pub quote: String,
}

/// Итог пути возврата для прохода круга.
pub(super) struct Back {
    /// USDT, зачисленные конверсией (0 — не было).
    pub credited: Decimal,
    /// USDC, оставшиеся на бирже после конверсии (или весь USDC — ордера не было).
    pub held: Decimal,
    pub movement: Option<Movement>,
    /// Some — конверсия не прошла по нашей цене (см. шапку).
    pub miss: Option<Miss>,
}

/// Что делает: итог пути возврата круга с разбором «конверсия не прошла». Принимает: ядро, рынок, поручение пути, итог
/// settlement_path::run, наш лимит. Возвращает: Back. Ошибки: прочие отказы пути (как раньше — повторы и ожидание).
pub(super) async fn returned(
    core: &Core,
    m: &Market,
    plan: &Plan,
    path: Result<super::settlement_path::Path, String>,
    limit: Decimal,
    retries_exhausted: bool,
) -> Result<Back, String> {
    let path = match path {
        Ok(v) => v,
        Err(e)
            if super::settlement_cash::price_miss(&e)
                || (retries_exhausted && e.starts_with(super::settlement_cash::FREE_MISS)) =>
        {
            let saved = super::settlement_path::get(&core.inner.deps.db, plan)
                .await?
                .ok_or_else(|| format!("{e}; нет сохранённого пути возврата"))?;
            if saved.conversion.is_some() || !saved.permits(plan, m) {
                return Err(format!("{e}; сохранённый путь уже изменился"));
            }
            let moving = saved
                .movement
                .ok_or_else(|| format!("{e}; нет зачисления {} на бирже", m.cex_symbol()))?;
            let usdc = moving.credit.amount;
            let why = format!(
                "конверсия {usdc} {} → {} не состоялась — ордер не ставился: {e}; зачисление подтверждено {}",
                m.cex_symbol(),
                m.quote,
                moving.credit.updated_at.to_rfc3339()
            );
            let why = if e.starts_with(super::settlement_cash::FREE_MISS) {
                format!(
                    "{why}; отказ по свободному остатку обработан {}",
                    chrono::Utc::now().to_rfc3339()
                )
            } else {
                why
            };
            // Решение 508 (Тигран 07.12.2026): сначала автоконвертация по допуску; не задана — как раньше.
            if let Some(a) = super::settlement_convert_auto::run(core, m, plan, usdc, limit).await {
                let rest = !a.held.is_zero()
                    && !super::dust::is_dust(core, &m.cex, m.cex_symbol(), a.held, limit);
                return Ok(Back {
                    credited: a.credited,
                    held: a.held,
                    movement: Some(moving),
                    miss: rest.then(|| miss(m, a.held, limit, format!("{why}; {}", a.note))),
                });
            }
            return Ok(Back {
                credited: Decimal::ZERO,
                held: usdc,
                movement: Some(moving),
                miss: Some(miss(m, usdc, limit, why)),
            });
        }
        Err(e) => return Err(e),
    };
    let Progress::Returned {
        credited_quote,
        held_cex_amount,
    } = path.progress()
    else {
        return Err("Ожидается возврат в исходной валюте биржи".into());
    };
    let mut miss = (held_cex_amount > Decimal::ZERO
        && !super::dust::is_dust(core, &m.cex, m.cex_symbol(), held_cex_amount, limit))
    .then(|| {
        let why = ioc_why(m, path.conversion.as_ref(), held_cex_amount);
        miss(m, held_cex_amount, limit, why)
    });
    // Решение 508 (Тигран 07.12.2026): остаток после IOC — автоконвертация по допуску; не задана — как раньше.
    let (mut credited_quote, mut held_cex_amount) = (credited_quote, held_cex_amount);
    if let Some(x) = miss.take() {
        match super::settlement_convert_auto::run(core, m, plan, x.usdc, limit).await {
            Some(a) => {
                credited_quote += a.credited;
                held_cex_amount = a.held;
                let rest = !a.held.is_zero()
                    && !super::dust::is_dust(core, &m.cex, m.cex_symbol(), a.held, limit);
                miss = rest.then(|| Miss {
                    usdc: a.held,
                    why: format!("{}; {}", x.why, a.note),
                    ..x
                });
            }
            None => miss = Some(x),
        }
    }
    Ok(Back {
        credited: credited_quote,
        held: held_cex_amount,
        movement: path.movement,
        miss,
    })
}

fn miss(m: &Market, usdc: Decimal, limit: Decimal, why: String) -> Miss {
    Miss {
        usdc,
        limit,
        why,
        value: None,
        market_n: 0,
        applied_n: 0,
        venue: m.cex.0.clone(),
        symbol: m.cex_symbol().to_string(),
        quote: m.quote.clone(),
    }
}

/// Текст «IOC исполнен не полностью». Ошибок нет.
fn ioc_why(m: &Market, c: Option<&CashFill>, held: Decimal) -> String {
    let (s, q) = (m.cex_symbol(), &m.quote);
    match c {
        Some(c) if c.credit.is_zero() => format!(
            "IOC конверсии {s} → {q} (ордер {}) не исполнился по нашему лимиту: исполнено 0, на бирже остаётся {held} {s}",
            c.order_id
        ),
        Some(c) => format!(
            "IOC конверсии {s} → {q} (ордер {}) исполнился частично по нашему лимиту: {} {s} → {} {q} (уже в сделке), на бирже остаётся {held} {s}",
            c.order_id, c.debit, c.credit
        ),
        None => format!("конверсия {s} → {q} не исполнена, на бирже остаётся {held} {s}"),
    }
}

/// Что делает: записывает отметку и хронологию остановки (сделка дальше — halt_if_marked у исполнителя круга).
/// Непроданный остаток монеты — как у обычного закрытия (settlement_close::coin_rest). Принимает: ядро, сделку, рынок,
/// покупку, продажу, купленное, зачислено USDC на биржу, отметку. Возвращает: текст причины (ошибка прохода).
#[allow(clippy::too_many_arguments)]
pub(super) async fn mark(
    core: &Core,
    deal: &mut Deal,
    m: &Market,
    (buy, sell): (&TradeResult, &TradeResult),
    bought: Decimal,
    usdc_credited: Option<Decimal>,
    mut miss: Miss,
) -> String {
    if let Err(e) = super::settlement_close::coin_rest(core, deal, sell.avg_price, bought).await {
        deal.note(format!("Остаток монеты сделки не разобран: {e}"));
    }
    let t = deal.direction.asset.ticker.clone();
    deal.note(format!(
        "Куплено {} {t} на {} по {} (вложено {})",
        buy.filled_qty, buy.request.venue.0, buy.avg_price, deal.invested
    ));
    let gross = sell.filled_qty * sell.avg_price;
    deal.note(format!(
        "Продано {} {t} на {} по {} — получено {gross} {}{}",
        sell.filled_qty,
        sell.request.venue.0,
        sell.avg_price,
        m.asset.ticker,
        usdc_credited
            .map(|c| format!(", зачислено на {} {c} {}", m.cex.0, m.cex_symbol()))
            .unwrap_or_default()
    ));
    deal.note(format!(
        "Конверсия {} → {} не состоялась: {}; наш лимит {}; стакан {}",
        m.cex_symbol(),
        m.quote,
        miss.why,
        miss.limit,
        book_text(core, m)
    ));
    miss.value = super::ledger_rate::to_ledger(core, &m.dex, miss.usdc)
        .await
        .ok();
    deal.plan[MARK] = serde_json::to_value(&miss).unwrap_or_default();
    miss.why
}

/// Лучшие уровни покупателей стакана конверсии (до 5) — «что было в стакане». Ошибок нет.
pub(super) fn book_text(core: &Core, m: &Market) -> String {
    let mk = crate::market_rd!(core.inner.market);
    let Some(b) = mk.book(&m.cex, m.cex_symbol()) else {
        return format!("{}/{} не получен", m.cex_symbol(), m.quote);
    };
    let best = mk.best(&m.cex, m.cex_symbol(), Side::Sell);
    let levels: Vec<String> = b
        .bids
        .iter()
        .take(5)
        .map(|l| format!("{}×{}", l.price, l.qty))
        .collect();
    format!(
        "{}/{} покупатели: {} (лучший {})",
        m.cex_symbol(),
        m.quote,
        levels.join(", "),
        best.map_or("—".into(), |p| p.to_string())
    )
}

/// Что делает: снять отметку (проход дошёл до конца без «не прошла», например после перезапуска). Ошибок нет.
pub(super) fn clear(deal: &mut Deal) {
    if let Some(plan) = deal.plan.as_object_mut() {
        plan.remove(MARK);
    }
}

/// Что делает: отметка сделки, если есть. Ошибок нет (не читается — None).
pub fn marked(deal: &Deal) -> Option<Miss> {
    deal.plan
        .get(MARK)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

/// Что делает: сделка с отметкой — остановка с причиной («Ручное управление», без повторов). Принимает: ядро, сделку.
/// Возвращает: true — остановлена (исполнитель круга заканчивает). Ошибок нет.
pub(super) async fn halt_if_marked(core: &Core, deal: &mut Deal) -> bool {
    let Some(m) = marked(deal) else {
        return false;
    };
    let stop = if m.why.contains(super::settlement_cash::FREE_MISS) {
        "автоматические попытки закончены"
    } else {
        "без повторов"
    };
    let why = format!(
        "конверсия {} → {} не завершена ({}) — {stop}; решает человек (Ручное управление, остановленная сделка)",
        m.symbol, m.quote, m.why
    );
    super::ledger::finish(core, deal, Step::Halted, &why).await;
    true
}
