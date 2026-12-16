//! Файл: gateway/http.rs
//! Что делает: один HTTP-обмен с площадкой: раздельные сроки и пределы (решение 63, живой запуск 2026-10-25):
//! - http.timeout_ms — до заголовков ответа (соединение, отправка, ожидание ответа сервера);
//! - http.body_idle_ms — чтение тела: сколько ждать очередной порции данных. Пока данные идут, большой ответ (пачка
//!   Multicall3 на 200 вызовов — около 1 МБ, справочник BingX) дочитывается до конца, как бы медленно ни шла сеть;
//!   оборвался или замолчал — ошибка с правдой: «ответ не дочитан», сколько байт получено, а не «нет связи»;
//! - http.total_ms — общий предел всего обмена (тело, идущее по байту чуть чаще http.body_idle_ms, не читается вечно);
//! - http.max_body_bytes — предел размера тела (сверх — ошибка с причиной, память не растёт).
//!
//! Тело — UTF-8 без учёта Content-Type: все наши площадки отвечают JSON (RFC 8259, раздел 8.1: JSON между системами —
//! UTF-8); не UTF-8 — ошибка «ответ не в кодировке UTF-8».
//!
//! Общий срок reqwest (RequestBuilder::timeout) не используется: он действует «от начала соединения до конца тела» —
//! https://docs.rs/reqwest/0.13.5/reqwest/struct.RequestBuilder.html#method.timeout — и на медленной сети обрывает
//! большой ответ на середине. Тело читается порциями — Response::chunk:
//! https://docs.rs/reqwest/0.13.5/reqwest/struct.Response.html#method.chunk .
//! Решение 265: exchange_full пишет каждый запрос в журнал шага сделки, если он стоит на задаче (step_meter.rs).
//! Решение 562: в Reply — и заголовки ответа (переносом, без копии): адаптер читает документированные заголовки лимита
//! своей площадки (venues/phemex/rate_head.rs — x-ratelimit-*); остальные адаптеры поле не читают.
//! Кто вызывает: venues/bsc_dex/node/rpc.rs (узел BSC), venues/bsc_dex/directory/gt_http.rs (индексатор),
//! venues/bingx/rest.rs (REST BingX), venues/mexc/rest.rs (REST MEXC — exchange_full с Retry-After),
//! venues/phemex/rest.rs (REST Phemex — exchange_full, заголовки лимита) и другие адаптеры бирж.
//! От чего зависит: reqwest, tokio, gateway/step_meter.rs.
//! Настройки: нет своих (сроки передаёт вызывающий из http.timeout_ms и http.body_idle_ms).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use reqwest::{RequestBuilder, StatusCode};

/// Сроки и пределы обмена.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// До заголовков ответа (http.timeout_ms).
    pub head: Duration,
    /// Тишина при чтении тела (http.body_idle_ms).
    pub idle: Duration,
    /// Весь обмен целиком (http.total_ms).
    pub total: Duration,
    /// Наибольший размер тела, байт (http.max_body_bytes).
    pub max_bytes: usize,
}

/// Почему обмен не удался. Текст — по-русски, адрес из ошибки reqwest удалён (в нём может быть ключ).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// Соединение не установлено (запрос до сервера не дошёл).
    Connect(String),
    /// Заголовков ответа нет за http.timeout_ms: соединение не установлено или сервер не ответил — что именно,
    /// неизвестно (запрос мог дойти).
    NoHead,
    /// Отправка или ответ сломались до заголовков (не соединение и не срок).
    Send(String),
    /// Тело замолчало дольше http.body_idle_ms; получено байт.
    Stalled { got: usize },
    /// Тело оборвалось при чтении; получено байт, причина.
    Broken { got: usize, why: String },
    /// Тело не в UTF-8.
    NotText,
    /// Весь обмен дольше http.total_ms (запрос мог дойти); получено байт тела.
    Total { got: usize },
    /// Тело больше http.max_body_bytes; получено байт.
    TooBig { got: usize },
}

