//! Файл: venues/bsc_dex/check/quoter_pause_text.rs
//! Что делает: тексты смены паузы стороны по сверке с квотером (решение 261, часть 2): алерт «ПАУЗА» и «Пауза снята»
//! (вынесено чистым переносом из check/quoter_pause.rs — решение 581, Б5); решение 581 (Б) — «снята (в нашу
//! сторону)», заметка стороны «в нашу сторону +X %» (экран «Монеты» → «Глубина»), запись журнала dex.quoter_favour;
//! решение 581 (Г2) — данные записей dex.quoter_pause / dex.quoter_favour (source, pool, token_in, block, local,
//! remote, pct, limit, usd, over_ours).
//! Кто вызывает: check/quoter_pause.rs (apply, alert); тесты (tests/bsc_dex_quoter_261.rs, tests/qpause_581.rs).
//! От чего зависит: check/quoter_verdict.rs (Verdict), check/quoter_favour.rs (over_ours, FAVOUR), pools/depth_book.rs
//! (label), num.rs.
//! Настройки: нет.

use alloy_primitives::U256;
use serde_json::{Value, json};

use crate::core::types::Side;

use super::super::num;
use super::super::pools::depth_book::label;
use super::super::pools::registry::Entry;
use super::quoter_compare::Nums;
use super::quoter_favour::{FAVOUR, over_ours};
use super::quoter_pause::{Change, side_name};
use super::quoter_verdict::Verdict;

/// Текст алерта (чистая, тестируется). Принимает: запись, сторону, вердикт, смену, знаки токена выхода (None — не
/// известны: только минимальные единицы), тикер расчётной монеты площадки (venue.quote_asset; аудит settle-node п. 7 —
/// раньше в тексте всегда «USDT»). Возвращает: текст. Ошибок нет.
pub fn text(
    e: &Entry,
    side: Side,
    v: &Verdict,
    c: Change,
    out_dec: Option<u8>,
    quote: &str,
) -> String {
    let pool = format!(
        "Пул: {}\nDEX: {}\nМонета: {}\nСторона: {}",
        label(&e.pool.reference),
        e.family.title,
        e.ticker,
        side_name(side)
    );
    match (c, v) {
        (
            Change::Paused,
            Verdict::Pause {
                why,
                block,
                usd,
                nums,
            },
        ) => {
            let mut t = format!(
                "🚨🚨🚨 ПАУЗА ПУЛА!!! Расчёт пула разошёлся с квотером НА ОДНОМ БЛОКЕ!!!\n{pool}\nСумма сверки: {} {quote}",
                usd.round_dp(2)
            );
            if let Some(n) = nums {
                t.push_str(&format!(
                    "\nНаш расчёт: {}\nКвотер: {}\nРасхождение: {}% (допуск dex.quoter_max_diff_pct {}%)",
                    amount(n.local, out_dec),
                    amount(n.remote, out_dec),
                    n.pct.round_dp(4),
                    n.limit
                ));
            }
            t.push_str(&format!(
                "\nБлок: {block}\nПричина: {why}\nЧто делает бот: сторона пула исключена из котировок и сделок; пауза \
                 снимется сама, когда следующая сверка на одном блоке пройдёт."
            ));
            t
        }
        (Change::Resumed, Verdict::Favour { block, nums, .. }) => format!(
            "Пауза снята ({FAVOUR}, решение 581): квотер выше нашего расчёта на {}% — не больше потолка \
             dex.quoter_favour_max_pct, знак подтверждён второй суммой.\n{pool}\nНаш расчёт: {}\nКвотер: {}\nБлок: \
             {block}\nСторона снова в котировках и сделках.",
            over(nums),
            amount(nums.local, out_dec),
            amount(nums.remote, out_dec)
        ),
        (_, Verdict::Favour { .. }) => format!("{pool}\n{}", note(v).unwrap_or_default()),
        (_, Verdict::Ok { block }) => format!(
            "Пауза снята: сверка с квотером на одном блоке прошла.\n{pool}\nБлок: {block}\nСторона снова в котировках и \
             сделках."
        ),
        (_, v) => format!("{pool}\n{v:?}"),
    }
}

/// Сумма в минимальных единицах и, если знаки известны, в токенах. Ошибок нет.
fn amount(v: U256, dec: Option<u8>) -> String {
    match dec.and_then(|d| num::to_decimal(v, d)) {
        Some(x) => format!("{x} ({v} мин. ед.)"),
        None => format!("{v} мин. ед."),
    }
}

/// «+X» — на сколько % квотер выше нашего (решение 581, от НАШЕГО расчёта); не считается — «?». Ошибок нет.
fn over(n: &Nums) -> String {
    over_ours(n.local, n.remote).map_or("?".into(), |o| format!("+{}", o.round_dp(4)))
}

/// Заметка стороны «в нашу сторону» (решение 581). None — вердикт не Favour. Ошибок нет.
pub fn note(v: &Verdict) -> Option<String> {
    let Verdict::Favour {
        block,
        nums,
        second,
        ..
    } = v
    else {
        return None;
    };
    Some(format!(
        "{FAVOUR} {}% от нашего расчёта (решение 581): наш {}, квотер {}, вторая сумма (вход {second}) подтвердила \
         знак, блок {block}",
        over(nums),
        nums.local,
        nums.remote
    ))
}

/// Токен входа стороны: покупка — встречный токен пула, продажа — монета. Ошибок нет.
pub fn token_in(e: &Entry, side: Side) -> alloy_primitives::Address {
    if side == Side::Buy { e.usdt } else { e.coin }
}

/// Данные записи журнала смены (решение 581, Г2). Принимает: источник (market | universe), запись, сторону, вердикт.
/// Ошибок нет.
pub fn data(source: &str, e: &Entry, side: Side, v: &Verdict) -> Value {
    let mut d = json!({"source": source, "pool": e.pool.reference, "token_in": token_in(e, side)});
    let (block, usd, nums) = match v {
        Verdict::Pause { block, usd, nums, .. } => (Some(*block), Some(*usd), nums.as_ref()),
        Verdict::Favour { block, usd, nums, .. } => (Some(*block), Some(*usd), Some(nums)),
        Verdict::Ok { block } => (Some(*block), None, None),
        _ => (None, None, None),
    };
    d["block"] = json!(block);
    d["usd"] = json!(usd.map(|u| u.to_string()));
    if let Some(n) = nums {
        d["local"] = json!(n.local.to_string());
        d["remote"] = json!(n.remote.to_string());
        d["pct"] = json!(n.pct.to_string());
        d["limit"] = json!(n.limit.to_string());
        d["over_ours"] = json!(over_ours(n.local, n.remote).map(|o| o.to_string()));
    }
    d
}
