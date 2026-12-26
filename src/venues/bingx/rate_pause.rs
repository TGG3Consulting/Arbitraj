//! Файл: venues/bingx/rate_pause.rs
//! Что делает: решение 244 — пауза запросов REST BingX после HTTP 429 и 418 (урок 15: после «слишком часто» не слать
//! дальше). Раньше (факт кода): errors.rs распознавал 429/418 как RateLimited, но следующий запрос уходил сразу.
//! 429 — пауза только ТОГО эндпоинта (путь без параметров), на который пришёл ответ: фоновый 429 (стакан, справочник)
//! не останавливает постановку и опрос ордеров (как Bitget, решение 201). 418 (IP забанен) — пауза ВСЕЙ биржи (все
//! пути), журнал Error и событие уведомлений venue.rate_limited (MarketEvent::Notice → ядро → notify; одно на эпизод
//! бана — до первого ответа не 418).
//! Длительность: Retry-After из ответа (заголовок читает транспорт gateway/http.rs), иначе
//! venue.rate_limit_pause_ms [bingx]. Нет ни того, ни другого — паузы нет (как было), но 429 пишется в журнал Warn, а
//! в тексте ошибки сказано, что настройка не задана. Во время паузы запрос не уходит: сразу RateLimited с причиной и
//! остатком; ручная работа ждёт конец паузы (gateway/patience.rs, решение 201) — rest.rs.
//! Решение 496: к паузам добавлена блокировка эндпоинта по ответу 100410 (rate_block.rs) — gate и pause_left_ms.
//! Решение 684: Retry-After при 429 — не дольше fees_pause::CAP_S (305 с): неверное число не закроет путь до перезапуска.
//! У 418 предела нет: срок запрета в документации не указан.
//! Кто вызывает: rest.rs (ожидание — до подписи, gate — перед запросом, on_reply — после ответа), fees.rs (остаток), mod.rs (set_out — канал событий из подписки на рынок).
//! От чего зависит: ctx.rs, gateway/errors.rs, gateway/events.rs, storage/journal.rs.
//! Решение 333: уведомление ядру — gateway/core_out_must.rs (полный канал не теряет его молча).
//! Настройки: venue.rate_limit_pause_ms [bingx]; через core_out_must.rs — venue.info_events_max,
//! log.events_lost_interval_s.
//!
//! Официально: error-codes.md (https://github.com/BingX-API/api-ai-skills/blob/main/skills/references/error-codes.md):
//! «429 — Too Many Requests — Requests are too frequent, rate-limited by the system»; «418 — Continued access after
//! receiving 429, IP has been banned. Stop requests and wait». FAQ docs-v3 (md/faq.md): срок запрета не
//! указан; «Continuously sending frequent requests after receiving a 429 error response» — среди причин, по которым срок
//! запрета торговли может вырасти.
//! Retry-After — rate-limits.md (https://github.com/BingX-API/api-ai-skills/blob/main/skills/references/rate-limits.md,
//! сверено 26.12.2026): «remaining temporary block duration (seconds, `s`) during a `100410` temporary block», до 300 с на
//! путь. Времени до снятия бана 418 в документации нет; записанных ответов 429/418 в tests/data нет — пауза ставится по
//! HTTP-статусу (тело разбирает rest.rs).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::mpsc;

use crate::gateway::core_out_must::{Fed, MustOut};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::ctx::{Ctx, ID};

/// Событие уведомлений (notify/catalog.rs, группа «Площадки»): «Превышен лимит запросов».
pub const EVENT: &str = "venue.rate_limited";
/// Вид записи журнала (им же пишет rate_block.rs).
pub(super) const KIND: &str = "venue.rate_limit";

/// Паузы эндпоинтов после 429: путь → (начало, длительность) — монотонное время, перевод часов её не сдвигает (решение
/// 684). Один адаптер BingX на процесс.
static PATHS: LazyLock<RwLock<HashMap<String, (Instant, Duration)>>> =
    LazyLock::new(Default::default);
/// Пауза всей биржи после 418: до какого момента (unix мс). 0 — паузы нет.
static VENUE: AtomicI64 = AtomicI64::new(0);
/// Идёт эпизод бана (был 418, ответа не 418 ещё не было) — событие уже отправлено.
static BANNED: AtomicBool = AtomicBool::new(false);
/// Канал событий ядра (из подписки на рынок). Нет — событие не отправляется, журнал остаётся.
static OUT: LazyLock<Mutex<Option<mpsc::Sender<MarketEvent>>>> = LazyLock::new(Default::default);

