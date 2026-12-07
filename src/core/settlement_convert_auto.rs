//! Файл: core/settlement_convert_auto.rs.
//! Что делает: решение Тиграна 07.12.2026 (решение 503) — автоконвертация USDC → USDT денежного круга. Там, где
//! конверсия раньше сразу уходила человеку («Ручное управление»: цена стакана хуже нашего лимита до ордера или IOC
//! исполнился не полностью — settlement_convert_miss.rs returned), бот сначала берёт свежую котировку продажи остатка
//! по стакану биржи круга на реальную сумму (settlement::sell_within) и считает потерю в пересчёте 1:1:
//! потеря % = (отдаём USDC − получаем USDT нетто) / отдаём USDC × 100. Потеря ≤ settle.convert_max_loss_pct — бот сам
//! продаёт остаток тем же существующим путём, что кнопка «Конвертировать по рынку» (settlement_cash::convert_market:
//! IOC с лимитом уровня стакана на объём, журнал шага и ID ордера до POST). Остаток после частичного исполнения — новая
//! попытка тем же правилом (свежая котировка, тот же допуск); попытка без исполнения, потеря выше допуска, нет
//! котировки или ошибка API — остаток уходит человеку, как раньше, с причиной и цифрами.
//! Ключ попытки — «<путь>a<номер>»: после перезапуска попытки с записанным ордером сверяются тем же ордером
//! (previous_order) без новой котировки, двойной конверсии нет; новая попытка начинается только после итога прежней.
//! Настройка не задана — None: поведение как до решения 503 (сразу человеку).
//! Кто вызывает: core/settlement_convert_miss.rs (returned).
//! От чего зависит: settlement.rs (sell_within), settlement_cash.rs (convert_market), settlement_effect.rs
//! (previous_order), settlement_accounts.rs (run_part), settlement_path.rs (get), dust.rs, deps.notify.
//! Настройки: settle.convert_max_loss_pct (необязательная; вся система или биржа круга — значение биржи сильнее).
//! Уведомления: settle.convert_auto (бот сконвертировал сам), settle.convert_refused (отказ по допуску — человеку).

use rust_decimal::Decimal;

use crate::settings::read::At;

use super::engine::Core;
use super::settlement_market::Market;
use super::settlement_path::Plan;
use super::types::Side;

/// Имя настройки допуска.
pub const SETTING: &str = "settle.convert_max_loss_pct";
/// Событие: бот сконвертировал сам.
pub const EVENT_AUTO: &str = "settle.convert_auto";
/// Событие: отказ по допуску — человеку.
pub const EVENT_REFUSED: &str = "settle.convert_refused";

/// Итог автоконвертации.
pub(super) struct Auto {
    /// USDT, полученные автоконвертацией (нетто).
    pub credited: Decimal,
    /// USDC, оставшиеся на бирже (0 — всё сконвертировано или пыль).
    pub held: Decimal,
    /// Хронология попыток и причина остановки (для текста «не прошла» и записи человеку).
    pub note: String,
}

/// Что делает: потеря конверсии в процентах в пересчёте 1:1. Принимает: отдаём, получаем. Возвращает: потерю %
/// (отрицательная — выигрыш). Ошибок нет (отдаём 0 — 0).
pub(super) fn loss_pct(give: Decimal, get: Decimal) -> Decimal {
    if give.is_zero() {
        return Decimal::ZERO;
    }
    (give - get) / give * Decimal::ONE_HUNDRED
}

