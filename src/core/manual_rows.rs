//! Файл: core/manual_rows.rs
//! Что делает: записи «Ручного управления» с кнопками для алертов застрявших монет и монет «Беру на себя»
//! (решение 156; продолжение manual_feed.rs — размер файла). Кнопки, команды и вопросы подтверждения — ровно как
//! на экране (решение 156); «Продано вручную» — manual_own/sold_text.rs (587). Кто вызывает: core/manual_feed.rs.
//! От чего зависит: core/types/manual_feed.rs, core/types/control.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::notify::human::{self as hu, Msg};

use crate::core::types::{
    ManualAction as A, ManualButton, ManualHolding, ManualRecord, RecordKind, StuckAlert,
};

use super::manual_own::sold_text::Ask;

/// Время для текста записи.
pub fn when(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

/// Кнопка без ввода. Принимает: код, надпись, команду, вопрос, недоступность, второстепенная ли.
pub fn btn(
    code: &str,
    title: &str,
    action: A,
    confirm: String,
    disabled: Option<String>,
    quiet: bool,
) -> ManualButton {
    ManualButton {
        code: code.into(),
        title: title.into(),
        action,
        confirm,
        input: None,
        disabled,
        quiet,
        second: None,
    }
}

/// Запись алерта: «Продать сейчас», «Продать и перегнать», «Беру на себя», «Продано вручную». bot — выручка продаж
/// бота в сделке алерта (решение 236, для вопроса «Продано вручную»; 0 — не продавал или сделки нет).
/// unit — монета площадки алерта (quote_unit::of), для вопроса «Продано вручную».
pub fn alert_record(a: &StuckAlert, bot: Decimal, unit: &str) -> ManualRecord {
    let ask = Ask::plain(&a.deal_id, &a.asset.ticker, a.qty, &a.venue, bot, unit);
    alert_record_sized(a, &ask, None)
}

/// Как alert_record; ask — вопрос «Продано вручную» по сделке алерта (решение 587); решение 514 (трейдеры, 08.12.2026): deal — (Deal::invested, Deal::provisional_usd) сделки алерта
/// (None — сделки нет в памяти, строк нет) — цифры «Вложено», «В итоге дня», «Прибыль/убыток сейчас» (problem_figures).
pub fn alert_record_sized(
    a: &StuckAlert,
    ask: &Ask,
    deal: Option<(Decimal, Option<Decimal>)>,
) -> ManualRecord {
    let (t, v, q) = (&a.asset.ticker, &a.venue.0, a.qty);
    let id = a.id.clone();
    // Решение 247, п. Е: подпись по знаку, пометка «по модели» и подсказка после отката minOut.
    let (loss_k, loss) = hu::sale_now_record(a.loss_pct, a.loss_usdt, a.error.as_deref());
    let hint = hu::min_out_hint(a.error.as_deref()).unwrap_or_default();
    let full = a.reason.clone().unwrap_or_default();
    let coins = format!("{} {t} на {}", hu::qty(q), hu::venue(v));
    let msg = sized(
        Msg::new(hu::STOP, "Застрявшая монета — нужно решение").kv("Монеты", &coins),
        deal,
        a.loss_pct,
    )
    .kv(loss_k, &loss);
    // Решение 695: числа сверки — строкой: «причина» режется до 160 знаков, и сделки, которых ждём, пропали бы.
    let msg = if a.balance_recovery.is_some() { msg.line(full.as_str()) } else { msg.reason(&full) };
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::Alert, &a.id),
        kind: RecordKind::Alert,
        object_id: a.id.clone(),
        deal_id: a.deal_id.clone(),
        venue: v.clone(),
        text: msg
        .bot(hint)
        // Решение 177: тот же отказ по этой записи — счётчик попыток вместо нового алерта (manual_repeat.rs).
        .line(if a.attempts > 1 {
            format!("Попыток с этим отказом: {}", a.attempts)
        } else {
            String::new()
        })
        .kv("Когда", when(a.at))
        .id(&a.deal_id)
        .render(),
        reason: crate::notify::reason::short(&full),
        reason_full: full.clone(),
        holders: a.holders.clone(),
        buttons: if a.balance_recovery.is_some() {
            // Решение 695: сверить снова (бот продолжит сам) и «Продано вручную»; прочие кнопки — после сверки.
            let action = A::CheckWithdrawalBalance { alert_id: id };
            let title = action.title();
            [vec![btn("check_auto", title, action, title.into(), None, false)], ask.buttons()].concat()
        } else {
            [vec![
                btn(
                    "sell_now",
                    "Продать сейчас",
                    A::SellNow {
                        alert_id: id.clone(),
                        net: None,
                    },
                    format!("Продать {q} {t} на {v} по рынку сейчас? Порог убытка не проверяется."),
                    None,
                    false,
                ),
                btn(
                    "sell_ret",
                    "Продать и перегнать",
                    A::SellNowReturn {
                        alert_id: id.clone(),
                        net: None,
                    },
                    format!(
                        "Найти площадку, где {t} даст больше всего USDT после всех затрат перевода (или продать здесь, на {v}), перегнать туда {q} {t}, продать по рынку и вернуть выручку на площадку покупки? Порог убытка не проверяется."
                    ),
                    None,
                    false,
                ),
                btn(
                    "take_over",
                    "Беру на себя",
                    A::TakeOver { alert_id: id },
                    format!("Забрать {q} {t} на себя? Бот спишет их из учёта."),
                    None,
                    true,
                ),
            ], ask.buttons()].concat()
        },
    }
}

