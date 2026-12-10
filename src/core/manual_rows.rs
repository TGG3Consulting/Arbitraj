//! Файл: core/manual_rows.rs
//! Что делает: записи «Ручного управления» с кнопками для алертов застрявших монет и монет «Беру на себя»
//! (решение 156; продолжение manual_feed.rs — размер файла). Кнопки, команды и вопросы подтверждения — ровно как
//! на экране (ui/src/pages/Manual.svelte до решения 156), «Продано вручную» — с вводом выручки USDT.
//! Кто вызывает: core/manual_feed.rs.
//! От чего зависит: core/types/manual_feed.rs, core/types/control.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::notify::human::{self as hu, Msg};

use crate::core::types::{
    ManualAction as A, ManualButton, ManualHolding, ManualRecord, RecordKind, StuckAlert,
};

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
    }
}

/// «Продано вручную» — общая для всех видов записей (ввод выручки USDT, как prompt на экране).
/// Решение 236 (живой случай 20261108142947740PIT): вопрос «…Сделка закроется этой выручкой» читался как выручка всей
/// сделки — человек ввёл 44.88 (вся сделка), а ядро прибавляет ввод к выручке продаж бота (44.86): итог +44.78 вместо
/// −0.10. Теперь вопрос и подтверждение называют выручку бота, уже учтённую в сделке, и просят только свою.
/// Принимает: id сделки, тикер, количество у человека, выручку продаж бота в сделке (0 — бот не продавал), монету
/// площадки, где лежат монеты (аудит Base/Ethereum: выручка человека — в её монете, quote_unit::of).
pub fn sold(deal_id: &str, ticker: &str, qty: Decimal, bot: Decimal, unit: &str) -> ManualButton {
    let (input, confirm) = if bot > Decimal::ZERO {
        let b = hu::usd(bot);
        (
            format!(
                "Сколько {unit} вы сами получили за {qty} {ticker}? Бот уже продал часть монет сделки {deal_id} на {b} — они уже в итоге, их не вводите: только ваша выручка за эти {qty} {ticker}."
            ),
            format!(
                "Закрыть сделку {deal_id}: ваша выручка {{usdt}} {unit} за {qty} {ticker} плюс выручка бота {b} (уже в учёте)?"
            ),
        )
    } else {
        (
            format!(
                "Сколько {unit} вы получили за {qty} {ticker}? Сделка {deal_id} закроется этой выручкой."
            ),
            format!("Закрыть сделку {deal_id}: выручка {{usdt}} {unit}?"),
        )
    };
    ManualButton {
        code: "sold_man".into(),
        title: "Продано вручную".into(),
        action: A::SoldManually {
            deal_id: deal_id.into(),
            usdt: String::new(),
        },
        confirm,
        input: Some(input),
        disabled: None,
        quiet: true,
    }
}

/// Запись алерта: «Продать сейчас», «Продать и перегнать», «Беру на себя», «Продано вручную». bot — выручка продаж
/// бота в сделке алерта (решение 236, для вопроса «Продано вручную»; 0 — не продавал или сделки нет).
/// unit — монета площадки алерта (quote_unit::of), для вопроса «Продано вручную».
pub fn alert_record(a: &StuckAlert, bot: Decimal, unit: &str) -> ManualRecord {
    alert_record_sized(a, bot, unit, None)
}

/// Как alert_record; решение 514 (трейдеры, 08.12.2026): deal — (Deal::invested, Deal::provisional_usd) сделки алерта
/// (None — сделки нет в памяти, строк нет) — цифры «Вложено», «В итоге дня», «Прибыль/убыток сейчас» (problem_figures).
pub fn alert_record_sized(
    a: &StuckAlert,
    bot: Decimal,
    unit: &str,
    deal: Option<(Decimal, Option<Decimal>)>,
) -> ManualRecord {
    let (t, v, q) = (&a.asset.ticker, &a.venue.0, a.qty);
    let id = a.id.clone();
    // Решение 247, п. Е: подпись по знаку, пометка «по модели» и подсказка после отката minOut.
    let (loss_k, loss) = hu::sale_now_alert(a.loss_pct, a.error.as_deref());
    let hint = hu::min_out_hint(a.error.as_deref()).unwrap_or_default();
    let full = a.reason.clone().unwrap_or_default();
    let coins = format!("{} {t} на {}", hu::qty(q), hu::venue(v));
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::Alert, &a.id),
        kind: RecordKind::Alert,
        object_id: a.id.clone(),
        deal_id: a.deal_id.clone(),
        venue: v.clone(),
        text: sized(
            Msg::new(hu::STOP, "Застрявшая монета — нужно решение").kv("Монеты", &coins),
            deal,
            a.loss_pct,
        )
        .kv(loss_k, &loss)
        .reason(&full)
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
            [("check_auto", true), ("check_hand", false)]
                .into_iter()
                .map(|(code, auto)| {
                    let action = A::CheckWithdrawalBalance {
                        alert_id: id.clone(),
                        auto,
                    };
                    btn(
                        code,
                        action.title(),
                        action.clone(),
                        action.title().into(),
                        None,
                        false,
                    )
                })
                .collect()
        } else {
            vec![
                btn(
                    "sell_now",
                    "Продать сейчас",
                    A::SellNow {
                        alert_id: id.clone(),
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
                sold(&a.deal_id, t, q, bot, unit),
            ]
        },
    }
}

/// Запись «Беру на себя»: «Вернуть боту», «Продано вручную». bot — выручка продаж бота в сделке (решение 236).
/// unit — монета площадки, где монеты (quote_unit::of), для вопроса «Продано вручную».
pub fn holding_record(h: &ManualHolding, bot: Decimal, unit: &str) -> ManualRecord {
    let (t, v) = (&h.asset.ticker, &h.venue.0);
    ManualRecord {
        key: ManualRecord::key_of(RecordKind::Holding, &h.id),
        kind: RecordKind::Holding,
        object_id: h.id.clone(),
        deal_id: h.deal_id.clone(),
        venue: v.clone(),
        text: Msg::new(hu::INFO, "Монеты у вас («Беру на себя»)")
            .kv(
                "Монеты",
                format!("{} {t} на {}", hu::qty(h.qty), hu::venue(v)),
            )
            .reason(&h.reason)
            .kv("Взяты", when(h.taken_at))
            .id(&h.deal_id)
            .render(),
        reason: crate::notify::reason::short(&h.reason),
        reason_full: h.reason.clone(),
        holders: Vec::new(),
        buttons: vec![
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
            sold(&h.deal_id, t, h.qty, bot, unit),
        ],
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
