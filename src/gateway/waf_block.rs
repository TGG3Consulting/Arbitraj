//! Файл: gateway/waf_block.rs
//! Что делает: решение 513 (Тигран 08.12.2026: «железобетон», бот не должен долбить биржу; живой случай MEXC 08.12 —
//! через 7 мин после запуска HTTP 403 «WAF MEXC отклонил запрос», 10 599 записей за 10 мин) — общая пауза адаптера
//! биржи после ответа WAF (HTTP 403 у бирж, где документация прямо называет 403 ответом WAF: MEXC, Binance). Было
//! (факт кода): 403 разбирался в InsufficientPermissions, а следующий запрос уходил сразу — пауза была только на 418/429.
//! Стало: после 403 ни один запрос REST этой биржи не уходит venue.rate_limit_pause_ms [биржа] (Retry-After у 403 в
//! документации нет); журнал Error «venue.waf» и событие уведомлений venue.waf_blocked — одно на эпизод; первый ответ
//! не 403 после блока — эпизод закрыт: журнал Info «venue.waf» и событие venue.waf_cleared. Не задана настройка —
//! паузы нет (сказано в журнале и в тексте ошибки), событие и журнал — как обычно.
//! Состояние — по площадке (один адаптер биржи на процесс); канал событий ядра адаптер отдаёт при подписке на рынок.
//! Кто вызывает: venues/mexc/rest.rs и venues/binance/rest.rs (after_reply — каждый ответ; left_ms / gate_text — перед
//! запросом через reply.rs gate и pause_left_ms), mod.rs этих адаптеров (set_out — в subscribe_market).
//! От чего зависит: gateway/core_out_must.rs (событие ядру без молчаливой потери), gateway/events.rs, settings,
//! storage/journal.rs.
//! Настройки: venue.rate_limit_pause_ms [биржа] (необязательна).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::json;
use tokio::sync::mpsc;

use crate::core::types::VenueId;
use crate::gateway::core_out_must::{Fed, MustOut};
use crate::gateway::events::MarketEvent;
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::storage::journal::{Journal, Level};

/// Настройка длительности паузы (та же, что после «слишком часто», — по смыслу: «запросы к площадке не отправляются».
pub const PAUSE: &str = "venue.rate_limit_pause_ms";
/// Событие уведомлений: блок WAF (notify/catalog.rs, группа «Площадки»).
pub const BLOCKED: &str = "venue.waf_blocked";
/// Событие уведомлений: блок WAF снят (первый ответ не 403).
pub const CLEARED: &str = "venue.waf_cleared";
/// Вид записи журнала.
pub const KIND: &str = "venue.waf";

/// Состояние площадки.
#[derive(Default)]
struct Entry {
    /// До какого момента (unix мс) запросы не отправляются; 0 — паузы нет.
    until_ms: i64,
    /// Идёт эпизод блока (был 403, ответа не 403 ещё не было).
    blocked: bool,
    /// Сколько ответов 403 в эпизоде.
    hits: u64,
    /// Канал событий ядра (из подписки на рынок).
    out: Option<mpsc::Sender<MarketEvent>>,
}

static STATE: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Default::default);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Запоминает канал событий ядра площадки. Принимает: id площадки, канал. Ошибок нет.
pub fn set_out(venue: &str, out: mpsc::Sender<MarketEvent>) {
    let mut m = STATE.lock().unwrap_or_else(|p| p.into_inner());
    m.entry(venue.to_string()).or_default().out = Some(out);
}

/// Остаток паузы после WAF, мс (≤ 0 — паузы нет). Принимает: id площадки. Ошибок нет.
pub fn left_ms(venue: &str) -> i64 {
    let m = STATE.lock().unwrap_or_else(|p| p.into_inner());
    m.get(venue).map(|e| e.until_ms).unwrap_or(0) - now_ms()
}

/// Текст отказа, пока идёт пауза после WAF; None — паузы нет. Принимает: id площадки, имя биржи для текста.
/// Ошибок нет.
pub fn gate_text(venue: &str, name: &str) -> Option<String> {
    let left = left_ms(venue);
    (left > 0).then(|| {
        format!("{name}: пауза после HTTP 403 (WAF) — ещё {left} мс запросы не отправляются ({PAUSE})")
    })
}