impl Fail {
    /// Понятная причина. Принимает: сроки (для текста). Ошибок нет.
    pub fn text(&self, lim: &Limits) -> String {
        match self {
            Fail::Connect(e) => format!("нет связи (соединение не установлено): {e}"),
            Fail::NoHead => format!(
                "нет ответа за http.timeout_ms ({} мс): соединение не установлено или сервер не ответил — запрос мог дойти",
                lim.head.as_millis()
            ),
            Fail::Send(e) => format!("запрос не прошёл: {e}"),
            Fail::Stalled { got } => format!(
                "ответ не дочитан: данные не приходили дольше http.body_idle_ms ({} мс), получено {got} байт",
                lim.idle.as_millis()
            ),
            Fail::Broken { got, why } => {
                format!("ответ не дочитан: обрыв при чтении тела, получено {got} байт: {why}")
            }
            Fail::NotText => "ответ не в кодировке UTF-8".into(),
            Fail::Total { got } => format!(
                "ответ не дочитан: обмен дольше http.total_ms ({} мс), получено {got} байт",
                lim.total.as_millis()
            ),
            Fail::TooBig { got } => format!(
                "ответ больше http.max_body_bytes ({} байт): получено {got} байт — чтение остановлено",
                lim.max_bytes
            ),
        }
    }

    /// Запрос точно не дошёл до сервера (можно повторить на резервном адресе). Ошибок нет.
    pub fn not_sent(&self) -> bool {
        matches!(self, Fail::Connect(_))
    }

    /// Запрос мог дойти, а ответа (целиком) нет — результат неизвестен (для ордеров — «неясно», не «не отправлено»).
    /// Ошибок нет.
    pub fn is_timeout(&self) -> bool {
        matches!(
            self,
            Fail::NoHead
                | Fail::Stalled { .. }
                | Fail::Broken { .. }
                | Fail::Send(_)
                | Fail::Total { .. }
        )
    }
}

/// Ответ целиком: код, тело и заголовок Retry-After.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: StatusCode,
    pub text: String,
    /// Retry-After в секундах (RFC 9110, раздел 10.2.3: delay-seconds). Дата HTTP переводится в оставшиеся секунды.
    pub retry_after_s: Option<u64>,
    /// Решение 562: заголовки ответа — адаптер читает из них документированные заголовки лимита своей площадки.
    /// Забираются из ответа переносом (std::mem::take), без копии, после чтения тела. Клонировать Reply не нужно: клон
    /// скопировал бы все заголовки.
    pub headers: reqwest::header::HeaderMap,
}

/// Отправляет запрос и дочитывает ответ. Принимает: запрос (без общего срока reqwest), сроки и пределы.
/// Возвращает: (HTTP-код, текст тела). Ошибки: Fail.
pub async fn exchange(req: RequestBuilder, lim: Limits) -> Result<(StatusCode, String), Fail> {
    full::<false>(req, lim, |_, _| {}).await.map(|r| (r.status, r.text))
}

/// То же, что exchange, но отдаёт и заголовок Retry-After (MEXC: «Responses with 418 or 429 include a Retry-After
/// header indicating the wait time in seconds», https://www.mexc.com/api-docs/spot-v3/introduction).
/// Принимает: запрос, сроки и пределы. Возвращает: Reply. Ошибки: Fail.
/// Решение 265: журнал запросов шага на задаче (step_meter.rs) — «метод путь» (без строки запроса), время, итог.
pub fn exchange_full(
    req: RequestBuilder,
    lim: Limits,
) -> impl Future<Output = Result<Reply, Fail>> {
    exchange_status::<false>(req, lim)
}

