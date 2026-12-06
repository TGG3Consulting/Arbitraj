//! Файл: notify/queue.rs
//! Что делает: решение 340 (Тигран 16.11: «Алерт в Telegram — это параллельное, информативное, с процессом сделки
//! никак не связанное») — очередь уведомлений. Notifier::send / send_tagged / send_with_buttons / later кладут задание
//! сюда и сразу возвращаются: ни один шаг сделки не ждёт Telegram. Решение 356 (ревью t158 Н1): две полосы на рантайм
//! tokio, у каждой своя фоновая задача — «важная» (группы каталога «Риск» и «Ручное управление»: алерты риска и
//! записи ручного управления) и «обычная» (всё остальное, в том числе события сделок); при лежащем Telegram важные не
//! стоят за хвостом обычных. Внутри полосы задания — строго по порядку постановки: порядок уведомлений одной сделки
//! (куплено → переведено → зачислено → продано → закрыта — все в обычной полосе) сохраняется. Каждое задание — своей
//! задачей tokio (паника одного не останавливает полосу). Карточка сделки снимается при постановке (alert_card.rs
//! snap/scoped) — содержимое на момент события.
//! Ёмкость — notify.queue_max (обе полосы вместе; не задана — без предела, ничего не теряется). Очередь полна —
//! задание не ставится, счёт потерь и запись журнала notify.queue_lost (Warn) на 1-й, 2-й, 4-й… потере (не молча).
//! Устаревание — notify.info_max_age_s (только обычная полоса): задание ждало дольше — не выполняется, та же потеря.
//! Решение 497 (spec-T-v9 А.2): ответ Telegram 429 — задание остаётся в голове своей полосы, чат спит
//! parameters.retry_after (notify/chat_pace.rs, пауза общая для всех отправителей в этот чат), затем повтор того же
//! сообщения (повтор делает deliver/to_role, задание полосу не отпускает). Сколько раз — notify.retry_max; не задана —
//! у важной полосы до доставки, у обычной — пока задание не старше notify.info_max_age_s (не задана — до доставки).
//! Исчерпание — потеря notify.queue_lost, как у полной очереди. Важная полоса дополнена событием send.queue_halted.
//! Решение 497 (spec-T-v9 А.1/А.2): третья полоса «повтор алерта» — повторы алерта застревания send.queue_alert
//! (notify/queue_alert.rs, push_repeat); её задание берётся, только когда важная полоса пуста (ни одного ждущего или
//! выполняемого задания); устаревший повтор (вышел новый) задание само пропускает (не потеря).
//! Кто вызывает: notify/dispatch.rs, notify/dispatch_role.rs (постановка), core/deal_closed.rs (Notifier::later),
//! core/shutdown.rs (idle, pending), тесты (idle).
//! От чего зависит: tokio (mpsc, Notify, Handle), notify/alert_card.rs, notify/dispatch.rs (body), notify/catalog.rs,
//! settings, storage/journal.rs.
//! Настройки: notify.queue_max, notify.info_max_age_s, notify.retry_max (необязательные).

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::runtime::{Handle, Id};
use tokio::sync::{Notify, mpsc};

use crate::settings::read::At;
use crate::storage::journal::Level;

use super::alert_card::{self, Snap};
use super::dispatch::Notifier;

/// Ёмкость очереди, сообщений (решение 340).
pub const MAX: &str = "notify.queue_max";
/// Предел ожидания задания обычной полосы, секунды (решение 356).
pub const MAX_AGE: &str = "notify.info_max_age_s";
/// Вид записи журнала о потере уведомления (очередь полна, устарело).
pub const LOST_KIND: &str = "notify.queue_lost";
/// Повторов одного задания при ответе 429 (решение 497, spec-T А.2).
pub const RETRY_MAX: &str = "notify.retry_max";
/// Группы каталога событий, которые идут важной полосой (решение 356: алерты риска и ручное управление).
const PRIORITY_GROUPS: &[&str] = &["Риск", "Ручное управление"];
/// Коды вне этих групп, которые тоже идут важной полосой (spec-T-v9 А.2: остановка очереди кошелька DEX).
const PRIORITY_CODES: &[&str] = &["send.queue_halted"];

tokio::task_local! {
    /// Задание выполняется: момент постановки и признак важной полосы — для решения о повторе при 429.
    static RUNNING: (Instant, bool);
}

/// Задание очереди.
type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Задание с отметкой постановки и тем, что нужно для записи о потере при устаревании.
struct Item {
    job: Job,
    at: Instant,
    n: Notifier,
    code: String,
    venue: Option<String>,
}

