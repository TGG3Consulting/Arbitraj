//! Файл: venues/bsc_dex/check/quoter_pause.rs
//! Что делает: решение 261, часть 2 — пауза стороны пула по сверке с квотером на одном блоке:
//! - итог стороны по вердикту (apply, чистая): прошла — итог Ok, пауза снята; расхождение на одном блоке — итог с
//!   причиной (сторона исключена из котировок и сделок, quote/select.rs), пауза поставлена; иная причина — итог с
//!   причиной, отметка паузы не трогается (снимает её только прошедшая сверка); «не сверено (блок)» — итог и пауза
//!   прежние, причина — в заметке стороны (экран «Монеты»);
//! - алерт в Telegram ровно на смену паузы (ушла на паузу / пауза снята) — по одному сообщению на событие, без повторов
//!   каждые dex.quoter_check_s: события pool.quoter_paused / pool.quoter_resumed (notify/catalog.rs; включаются и
//!   выключаются на экране «Уведомления»), и запись в журнал (dex.quoter_pause).
//!
//! Решение 581: Б — итог Favour «в нашу сторону» (сторона прошла с заметкой; из паузы — «снята», иначе при входе —
//! Info dex.quoter_favour); Г2 — данные записей (source и цифры, quoter_pause_text.rs data); Г3 — отметка K
//! (check/quoter_known.rs mark): пауза — после сообщения, снятие — до него. Тексты — check/quoter_pause_text.rs.
//! Кто вызывает: check/quoter_one.rs.
//! От чего зависит: check/quoter_sides.rs, check/quoter_verify.rs (Verdict), check/quoter_pause_text.rs,
//! check/quoter_known.rs, check/quoter_memory_note.rs (source), pools/listen.rs (Pools: канал событий ядру), tokens.rs.
//! Настройки: нет (вкл/выкл событий — notify.event.enabled с областью события).

use alloy_primitives::Address;

use crate::core::types::Side;
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
use super::quoter_memory_note::source;
use super::quoter_pause_text::{data, note};
use super::quoter_sides::QuoterSides;
use super::quoter_verify::Verdict;
/// Текст алерта — check/quoter_pause_text.rs (решение 581, Б5; прежний путь импорта сохранён).
pub use super::quoter_pause_text::text;

/// Событие уведомлений: сторона пула ушла на паузу.
pub const CODE_PAUSED: &str = "pool.quoter_paused";
/// Событие уведомлений: пауза стороны пула снята.
pub const CODE_RESUMED: &str = "pool.quoter_resumed";

/// Смена паузы стороны.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Paused,
    Resumed,
    /// Решение 581 (Б): сторона вошла в «в нашу сторону» не из паузы — только запись журнала dex.quoter_favour.
    Favour,
}

/// Итог стороны по вердикту (см. шапку). Принимает: сверку сторон, сторону, вердикт. Возвращает: смену паузы (None —
/// не менялась). Ошибок нет.
pub fn apply(q: &mut QuoterSides, side: Side, v: &Verdict) -> Option<Change> {
    let was = q.paused(side);
    match v {
        Verdict::Ok { .. } => {
            q.set_favour(side, false);
            q.set(side, Some(Ok(())));
            q.set_wait(side, None);
            q.set_note(side, None);
            q.set_paused(side, false);
            was.then_some(Change::Resumed)
        }
        Verdict::Pause { why, .. } => {
            q.set_favour(side, false);
            q.set(side, Some(Err(why.clone())));
            q.set_wait(side, None);
            q.set_note(side, None);
            q.set_paused(side, true);
            (!was).then_some(Change::Paused)
        }
        // Решение 581 (Б): «в нашу сторону» — сторона прошла с заметкой; из паузы — снятие, иначе вход в F — журнал.
        Verdict::Favour { .. } => {
            let entered = !q.favour(side);
            q.set_favour(side, true);
            q.set(side, Some(Ok(())));
            q.set_wait(side, None);
            q.set_note(side, note(v));
            q.set_paused(side, false);
            if was {
                Some(Change::Resumed)
            } else {
                entered.then_some(Change::Favour)
            }
        }
        Verdict::Fail((why, name)) => {
            q.set_favour(side, false);
            q.set(side, Some(Err(why.clone())));
            q.set_wait(side, name.clone());
            q.set_note(side, None);
            None
        }
        Verdict::NoBlock(why) => {
            q.set_note(side, Some(why.clone()));
            None
        }
    }
}

/// Сторона по-русски. Ошибок нет.
pub fn side_name(s: Side) -> &'static str {
    if s == Side::Buy {
        "покупка"
    } else {
        "продажа"
    }
}

/// Токен выхода стороны: покупка — монета, продажа — встречный токен пула. Ошибок нет.
fn out_token(e: &Entry, side: Side) -> Address {
    if side == Side::Buy { e.coin } else { e.usdt }
}

/// Алерт и запись в журнал о смене паузы (одно сообщение на событие). Ошибок нет: канал ядра закрыт — молча.
pub async fn alert(p: &Pools, e: &Entry, side: Side, v: &Verdict, c: Change) {
    let dec = p.tokens.decimals_known(out_token(e, side));
    let quote = p
        .ctx
        .text("venue.quote_asset")
        .unwrap_or_else(|_| "(venue.quote_asset не задана)".into());
    let msg = text(e, side, v, c, dec, &quote);
    let data = data(source(&p.ctx), e, side, v);
    let (level, code) = match c {
        Change::Paused => (Level::Error, CODE_PAUSED),
        Change::Resumed => (Level::Info, CODE_RESUMED),
        // Решение 581 (Б): вход в «в нашу сторону» — только журнал, без Telegram и без отметки K.
        Change::Favour => {
            p.ctx.log(Level::Info, "dex.quoter_favour", msg, Some(data)).await;
            return;
        }
    };
    // Решение 581 (Г3, И6): снятие — сначала отметка K, потом сообщение; пауза — сначала сообщение, потом K.
    if c == Change::Resumed {
        super::quoter_known::mark(p, e, side, false).await;
    }
    p.ctx
        .log(level, "dex.quoter_pause", msg.clone(), Some(data))
        .await;
    let ev = MarketEvent::Notice {
        venue: p.ctx.venue(),
        code: code.to_string(),
        text: msg,
    };
    let _ = p.out.send(ev).await;
    if c == Change::Paused {
        super::quoter_known::mark(p, e, side, true).await;
    }
}