/// Запись «Беру на себя»: «Вернуть боту», «Продано вручную». bot — выручка продаж бота в сделке (решение 236).
/// unit — монета площадки, где монеты (quote_unit::of), для вопроса «Продано вручную».
pub fn holding_record(h: &ManualHolding, bot: Decimal, unit: &str) -> ManualRecord {
    let ask = Ask::plain(&h.deal_id, &h.asset.ticker, h.qty, &h.venue, bot, unit);
    holding_record_ask(h, &ask)
}

/// Как holding_record; решение 587 — вопрос «Продано вручную» по сделке учёта (manual_own/sold_text.rs). Ошибок нет.
pub fn holding_record_ask(h: &ManualHolding, ask: &Ask) -> ManualRecord {
    let (t, v) = (&h.asset.ticker, &h.venue.0);
    let mut text = Msg::new(hu::INFO, "Монеты у вас («Беру на себя»)")
        .kv("Монеты", format!("{} {t} на {}", hu::qty(h.qty), hu::venue(v)))
        .reason(&h.reason)
        .kv("Взяты", when(h.taken_at));
    // Решение 770: часть выручки ждёт K, а он сам не придёт (proceeds_wait.rs advice).
    if let Some(a) = &ask.advice {
        text = text.kv("K сам не придёт", a);
    }
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::Holding, &h.id),
        kind: RecordKind::Holding,
        object_id: h.id.clone(),
        deal_id: h.deal_id.clone(),
        venue: v.clone(),
        text: text.id(&h.deal_id).render(),
        reason: crate::notify::reason::short(&h.reason),
        reason_full: h.reason.clone(),
        holders: Vec::new(),
        buttons: [vec![
            btn(
                "return_bot",
                "Вернуть боту",
                A::ReturnToBot {
                    holding_id: h.id.clone(),
                },
                format!("Вернуть {t} боту? Учёт — по реальному балансу {v}."),
                None,
                false,
            ),
        ], ask.buttons()].concat(),
    }
}

/// Решение 514 (Тигран 08.12.2026, трейдеры): цифры каждой проблемной карточки — как у «Сделка остановлена»:
/// «Вложено» (Deal::invested), «В итоге дня» (Deal::provisional_usd; нет — «—») и «Прибыль/убыток сейчас» (итог при
/// продаже остатка по котировке; нет котировки — «не известна (нет котировки)»). Принимает: сообщение, вложено,
/// предварительный итог дня, прибыль/убыток сейчас в USDT. Возвращает: сообщение. Ошибок нет.
pub fn problem_figures(
    m: Msg,
    invested: Decimal,
    day: Option<Decimal>,
    pnl: Option<Decimal>,
) -> Msg {
    m.kv("Вложено", hu::usd(invested))
        .kv(
            "В итоге дня",
            day.map(hu::signed_usd).unwrap_or_else(|| "—".into()),
        )
        .kv(
            "Прибыль/убыток сейчас",
            pnl.map(hu::signed_usd)
                .unwrap_or_else(|| "не известна (нет котировки)".into()),
        )
}

/// Решение 514: цифры карточки застрявшей монеты. deal — (вложено, итог дня) сделки алерта; None — сделки нет,
/// сообщение без изменений. Прибыль/убыток сейчас = −убыток% × вложено / 100 (= Deal::result_if, обратная
/// Deal::loss_pct_if). Ошибок нет.
fn sized(m: Msg, deal: Option<(Decimal, Option<Decimal>)>, loss_pct: Option<Decimal>) -> Msg {
    let Some((i, day)) = deal else { return m };
    let pnl = loss_pct
        .filter(|_| !i.is_zero())
        .map(|l| -l * i / Decimal::ONE_HUNDRED);
    problem_figures(m, i, day, pnl)
}