/// Счёт заданий обеих полос: сколько ждут или выполняются, сигнал «пусто».
#[derive(Default)]
struct State {
    pending: AtomicUsize,
    idle: Notify,
    /// Решение 497 (А.2): заданий важной полосы ждут или выполняются; полоса повтора ждёт нуля.
    urgent: AtomicUsize,
    urgent_idle: Notify,
    /// Заданий полосы «повтор алерта» (экран «Очередь Telegram»).
    repeat: AtomicUsize,
}

/// Полоса очереди (решение 497, spec-T А.2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Urgent,
    Repeat,
    Normal,
}

/// Очередь одного рантайма: две полосы (важная, обычная) и общий счёт.
struct Queue {
    urgent: mpsc::UnboundedSender<Box<Item>>,
    repeat: mpsc::UnboundedSender<Box<Item>>,
    normal: mpsc::UnboundedSender<Box<Item>>,
    state: Arc<State>,
}

impl Queue {
    /// Отправитель полосы. Ошибок нет.
    fn tx(&self, l: Lane) -> &mpsc::UnboundedSender<Box<Item>> {
        match l {
            Lane::Urgent => &self.urgent,
            Lane::Repeat => &self.repeat,
            Lane::Normal => &self.normal,
        }
    }
}

/// Очереди по рантаймам tokio (в работе бота рантайм один; у тестов — свой у каждого).
static QUEUES: LazyLock<Mutex<HashMap<Id, Queue>>> = LazyLock::new(Default::default);
/// Потеряно уведомлений с запуска (очередь полна, устарело или нет рантайма).
static LOST: AtomicU64 = AtomicU64::new(0);
/// Моменты потерь за последние сутки (блок «Очередь Telegram»).
static LOST_AT: LazyLock<Mutex<std::collections::VecDeque<Instant>>> =
    LazyLock::new(Default::default);
/// Сутки, секунды — окно счёта «потерь за сутки» на экране (определение величины, не настройка).
const DAY_S: u64 = 86_400;

/// Снимок карточки сделки для уведомления code с текстом text — сейчас, при постановке (тот же разбор, что у
/// отправки: dispatch::body → «Сделка: <id>»). Неизвестный код — снимка нет. Ошибок нет.
pub(super) fn snap(code: &str, text: &str) -> Snap {
    match super::catalog::find(code) {
        Some(def) => alert_card::snap(&super::dispatch::body(code, def, text)),
        None => Snap::default(),
    }
}

/// Важное ли событие (группа каталога — в PRIORITY_GROUPS). Неизвестный код — обычное. Ошибок нет.
fn urgent(code: &str) -> bool {
    PRIORITY_CODES.contains(&code)
        || super::catalog::find(code).is_some_and(|d| PRIORITY_GROUPS.contains(&d.group))
}

/// Можно ли ещё раз повторить сообщение после ответа 429 (решение 497, spec-T А.2). Принимает: отправителя (настройки),
/// сколько повторов уже сделано. Возвращает: notify.retry_max задана — tries ≤ её; не задана — важная полоса или вне
/// очереди: да; обычная: задание не старше notify.info_max_age_s (не задана — да). Ошибок нет.
pub(super) fn retry_allowed(n: &Notifier, tries: u64) -> bool {
    if let Ok(m) = n.settings.integer(RETRY_MAX, At::default()) {
        return tries <= m;
    }
    match RUNNING.try_with(|r| *r) {
        Ok((at, false)) => n
            .settings
            .integer(MAX_AGE, At::default())
            .map_or(true, |s| at.elapsed() <= Duration::from_secs(s)),
        _ => true,
    }
}

/// Сообщение не доставлено после повторов 429 — потеря (счёт и журнал notify.queue_lost). Принимает: отправителя, код,
/// площадку, число повторов. Ошибок нет.
pub(super) fn retry_lost(n: &Notifier, code: &str, venue: Option<&str>, tries: u64) {
    lost(
        n,
        code,
        venue,
        &format!("Telegram отвечал 429, повторов {tries}"),
    );
}

/// Ставит задание в очередь своего рантайма (полоса — по группе события); возвращается сразу. Принимает:
/// отправителя (настройки и журнал — для предела и счёта потерь), код события и площадку, снимок карточки, задание.
/// Ошибок нет.
pub(super) fn push(n: &Notifier, code: &str, venue: Option<&str>, snap: Snap, job: Job) {
    let l = if urgent(code) {
        Lane::Urgent
    } else {
        Lane::Normal
    };
    push_to(n, code, venue, snap, job, l);
}

