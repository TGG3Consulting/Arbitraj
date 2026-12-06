//! Файл: notify/queue_alert_text.rs
//! Что делает: решение 497 (spec-T-v9 §3.1–3.2, §3.2а) — чистые функции текста алерта застревания очереди кошелька
//! send.queue_alert: строка застревания по Stall (вид последней попытки, нехватка газа, ждущий вопрос), строка исхода по
//! Resolved (исходная, замещение, отмена с хвостом по виду операции, чужая, вручную), заголовки пачки. Поле, которого
//! нет в событии (None), выпадает из строки вместе со скобками — без заглушек.
//! Кто вызывает: notify/queue_alert.rs, тесты.
//! От чего зависит: core/types/send_stall.rs.
//! Настройки: нет (тикер газа площадки передаёт вызывающий).

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::send_stall::wei_to_gwei;
use crate::core::types::{AttemptKind, Resolved, ResolvedBy, Stall};

/// Длительность «Xм Yс»; от часа — «Xч Yм». Ошибок нет.
pub fn dur(s: u64) -> String {
    if s >= 3600 {
        format!("{}ч {}м", s / 3600, s % 3600 / 60)
    } else {
        format!("{}м {}с", s / 60, s % 60)
    }
}

/// Цена газа, gwei — 2 знака (как в send/). Ошибок нет.
pub fn gwei(d: Decimal) -> String {
    format!("{:.2}", d.round_dp(2))
}

/// wei → монета газа (/10^18), без хвостовых нулей. Ошибок нет: не помещается — «?».
fn coin(wei: U256) -> String {
    wei_to_gwei(wei).map_or_else(
        || "?".into(),
        |g| {
            (g / Decimal::from(1_000_000_000u64))
                .normalize()
                .to_string()
        },
    )
}

/// «замещение» / «отмену» — какую попытку подать нечем. Ошибок нет.
fn what(k: AttemptKind) -> &'static str {
    match k {
        AttemptKind::Replace => "замещение",
        _ => "отмену",
    }
}

/// Хвост строки застревания (§3.1). Принимает: застревание, тикер газа. Ошибок нет.
pub fn stall_tail(s: &Stall, ticker: &str) -> String {
    if let Some(a) = &s.ask {
        let price = wei_to_gwei(a.need_wei)
            .map_or_else(String::new, |g| format!("нужно {} gwei ", gwei(g)));
        return format!(
            "ждёт ответа на «Продать?»: {price}(≈{} USDT); отмены и предел ожидания не действуют, пока вы решаете",
            a.need_usdt.round_dp(2)
        );
    }
    if let Some(g) = &s.gas_short {
        return format!(
            "подать {} нечем — нет {ticker} (на кошельке {} {ticker}, нужно {} {ticker}; «Купить газ» — в чате «Неудачные»)",
            what(g.for_attempt),
            coin(g.have_wei),
            coin(g.need_wei)
        );
    }
    let p = gwei(s.gwei);
    match s.attempt {
        AttemptKind::Original => format!(
            "бот ждёт: подана только исходная по {p} gwei (nonce {})",
            s.nonce
        ),
        AttemptKind::Replace => {
            format!(
                "бот подаёт замещение по {p} gwei (nonce {}, попытка {})",
                s.nonce, s.attempt_no
            )
        }
        AttemptKind::Cancel => format!(
            "бот подаёт отмену по {p} gwei (nonce {}, попытка {})",
            s.nonce, s.attempt_no
        ),
    }
}

/// Строка застревания: «🔴 кошелёк <имя>: <op> не входит уже <время>, <хвост>». Принимает: имя, застревание, секунд
/// с начала, тикер. Ошибок нет.
pub fn stall_line(name: &str, s: &Stall, secs: u64, ticker: &str) -> String {
    format!(
        "🔴 кошелёк {name}: {} не входит уже {}, {}",
        s.op,
        dur(secs),
        stall_tail(s, ticker)
    )
}