/// Что делает: автоконвертация остатка. Принимает: ядро, рынок, поручение пути возврата, остаток USDC, наш лимит
/// (для пыли без исполнения). Возвращает: None — настройка не задана (как раньше); Some — итог (held > 0 и не пыль —
/// остаток уходит человеку с note). Ошибок нет: любой отказ — в note.
pub(super) async fn run(
    core: &Core,
    m: &Market,
    plan: &Plan,
    held: Decimal,
    limit: Decimal,
) -> Option<Auto> {
    let at = At {
        venue: Some(&m.cex.0),
        coin: None,
    };
    let pct = core.inner.deps.settings.decimal(SETTING, at).ok()?;
    let (s, q) = (m.cex_symbol().to_string(), m.quote.clone());
    let mut a = Auto {
        credited: Decimal::ZERO,
        held,
        note: String::new(),
    };
    let mut notes: Vec<String> = Vec::new();
    let mut n: u32 = 0;
    loop {
        n += 1;
        let key = format!("{}a{n}", plan.deal);
        let db = &core.inner.deps.db;
        let resumed = match super::settlement_effect::previous_order(db, m, &key, &m.cex, Side::Sell)
            .await
        {
            Ok(v) => v.is_some(),
            Err(e) => {
                notes.push(format!("автоконвертация {key}: журнал не читается — {}", e.message));
                break;
            }
        };
        if !resumed {
            // Новая попытка: свежая котировка на реальную сумму и допуск.
            let c = match super::settlement::sell_within(core, m, a.held).await {
                Ok(c) => c,
                Err(e) => {
                    notes.push(format!("автоконвертация: нет котировки продажи {} {s} — {e}", a.held));
                    break;
                }
            };
            let loss = loss_pct(c.net_asset, c.net_quote);
            let nums = format!(
                "отдаём {} {s}, получаем {} {q}, потеря {} % при допуске {pct} % ({SETTING})",
                c.net_asset,
                c.net_quote.round_dp(6),
                loss.round_dp(4)
            );
            if loss > pct {
                notes.push(format!("автоконвертация отказана по допуску: {nums}"));
                notify(core, m, EVENT_REFUSED, plan, &format!("Остаток {} {s} — человеку: {nums}", a.held)).await;
                break;
            }
            notes.push(format!("автоконвертация {key}: {nums}"));
        }
        let fill = match binding_run(core, m, plan, &key, a.held).await {
            Ok(f) => f,
            Err(e) => {
                notes.push(format!("автоконвертация {key} не состоялась — {e}"));
                break;
            }
        };
        a.credited += fill.credit;
        a.held = (a.held - fill.debit).max(Decimal::ZERO);
        notes.push(format!(
            "автоконвертация {key}, ордер {}: {} {s} → {} {q}; остаток {} {s}",
            fill.order_id, fill.debit, fill.credit, a.held
        ));
        if !resumed {
            let t = format!(
                "Сконвертировано ботом (ордер {}): {} {s} → {} {q}; остаток {} {s}",
                fill.order_id, fill.debit, fill.credit, a.held
            );
            notify(core, m, EVENT_AUTO, plan, &t).await;
        }
        let px = if fill.debit.is_zero() { limit } else { fill.credit / fill.debit };
        if a.held.is_zero() || super::dust::is_dust(core, &m.cex, &s, a.held, px) {
            break;
        }
        if fill.debit.is_zero() {
            notes.push(format!("автоконвертация {key}: исполнено 0 — дальше человек"));
            break;
        }
    }
    a.note = notes.join("; ");
    Some(a)
}

/// Конверсия по рынку в привязке исходного счёта сохранённого пути (как кнопка части возврата). Ошибки: нет пути
/// или привязки, ошибки convert_market.
async fn binding_run(
    core: &Core,
    m: &Market,
    plan: &Plan,
    key: &str,
    qty: Decimal,
) -> Result<super::settlement_cash::CashFill, String> {
    let saved = super::settlement_path::get(&core.inner.deps.db, plan)
        .await?
        .ok_or("нет сохранённого пути возврата")?;
    let binding = saved
        .accounts
        .ok_or("в пути возврата нет привязки исходного счёта и подписанта")?;
    let accounts = super::settlement_accounts::Accounts::read(core, m, &plan.wallet).await?;
    accounts
        .run_part(
            core,
            &binding,
            Box::pin(super::settlement_cash::convert_market(core, key, m, qty)),
        )
        .await
}

/// Уведомление Telegram (каталог notify, площадка — биржа круга). Ошибок нет.
async fn notify(core: &Core, m: &Market, code: &str, plan: &Plan, text: &str) {
    let t = format!("{text}\nСделка {}", plan.deal);
    core.inner.deps.notify(code, Some(&m.cex.0), &t).await;
}

#[cfg(test)]
mod tests {
    use super::loss_pct;
    use rust_decimal::Decimal;

    fn dec(v: i64, sc: u32) -> Decimal {
        Decimal::new(v, sc)
    }

    /// Пример Тиграна 07.12: 1 USDC → 0,99 USDT = 1 %.
    #[test]
    fn loss_one_percent() {
        assert_eq!(loss_pct(dec(1, 0), dec(99, 2)), dec(1, 0));
        assert!(loss_pct(dec(1, 0), dec(1001, 3)) < Decimal::ZERO);
        assert_eq!(loss_pct(Decimal::ZERO, Decimal::ZERO), Decimal::ZERO);
    }
}