/// Решение 497 (А.1/А.2): повтор алерта застревания — в полосу «повтор алерта». Принимает: как push (без снимка).
/// Ошибок нет.
pub(super) fn push_repeat(n: &Notifier, code: &str, venue: Option<&str>, job: Job) {
    push_to(n, code, venue, Snap::default(), job, Lane::Repeat);
}

/// Общая постановка в полосу l. Ошибок нет.
fn push_to(n: &Notifier, code: &str, venue: Option<&str>, snap: Snap, job: Job, l: Lane) {
    let Ok(rt) = Handle::try_current() else {
        return lost(n, code, venue, "нет рантайма tokio");
    };
    let max = n
        .settings
        .integer(MAX, At::default())
        .ok()
        .filter(|m| *m > 0);
    let item = Box::new(Item {
        job: Box::pin(alert_card::scoped(snap, job)),
        at: Instant::now(),
        n: n.clone(),
        code: code.to_string(),
        venue: venue.map(str::to_string),
    });
    let mut all = QUEUES.lock().unwrap_or_else(|p| p.into_inner());
    let q = all.entry(rt.id()).or_insert_with(|| start(&rt));
    if let Some(m) = max
        && q.state.pending.load(Ordering::Acquire) as u64 >= m
    {
        drop(all);
        return lost(n, code, venue, &format!("очередь полна ({MAX} = {m})"));
    }
    count(&q.state, l, true);
    if let Err(back) = q.tx(l).send(item) {
        // Фоновые задачи завершились (рантайм останавливается) — новая очередь; задание — в неё.
        count(&q.state, l, false);
        *q = start(&rt);
        count(&q.state, l, true);
        if q.tx(l).send(back.0).is_err() {
            count(&q.state, l, false);
        }
    }
}

/// Счёт заданий: общий и важной полосы (с сигналом «важная пуста»). Принимает: счёт, полосу, плюс/минус. Ошибок нет.
fn count(st: &State, l: Lane, add: bool) {
    if add {
        st.pending.fetch_add(1, Ordering::AcqRel);
        if l == Lane::Urgent {
            st.urgent.fetch_add(1, Ordering::AcqRel);
        }
        if l == Lane::Repeat {
            st.repeat.fetch_add(1, Ordering::AcqRel);
        }
        return;
    }
    if l == Lane::Repeat {
        st.repeat.fetch_sub(1, Ordering::AcqRel);
    }
    if l == Lane::Urgent && st.urgent.fetch_sub(1, Ordering::AcqRel) == 1 {
        st.urgent_idle.notify_waiters();
    }
    if st.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
        st.idle.notify_waiters();
    }
}

/// Ждёт, пока важная полоса опустеет (полоса повтора). Ошибок нет.
async fn urgent_empty(st: &State) {
    loop {
        let wake = st.urgent_idle.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        if st.urgent.load(Ordering::Acquire) == 0 {
            return;
        }
        wake.await;
    }
}

/// Запускает три полосы в рантайме. Принимает: рантайм. Возвращает: очередь. Ошибок нет.
fn start(rt: &Handle) -> Queue {
    let state = Arc::new(State::default());
    let (urgent, rx_u) = mpsc::unbounded_channel::<Box<Item>>();
    let (repeat, rx_r) = mpsc::unbounded_channel::<Box<Item>>();
    let (normal, rx_n) = mpsc::unbounded_channel::<Box<Item>>();
    rt.spawn(lane(rx_u, state.clone(), Lane::Urgent));
    rt.spawn(lane(rx_r, state.clone(), Lane::Repeat));
    rt.spawn(lane(rx_n, state.clone(), Lane::Normal));
    Queue {
        urgent,
        repeat,
        normal,
        state,
    }
}

/// Полоса: задания по порядку, каждое — своей задачей. Обычная — проверка notify.info_max_age_s; повтор алерта —
/// только при пустой важной. Принимает: приёмник, счёт, полосу. Ошибок нет.
async fn lane(mut rx: mpsc::UnboundedReceiver<Box<Item>>, st: Arc<State>, l: Lane) {
    let aging = l == Lane::Normal;
    while let Some(item) = rx.recv().await {
        if l == Lane::Repeat {
            urgent_empty(&st).await;
        }
        let Item {
            job,
            at,
            n,
            code,
            venue,
        } = *item;
        let limit = aging
            .then(|| n.settings.integer(MAX_AGE, At::default()).ok())
            .flatten();
        match limit {
            Some(s) if at.elapsed() > Duration::from_secs(s) => {
                drop(job);
                lost(
                    &n,
                    &code,
                    venue.as_deref(),
                    &format!("ждало дольше {MAX_AGE} = {s} с"),
                );
            }
            // Своей задачей: паника задания не останавливает полосу; следующее — только после этого (порядок).
            _ => {
                if let Err(e) = tokio::spawn(RUNNING.scope((at, !aging), job)).await {
                    tracing::error!(%e, "задание очереди уведомлений завершилось сбоем");
                }
            }
        }
        count(&st, l, false);
    }
}