/// Хвост «отмена вошла» по виду операции (§3.2а). Ошибок нет.
fn cancel_tail(op: &str) -> &'static str {
    if op.starts_with("продажа") {
        "; монета осталась на кошельке — режим застрявшей монеты"
    } else if op.starts_with("покупка") {
        "; покупка не исполнена, монеты нет — USDT на кошельке, сделка закрывается без покупки"
    } else if op.starts_with("вывод") || op.starts_with("перевод") {
        "; вывода нет, монета на кошельке"
    } else {
        "; операция не исполнена — проверьте карточку сделки"
    }
}

/// «(блок N)» — пусто без блока. Ошибок нет.
fn block(r: &Resolved) -> String {
    r.block.map_or_else(String::new, |b| format!(" (блок {b})"))
}

/// «по X gwei» — пусто без цены. Ошибок нет.
fn landed_price(r: &Resolved) -> String {
    r.landed_gwei
        .map_or_else(String::new, |g| format!(" по {} gwei", gwei(g)))
}

/// Строка исхода (§3.2). Принимает: имя кошелька, исход. Ошибок нет.
pub fn resolved_line(name: &str, r: &Resolved) -> String {
    let t = dur(r.after_s);
    let (op, p, b) = (&r.op, landed_price(r), block(r));
    match r.by {
        ResolvedBy::Original => {
            format!("🟢 кошелёк {name}: {op} — разрешилось за {t}, вошла исходная транзакция{p}{b}")
        }
        ResolvedBy::Replace => {
            let no = r.landed_no.map_or_else(String::new, |n| format!(" №{n}"));
            format!(
                "🟢 кошелёк {name}: {op} — разрешилось за {t}, вошло замещение{no}{p}{b}, подано попыток: {}",
                r.attempt_no
            )
        }
        ResolvedBy::Cancel => format!(
            "🟢 кошелёк {name}: {op} — разрешилось за {t}, вошла отмена{p}{b}{}",
            cancel_tail(op)
        ),
        ResolvedBy::Foreign => {
            let h = r.hash.map_or_else(String::new, |h| format!(" {h:#x}"));
            let bb = r.block.map_or_else(String::new, |n| format!(" (блок {n})"));
            format!(
                "🟢 кошелёк {name}: nonce {} занят транзакцией{h}, разобрать её не удалось{bb}, через {t}; {op} — \
                 проверьте кошелёк и карточку сделки",
                r.nonce
            )
        }
        ResolvedBy::Manual => {
            let who = r
                .by_who
                .as_ref()
                .map_or_else(String::new, |w| format!(" ({w})"));
            format!(
                "🟢 кошелёк {name}: очередь снята вручную{who} через {t}; судьба {op} — по карточке сделки"
            )
        }
    }
}

/// Короткая строка освободившегося в повторе: «🟢 кошелёк <имя>: <op> — разрешилось за <время>, <чем>». Ошибок нет.
pub fn released_short(name: &str, r: &Resolved) -> String {
    let how = match r.by {
        ResolvedBy::Original => "вошла исходная",
        ResolvedBy::Replace => "вошло замещение",
        ResolvedBy::Cancel => "вошла отмена",
        ResolvedBy::Foreign => "nonce занят чужой транзакцией",
        ResolvedBy::Manual => "снята вручную",
    };
    format!(
        "🟢 кошелёк {name}: {} — разрешилось за {}, {how}",
        r.op,
        dur(r.after_s)
    )
}

/// Заголовок красной пачки (N открытых). Ошибок нет.
pub fn red_head(n: usize) -> String {
    if n == 1 {
        "🔴 Очередь кошелька занята".into()
    } else {
        format!("🔴 Очереди кошельков заняты: {n}")
    }
}

/// Заголовок зелёного сообщения (N разрешившихся). Ошибок нет.
pub fn green_head(n: usize) -> String {
    if n == 1 {
        "🟢 Очередь кошелька свободна".into()
    } else {
        format!("🟢 Очереди кошельков свободны: {n}")
    }
}

#[cfg(test)]
#[path = "queue_alert_text_tests.rs"]
mod tests;