/// Сейчас, unix мс.
fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Запоминает канал событий ядра. Принимает: канал. Ошибок нет.
pub fn set_out(out: mpsc::Sender<MarketEvent>) {
    *OUT.lock().unwrap_or_else(|p| p.into_inner()) = Some(out);
}

/// Остаток паузы всей биржи (418), мс; ≤ 0 — паузы нет. Ошибок нет.
fn venue_left_ms() -> i64 {
    VENUE.load(Ordering::Relaxed) - now_ms()
}

/// Длительность в мс с округлением вверх: подождавший столько не проснётся раньше конца паузы. Ошибок нет.
pub(super) fn ms_up(d: Duration) -> i64 {
    i64::try_from(d.as_nanos().div_ceil(1_000_000)).unwrap_or(i64::MAX)
}

/// Остаток записи PATHS (начало, длительность); 0 — пауза кончилась. Ошибок нет.
fn rest_of((from, long): &(Instant, Duration)) -> Duration {
    long.saturating_sub(from.elapsed())
}

/// Остаток паузы эндпоинта (429), мс; 0 — паузы нет. Принимает: путь. Ошибок нет.
fn path_left_ms(path: &str) -> i64 {
    PATHS
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .get(path)
        .map_or(0, |p| ms_up(rest_of(p)))
}

/// Что делает: остаток паузы для запроса пути — большая из паузы биржи и паузы эндпоинта, мс (≤ 0 — паузы нет); для
/// терпения ручной работы (решение 201, gateway/patience.rs). Принимает: путь. Ошибок нет.
pub fn pause_left_ms(path: &str) -> i64 {
    // Решение 496: и блокировка эндпоинта по ответу 100410 (rate_block.rs).
    venue_left_ms().max(own_left_ms(path))
}

/// Решение 685: остаток закрытия только этого пути (429 и 100410), мс; 0 — открыт. Паузы всей биржи (418) здесь нет: её срок в
/// документации не указан, и продажа закрыта вместе с выводом. Принимает: путь. Ошибок нет.
pub(super) fn own_left_ms(path: &str) -> i64 {
    path_left_ms(path).max(super::rate_block::left_ms(path))
}

/// Что делает: не пускает запрос во время паузы. Принимает: путь. Возвращает: Ok — можно слать.
/// Ошибки: RateLimited — какая пауза и сколько ещё ждать.
pub fn gate(path: &str) -> GatewayResult<()> {
    let venue = venue_left_ms();
    // Решение 496: эндпоинт закрыт биржей по ответу 100410 — запрос не отправляется (rate_block.rs).
    let text = if let Some(blocked) = super::rate_block::gate_text(path) {
        blocked
    } else if venue > 0 {
        format!(
            "BingX: пауза всей биржи после HTTP 418 (IP заблокирован за запросы после 429) — ещё {venue} мс запросы не \
             отправляются"
        )
    } else {
        let left = path_left_ms(path);
        if left <= 0 {
            return Ok(());
        }
        format!(
            "BingX {path}: пауза после HTTP 429 — ещё {left} мс запросы к этому эндпоинту не отправляются"
        )
    };
    Err(GatewayError::new(
        ErrorCode::RateLimited,
        Some(crate::core::types::VenueId(ID.to_string())),
        text,
    ))
}

/// Длительность паузы: Retry-After (секунды), иначе venue.rate_limit_pause_ms. Возвращает: (мс, откуда) или None —
/// ни того, ни другого. Ошибок нет.
fn length(ctx: &Ctx, retry_after_s: Option<u64>) -> Option<(u64, &'static str)> {
    if let Some(s) = retry_after_s {
        return Some((s.saturating_mul(1000), "Retry-After"));
    }
    ctx.int("venue.rate_limit_pause_ms")
        .ok()
        .map(|ms| (ms, "venue.rate_limit_pause_ms"))
}

/// Момент «сейчас + ms», unix мс. Ошибок нет.
fn until(ms: u64) -> i64 {
    now_ms().saturating_add(i64::try_from(ms).unwrap_or(i64::MAX))
}