/// Что делает: ответ получен. 403 — пауза venue.rate_limit_pause_ms, журнал Error и событие venue.waf_blocked (одно на
/// эпизод); иной статус при идущем эпизоде — журнал Info и событие venue.waf_cleared.
/// Принимает: id площадки, имя для текста, путь, HTTP-статус, настройки, журнал.
/// Возвращает: пояснение для текста ошибки (Some — только на 403). Ошибок нет.
pub async fn after_reply(
    venue: &str,
    name: &str,
    path: &str,
    status: u16,
    settings: &Store,
    journal: &Journal,
) -> Option<String> {
    if status != 403 {
        let cleared = {
            let mut m = STATE.lock().unwrap_or_else(|p| p.into_inner());
            match m.get_mut(venue) {
                Some(e) if e.blocked => {
                    e.blocked = false;
                    let hits = std::mem::take(&mut e.hits);
                    Some((hits, e.out.clone()))
                }
                _ => None,
            }
        };
        if let Some((hits, out)) = cleared {
            let text = format!(
                "{name}: блок WAF снят — {path} ответил HTTP {status}; ответов 403 в эпизоде: {hits}"
            );
            let tail = notice(venue, CLEARED, &text, out, settings, journal);
            let data = json!({ "path": path, "status": status, "hits": hits });
            let _ = journal
                .write(Level::Info, KIND, Some(venue), format!("{text}{tail}"), Some(data))
                .await;
        }
        return None;
    }
    let ms = settings
        .integer(PAUSE, At { venue: Some(venue), coin: None })
        .ok();
    let (first, out, hits) = {
        let mut m = STATE.lock().unwrap_or_else(|p| p.into_inner());
        let e = m.entry(venue.to_string()).or_default();
        if let Some(ms) = ms {
            let until = now_ms().saturating_add(i64::try_from(ms).unwrap_or(i64::MAX));
            e.until_ms = e.until_ms.max(until);
        }
        e.hits += 1;
        let first = !e.blocked;
        e.blocked = true;
        (first, e.out.clone(), e.hits)
    };
    let note = match ms {
        Some(ms) => format!("пауза всех запросов {ms} мс ({PAUSE})"),
        None => format!("{PAUSE} [{venue}] не задана — паузы нет, задайте её"),
    };
    if first {
        let text = format!("{name}: HTTP 403 — WAF биржи отклонил запрос {path}; {note}");
        let tail = notice(venue, BLOCKED, &text, out, settings, journal);
        let data = json!({ "path": path, "pause_ms": ms });
        let _ = journal
            .write(Level::Error, KIND, Some(venue), format!("{text}{tail}"), Some(data))
            .await;
    } else if ms.is_none() {
        // Паузы нет — каждый 403 виден (без уведомления: оно уже ушло в этом эпизоде).
        let text = format!("{name}: HTTP 403 (WAF) снова, {hits}-й в эпизоде, на {path}; {note}");
        let _ = journal.write(Level::Warn, KIND, Some(venue), text, None).await;
    }
    Some(note)
}

/// Событие ядру (уведомление). Возвращает: хвост текста журнала о доставке. Ошибок нет.
fn notice(
    venue: &str,
    code: &str,
    text: &str,
    out: Option<mpsc::Sender<MarketEvent>>,
    settings: &Store,
    journal: &Journal,
) -> &'static str {
    let Some(o) = out else {
        return " (уведомление не отправлено: нет канала событий ядра — подписка на рынок не запущена)";
    };
    let ev = MarketEvent::Notice {
        venue: VenueId(venue.to_string()),
        code: code.to_string(),
        text: text.to_string(),
    };
    match MustOut::new(o, settings, journal).send(ev) {
        Fed::Sent => "",
        Fed::Kept => " (канал событий ядра полон — уведомление ждёт места)",
        Fed::Lost => " (уведомление потеряно: очередь достигла venue.info_events_max; счёт в venue.core_events_lost)",
        Fed::Closed => " (уведомление не отправлено: канал событий ядра закрыт)",
    }
}
