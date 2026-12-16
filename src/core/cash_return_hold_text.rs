//! Файл: core/cash_return_hold_text.rs
//! Что делает: решение 405 (t191, требование Тиграна 18.11: тексты — чётко и конкретно) — тексты резерва USDT
//! возвратов (cash_return_hold.rs): отказ покупки (limits.rs zero_text — что хотели купить, сколько на счёте, сколько и чьё в
//! резерве, что делать), хвост причины у ручного перевода USDT (cash_transfer_plan.rs) и чужого перегона
//! (cash_return_attempt.rs, cash_relay_retry.rs). Суммы — как в Telegram (notify/human.rs usd).
//! Кто вызывает: cash_return_hold.rs (suffix — реэкспорт), limits.rs (zero_text).
//! От чего зависит: cash_return_hold.rs (Held), notify/human.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::notify::human as hu;

use super::cash_return_hold::Held;

/// Что делает: хвост причины: что в резерве, за кем и сколько — та же сумма, что вычтена (М7: из того же Held).
/// Принимает: резерв, котируемую монету площадки резерва (аудит Base/Ethereum: суммы резерва — в ней, на base_dex —
/// USDC). Возвращает: пусто — резерва нет. Ошибок нет.
pub fn suffix(h: &Held, quote: &str) -> String {
    if h.amount <= Decimal::ZERO {
        return String::new();
    }
    let who: Vec<String> = h
        .lines
        .iter()
        .map(|(d, w, a)| format!("сделка {d} ({w}) — {}", hu::amount(*a, quote)))
        .collect();
    format!(
        " — ещё {} в резерве возвратов {quote}: {}; эти {quote} ждут возврата, бот их не трогает (решение 405)",
        hu::amount(h.amount, quote),
        who.join("; ")
    )
}

/// Что делает: отказ покупки — свободного после резерва нет. Начало — none_free (окно ставит метку «баланс»).
/// Принимает: начало («на X свободно 0 USDT»), резерв (с прочитанным свободным и площадкой), бюджет покупки (None —
/// предпроверка, бюджета ещё нет), котируемую монету площадки (суммы — в ней). Ошибок нет.
pub fn zero(head: &str, h: &Held, budget: Option<Decimal>, quote: &str) -> String {
    if h.amount <= Decimal::ZERO {
        return head.to_string();
    }
    let want = budget
        .map(|b| format!(", хотели купить на {}", hu::amount(b, quote)))
        .unwrap_or_default();
    let seen = match (h.free, &h.place) {
        (Some(f), Some(p)) => format!("; на {p} сейчас {}", hu::amount(f, quote)),
        (Some(f), None) => format!("; на счёте сейчас {}", hu::amount(f, quote)),
        _ => String::new(),
    };
    format!(
        "{head} для покупки{want}{seen}{}. Покупку не делаем. Что сделать: дождитесь этих возвратов или разберите \
         «не вернулись» на экране «Ручное управление» → «Резерв USDT возвратов»",
        suffix(h, quote)
    )
}