/// Что делает: ответ получен — при 429 пауза эндпоинта, при 418 пауза биржи (журнал, событие); иной статус завершает
/// эпизод бана. Принимает: окружение, путь, HTTP-статус, Retry-After. Возвращает: пояснение для текста ошибки
/// (None — не 429/418). Ошибок нет.
pub async fn on_reply(
    ctx: &Ctx,
    path: &str,
    status: u16,
    retry_after_s: Option<u64>,
) -> Option<String> {
    match status {
        429 => Some(on_429(ctx, path, retry_after_s).await),
        418 => Some(on_418(ctx, path, retry_after_s).await),
        _ => {
            BANNED.store(false, Ordering::Relaxed);
            None
        }
    }
}

/// 429: пауза эндпоинта и запись Warn. Возвращает: пояснение. Ошибок нет.
async fn on_429(ctx: &Ctx, path: &str, retry_after_s: Option<u64>) -> String {
    // Решение 684: заголовок — не дольше предела блокировки пути по документации.
    let header = retry_after_s.map(|s| s.min(super::fees_pause::CAP_S));
    let note = match length(ctx, header) {
        Some((ms, from)) => {
            // Более поздний конец сильнее; сравнение и запись — под одним замком: короткий срок не затрёт длинный.
            let long = Duration::from_millis(ms);
            let mut m = PATHS.write().unwrap_or_else(|p| p.into_inner());
            if m.get(path).is_none_or(|p| rest_of(p) < long) {
                m.insert(path.to_string(), (Instant::now(), long));
            }
            format!("пауза эндпоинта {ms} мс ({from})")
        }
        None => {
            "venue.rate_limit_pause_ms [bingx] не задана и Retry-After нет — паузы нет, задайте её"
                .into()
        }
    };
    let msg = format!("BingX {path}: HTTP 429 «слишком частые запросы» — {note}");
    let data = json!({ "path": path, "retry_after_s": retry_after_s });
    let _ = ctx
        .journal
        .write(Level::Warn, KIND, Some(ID), msg, Some(data))
        .await;
    note
}

/// 418: пауза всей биржи, запись Error, событие (одно на эпизод). Возвращает: пояснение. Ошибок нет.
async fn on_418(ctx: &Ctx, path: &str, retry_after_s: Option<u64>) -> String {
    let note = match length(ctx, retry_after_s) {
        Some((ms, from)) => {
            VENUE.fetch_max(until(ms), Ordering::Relaxed);
            format!("пауза всей биржи {ms} мс ({from})")
        }
        None => {
            "venue.rate_limit_pause_ms [bingx] не задана и Retry-After нет — паузы нет, задайте её"
                .into()
        }
    };
    let text =
        format!("BingX: HTTP 418 — IP заблокирован за запросы после 429 (ответ на {path}); {note}");
    let first = !BANNED.swap(true, Ordering::Relaxed);
    // Решение 333: событие — через очередь «ждут места» шлюза (полный канал ядра — ждёт места, решение
    // 362; сверх venue.info_events_max — потеря со счётом в журнале venue.core_events_lost), а не молчаливый try_send.
    let fed = if first {
        let out = OUT.lock().unwrap_or_else(|p| p.into_inner()).clone();
        out.map(|o| {
            MustOut::new(o, &ctx.settings, &ctx.journal).send(MarketEvent::Notice {
                venue: ctx.venue(),
                code: EVENT.to_string(),
                text: text.clone(),
            })
        })
    } else {
        None
    };
    let tail = match (first, fed) {
        (false, _) => " (уведомление уже отправлено в этом эпизоде)",
        (true, Some(Fed::Sent)) => "",
        (true, Some(Fed::Kept)) => " (канал событий ядра полон — уведомление ждёт места)",
        (true, Some(Fed::Lost)) => {
            " (уведомление потеряно: канал событий ядра полон и очередь достигла venue.info_events_max; счёт в venue.core_events_lost)"
        }
        (true, Some(Fed::Closed)) => " (уведомление не отправлено: канал событий ядра закрыт)",
        (true, None) => {
            " (уведомление не отправлено: нет канала событий ядра — подписка на рынок BingX не запущена)"
        }
    };
    let data = json!({ "path": path, "retry_after_s": retry_after_s });
    let _ = ctx
        .journal
        .write(
            Level::Error,
            KIND,
            Some(ID),
            format!("{text}{tail}"),
            Some(data),
        )
        .await;
    note
}

/// Добавляет пояснение паузы к тексту ошибки. Принимает: ошибку, пояснение (None — без изменений). Ошибок нет.
pub fn with_note(mut e: GatewayError, note: Option<String>) -> GatewayError {
    if let Some(n) = note {
        e.message = format!("{} — {n}", e.message);
    }
    e
}