/// Что делает: сохраняет код известного окончательного ответа даже при оборванном теле.
/// Принимает: запрос и сроки. При HEAD_ONLY_429 возвращает код HTTP 429, Retry-After
/// и пустое тело сразу по заголовкам. Ошибки остальных обменов те же, что у exchange_full.
pub(crate) async fn exchange_status<const HEAD_ONLY_429: bool>(
    req: RequestBuilder,
    lim: Limits,
) -> Result<Reply, Fail> {
    if !super::step_meter::active() {
        return full::<HEAD_ONLY_429>(req, lim, |_, _| {}).await;
    }
    let name = req.try_clone().and_then(|r| r.build().ok()).map_or_else(
        || "запрос (имя не прочитано)".to_string(),
        |r| format!("{} {}", r.method(), r.url().path()),
    );
    let t0 = std::time::Instant::now();
    // UTC на границе отправки клиентом. Не является отметкой приёма запроса биржей.
    let http_start = name.starts_with("POST ").then(chrono::Utc::now);
    let r = full::<HEAD_ONLY_429>(req, lim, |_, _| {}).await;
    let mut outcome = match &r {
        Ok(x) => format!("код {}", x.status.as_u16()),
        Err(f) => f.text(&lim),
    };
    if let Some(start) = http_start {
        outcome.push_str(&format!(", старт HTTP {}", start.to_rfc3339()));
    }
    super::step_meter::record(name, t0, outcome);
    r
}

/// Обмен без журнала шагов. Наблюдатель получает статус и Retry-After перед чтением первого байта тела.
pub(super) async fn full<const HEAD_ONLY_429: bool>(
    req: RequestBuilder,
    lim: Limits,
    on_head: impl FnOnce(StatusCode, Option<u64>),
) -> Result<Reply, Fail> {
    let got = AtomicUsize::new(0);
    match tokio::time::timeout(lim.total, read::<HEAD_ONLY_429>(req, lim, &got, on_head)).await {
        Ok(r) => r,
        Err(_) => Err(Fail::Total {
            got: got.load(Ordering::Relaxed),
        }),
    }
}

/// Сам обмен без общего предела; `got` — сколько байт тела уже получено (для текста при общем сроке).
async fn read<const HEAD_ONLY_429: bool>(
    req: RequestBuilder,
    lim: Limits,
    got: &AtomicUsize,
    on_head: impl FnOnce(StatusCode, Option<u64>),
) -> Result<Reply, Fail> {
    let mut resp = match tokio::time::timeout(lim.head, req.send()).await {
        Err(_) => return Err(Fail::NoHead),
        Ok(Err(e)) if e.is_connect() => return Err(Fail::Connect(e.without_url().to_string())),
        Ok(Err(e)) if e.is_timeout() => return Err(Fail::NoHead),
        Ok(Err(e)) => return Err(Fail::Send(e.without_url().to_string())),
        Ok(Ok(r)) => r,
    };
    let status = resp.status();
    let retry_after_s = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let value = v.trim();
            value.parse::<u64>().ok().or_else(|| {
                let date = chrono::DateTime::parse_from_rfc2822(value)
                    .ok()?
                    .timestamp();
                Some(date.saturating_sub(chrono::Utc::now().timestamp()).max(0) as u64)
            })
        });
    on_head(status, retry_after_s);
    if HEAD_ONLY_429 && status == StatusCode::TOO_MANY_REQUESTS {
        return Ok(Reply {
            status,
            text: String::new(),
            retry_after_s,
            headers: std::mem::take(resp.headers_mut()),
        });
    }
    let mut body = Vec::new();
    loop {
        match tokio::time::timeout(lim.idle, resp.chunk()).await {
            Err(_) => return Err(Fail::Stalled { got: body.len() }),
            Ok(Err(e)) => {
                let why = e.without_url().to_string();
                return Err(Fail::Broken {
                    got: body.len(),
                    why,
                });
            }
            Ok(Ok(Some(part))) => {
                body.extend_from_slice(&part);
                got.store(body.len(), Ordering::Relaxed);
                if body.len() > lim.max_bytes {
                    return Err(Fail::TooBig { got: body.len() });
                }
            }
            Ok(Ok(None)) => break,
        }
    }
    let headers = std::mem::take(resp.headers_mut());
    String::from_utf8(body)
        .map(|text| Reply {
            status,
            text,
            retry_after_s,
            headers,
        })
        .map_err(|_| Fail::NotText)
}
