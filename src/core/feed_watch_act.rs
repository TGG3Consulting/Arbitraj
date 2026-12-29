//! Файл: core/feed_watch_act.rs
//! Что делает: решения 202 и 213 — выполнение действий сторожа пар (feed_watch_action.rs): команда адаптеру
//! (resubscribe_pair, reconnect_conn, book_confirmed), журнал, Telegram. Журнал решения 202 — на каждое действие
//! (попытка — первая в круге), Telegram — «переподключить нельзя: идёт сделка» и «соединение не оживает, нужен
//! человек». Решение 213: подтверждение тихой пары — info, только при смене состояния пары; ошибка подтверждения —
//! warn с причиной, только при смене причины; тихие пары без подтверждения — info, по паре один раз.
//! Дополнение 10.11 (Тигран: согласовано): строки решений по паре — через частоту журнала сторожа (feed_watch_log.rs):
//! venue.feed_watch_log_ms не задана — как выше; задана — одна строка вида решения по паре не чаще раза в столько мс
//! (и повторы того же решения), действия учитываются в сводке.
//! t79 (Тигран 10.11: согласовано): «не менялась с переподписки» у бирж по содержимому — ответ REST ставится стаканом
//! пары (feed_rest_book.rs); итог (поставлен / причина, почему нет) — в той же строке журнала.
//! Кто вызывает: core/feed_watch.rs.
//! От чего зависит: feed_watch_action.rs, feed_watch_logic.rs (Cfg), feed_watch_log.rs (LogGate), feed_rest_book.rs,
//! engine.rs, gateway (contract), storage/journal.
//! Настройки: значения приходят в Cfg; venue.feed_watch_log_ms — в LogGate.every.

use crate::core::types::{Pair, VenueId};
use crate::gateway::contract::Venue;
use crate::storage::journal::Level;

use super::engine::Core;
use super::feed_watch_log::LogGate;
use super::feed_watch_logic::{Action, Cfg};

/// Журнал сторожа. Ошибок нет.
pub async fn log(core: &Core, venue: &VenueId, level: Level, msg: String) {
    core.inner
        .deps
        .log(level, "core.feed_watch", Some(&venue.0), msg, None)
        .await;
}

/// Выполняет действие: команда адаптеру, журнал, Telegram. Принимает: ещё частоту журнала сторожа площадки (lg).
/// Ошибок нет: сбой команды — в журнал. Action::Check сюда не приходит (его выполняет feed_watch.rs — запрос
/// book_version).
pub async fn act(
    core: &Core,
    venue: &VenueId,
    v: &dyn Venue,
    a: Action,
    c: &Cfg,
    lg: &mut LogGate,
) {
    let mult = c.book_stale_ms * c.dead_mult;
    let now = chrono::Utc::now().timestamp_millis();
    lg.count(&a);
    match a {
        Action::Resub {
            conn,
            pair,
            attempt,
            round,
        } => {
            let r = v.resubscribe_pair(&conn, &pair).await;
            if r.is_err() || lg.pair(&conn, &pair, "resub", attempt == 1, now) {
                let tail = r
                    .err()
                    .map(|e| format!(" — не отправлено: {}", e.message))
                    .unwrap_or_default();
                let m = format!(
                    "{conn}: пара {pair} молчит дольше {mult} мс при живом соединении — переподписка (круг {round}, \
                     попыток в круге {}){tail}",
                    c.attempts
                );
                log(core, venue, Level::Warn, m).await;
            }
        }
        Action::Recovered { conn, pair } => {
            if lg.pair(&conn, &pair, "recovered", true, now) {
                // Свежий стакан — кадр потока или снимок REST адаптера после переподписки (XT, дополнение 10.11).
                let m = format!(
                    "{conn}: пара {pair} ожила после переподписки — стакан пары снова свежий"
                );
                log(core, venue, Level::Info, m).await;
            }
        }
        Action::Reconnect { conn, dead, total } => {
            let r = v.reconnect_conn(&conn).await;
            let tail = r
                .err()
                .map(|e| format!(" — не выполнено: {}", e.message))
                .unwrap_or_default();
            let m = format!(
                "{conn}: мёртвых пар {dead} из {total} (больше {}%), идущих сделок по ним нет — переподключение только этого \
                 соединения{tail}",
                c.dead_pct
            );
            log(core, venue, Level::Warn, m).await;
        }
        Action::Blocked {
            conn,
            dead,
            total,
            deals,
        } => {
            let m = format!(
                "{conn}: мёртвых пар {dead} из {total} (больше {}%), но по парам соединения идут сделки {} — соединение не \
                 переподключаю, переподписка по парам продолжается",
                c.dead_pct,
                deals.join(", ")
            );
            log(core, venue, Level::Warn, m.clone()).await;
            core.inner
                .deps
                .notify("venue.feed_conn_blocked", Some(&venue.0), &m)
                .await;
        }
        Action::GiveUp {
            conn,
            dead,
            total,
            count,
        } => {
            let m = format!(
                "Соединение {conn} биржи {} не оживает: мёртвых пар {dead} из {total}, переподключений за час {count} \
                 (venue.conn_reconnect_max_per_hour) — больше не переподключаю, нужен человек",
                venue.0
            );
            log(core, venue, Level::Error, m.clone()).await;
            core.inner
                .deps
                .notify("venue.feed_conn_giveup", Some(&venue.0), &m)
                .await;
        }
        other => act_quiet(core, venue, v, other, mult, lg, now).await,
    }
}