/// Сколько уведомлений своего рантайма ждут или выполняются (остановка — запись о неотправленных). Ошибок нет.
pub fn pending() -> usize {
    let Ok(rt) = Handle::try_current() else {
        return 0;
    };
    let all = QUEUES.lock().unwrap_or_else(|p| p.into_inner());
    all.get(&rt.id())
        .map_or(0, |q| q.state.pending.load(Ordering::Acquire))
}

/// Ждёт, пока очередь своего рантайма опустеет (все поставленные задания выполнены). Для тестов и остановки.
/// Ошибок нет; очереди нет — сразу.
pub async fn idle() {
    let Ok(rt) = Handle::try_current() else {
        return;
    };
    let st = {
        let all = QUEUES.lock().unwrap_or_else(|p| p.into_inner());
        all.get(&rt.id()).map(|q| q.state.clone())
    };
    let Some(st) = st else {
        return;
    };
    loop {
        let wake = st.idle.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        if st.pending.load(Ordering::Acquire) == 0 {
            return;
        }
        wake.await;
    }
}

/// Потеря уведомления: счёт, лог процесса и запись журнала notify.queue_lost на 1-й, 2-й, 4-й… потере (отдельной
/// задачей; нет рантайма — только лог процесса). Принимает: отправителя, код, площадку, причину. Ошибок нет.
fn lost(n: &Notifier, code: &str, venue: Option<&str>, why: &str) {
    let total = LOST.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut v = LOST_AT.lock().unwrap_or_else(|p| p.into_inner());
        v.push_back(Instant::now());
        trim_day(&mut v);
    }
    tracing::warn!(
        code,
        venue,
        total,
        "уведомление не поставлено в очередь: {why}"
    );
    if !total.is_power_of_two() {
        return;
    }
    let Ok(rt) = Handle::try_current() else {
        return;
    };
    let msg = format!(
        "Уведомление «{code}» не отправлено: {why}; всего потеряно с запуска {total} (запись на 1-й, 2-й, 4-й… потере)"
    );
    let data = json!({ "code": code, "total": total });
    let (journal, venue) = (n.journal.clone(), venue.map(str::to_string));
    rt.spawn(async move {
        let _ = journal
            .write(Level::Warn, LOST_KIND, venue.as_deref(), msg, Some(data))
            .await;
    });
}

/// Решение 497 (spec-T А, блок «Очередь Telegram»): длины полос своего рантайма — (важная, повтор алерта, обычная),
/// ждущие и выполняемое. Ошибок нет; очереди нет — нули.
pub fn depths() -> (usize, usize, usize) {
    let Ok(rt) = Handle::try_current() else {
        return (0, 0, 0);
    };
    let all = QUEUES.lock().unwrap_or_else(|p| p.into_inner());
    all.get(&rt.id()).map_or((0, 0, 0), |q| {
        let s = &q.state;
        let (p, u, r) = (
            s.pending.load(Ordering::Acquire),
            s.urgent.load(Ordering::Acquire),
            s.repeat.load(Ordering::Acquire),
        );
        (u, r, p.saturating_sub(u + r))
    })
}

/// Потерь за последние сутки (экран «Очередь Telegram»). Ошибок нет.
pub fn lost_day() -> usize {
    let mut v = LOST_AT.lock().unwrap_or_else(|p| p.into_inner());
    trim_day(&mut v);
    v.len()
}

/// Убирает отметки потерь старше суток. Ошибок нет.
fn trim_day(v: &mut std::collections::VecDeque<Instant>) {
    while v
        .front()
        .is_some_and(|t| t.elapsed() > Duration::from_secs(DAY_S))
    {
        v.pop_front();
    }
}

/// Сколько уведомлений потеряно с запуска (очередь полна или нет рантайма). Ошибок нет.
pub fn lost_total() -> u64 {
    LOST.load(Ordering::Relaxed)
}