/// Решение 213: действия по тихим парам. Строки — по частоте журнала сторожа (lg). Ошибок нет.
async fn act_quiet(
    core: &Core,
    venue: &VenueId,
    v: &dyn Venue,
    a: Action,
    mult: i64,
    lg: &mut LogGate,
    now: i64,
) {
    let (level, m) = match a {
        Action::Confirmed {
            conn,
            pair,
            until_ms,
            log,
        } => {
            v.book_confirmed(&pair, until_ms);
            // Решение 227: то же подтверждение — худшей цене ордера ядра (worst.rs: стакан не старше venue.book_stale_ms
            // или подтверждён), иначе ордер тихой пары отказывал бы при котировке, которая прошла.
            crate::market_wr!(core.inner.market).set_quiet(venue, &pair.ticker, pair.cash(), until_ms);
            if !lg.pair(&conn, &pair, "quiet", log, now) {
                return;
            }
            let m = format!(
                "{conn}: пара {pair} молчит дольше {mult} мс, но книга на бирже не менялась с последнего кадра \
                 (REST) — тихая, подтверждена: не переподписываю, стакан свежий до следующей проверки"
            );
            (Level::Info, m)
        }
        Action::Unchanged {
            conn,
            pair,
            book,
            log,
        } => {
            // Повторное ревью t163, Б1: книга на бирже новее последнего кадра — прежнее подтверждение снимается до
            // постановки стакана из ответа REST (его свежесть — своя, от получения ответа).
            unconfirm(core, venue, v, &pair);
            // t79 (Тигран 10.11: согласовано): ответ REST, по которому так решено, — стакан пары (только по
            // содержимому; свежесть — venue.book_stale_ms от получения ответа, feed_rest_book.rs).
            let put = match &book {
                Some(b) => Some(super::feed_rest_book::install(core, venue, v, &pair, b).await),
                None => None,
            };
            if !lg.pair(&conn, &pair, "unchanged", log, now) {
                return;
            }
            let head = format!(
                "{conn}: пара {pair} — книга на бирже менялась до переподписки и с тех пор не менялась: тихая, не \
                 мёртвая — кадр придёт при изменении книги, переподписка не поможет"
            );
            let m = match put {
                None => format!("{head}; стакана этой версии нет — пара не торгуется до кадра"),
                Some(Ok(())) => format!(
                    "{head}; ответ REST поставлен стаканом пары — свежий venue.book_stale_ms от получения ответа, \
                     дальше — кадр или подтверждение тихой пары по REST"
                ),
                Some(Err(why)) => format!(
                    "{head}; ответ REST стаканом пары не поставлен: {why} — пара не торгуется до кадра"
                ),
            };
            (Level::Info, m)
        }
        Action::Unconfirm { pair, .. } => {
            unconfirm(core, venue, v, &pair);
            return;
        }
        Action::Lost {
            conn,
            pair,
            why,
            log,
        } => {
            // Повторное ревью t163, Б1: книга новее — подтверждение снимается и до переподписки.
            unconfirm(core, venue, v, &pair);
            if !lg.pair(&conn, &pair, "lost", log, now) {
                return;
            }
            let m = format!("{conn}: пара {pair} — кадры потеряны ({why}) — переподписка пары");
            (Level::Info, m)
        }
        Action::CheckFailed {
            conn,
            pair,
            why,
            log,
        } => {
            if !lg.pair(&conn, &pair, "failed", log, now) {
                return;
            }
            let m = format!("{conn}: пара {pair} молчит, подтвердить по REST не удалось: {why}");
            (Level::Warn, m)
        }
        Action::QuietNoConfirm { conn, why, pairs } => (
            Level::Info,
            format!(
                "{conn}: пары молчат дольше {mult} мс при живом соединении ({}: {}) — {why}; вслепую не \
                 переподписываю",
                pairs.len(),
                pairs.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ")
            ),
        ),
        _ => return,
    };
    log(core, venue, level, m).await;
}

/// Повторное ревью t163, Б1 (решение 367): снять подтверждение тихой пары — у адаптера (котировка, book_unconfirmed) и
/// в состоянии рынка ядра (худшая цена ордера, set_quiet 0). Принимает: ядро, площадку, адаптер, пару.
/// Ошибок нет.
fn unconfirm(core: &Core, venue: &VenueId, v: &dyn Venue, on: &Pair) {
    v.book_unconfirmed(on);
    crate::market_wr!(core.inner.market).set_quiet(venue, &on.ticker, on.cash(), 0);
}
