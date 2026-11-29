//! Файл: venues/bsc_dex/pools/session_admit.rs
//! Что делает: приём пулов, найденных позже, в ИДУЩУЮ сессию пачки (pools/session.rs, ветка новых пулов) так, чтобы
//! события уже принятых пулов пачки не ждали конца приёма.
//!
//! Зачем (живой бот base_dex 29.11.2026, сборка 087153750): приём (admit.rs) читает новые пулы на блоке B — сотни пулов
//! за проход поиска по фабрикам, секунды и десятки секунд. Раньше сессия всё это время не разбирала свой канал: события
//! уже принятых пулов копились. Факт журнала: проходы поиска начаты в 10:41:14, 10:46:11 и 10:54:04 (dex.index), а
//! перечитывания по событию шли с опозданием: блок 63792763 — в 10:43:05 (~55 с), 63797090 — в 10:59:09 (~150 с);
//! у aero-slipstream-base последние применённые события памяти — ~10:47:52 и ~10:56:16–10:57:32, после чего узел
//! показывал события, которых память ещё не применила (dex.quoter_memory: «память неверна», решение 382 — пул
//! выпадал из котировок до полного перечитывания).
//!
//! Как теперь: admit::begin (временная подписка, блок B, ожидание HTTP — быстро) → чтение новых пулов (admit::load)
//! ОДНОВРЕМЕННО с разбором канала → admit::finish (глубокие / мелкие, составы подписок) — как раньше. Пока идёт чтение:
//! • лог глубокого пула, уже бывшего в пачке до приёма (индекс пачки до приёма), — разбирается сразу тем же путём, что
//!   всегда (session_take.rs take_log: полоса пула или применение);
//! • всё остальное (логи новых пулов — их записи ещё читаются; пробуждение мелкого пула и пары общего / многомонетного
//!   контракта — они меняют подписки и состав пачки) — откладывается и отдаётся вызывающему по порядку прихода: он
//!   разбирает их после приёма с новым индексом. Для пула признак «сразу / отложить» за время приёма не меняется
//!   (индекс и глубина старых пулов не трогаются), поэтому порядок событий каждого пула прежний;
//! • завершённые полосы (решение 330) принимаются и запускают ждущие события, как в основном цикле;
//! • закрытие соединения запоминается: чтение доводится до конца, вызывающий выходит после разбора отложенного.
//! Головы, настройки и пересинхрон за время приёма не разбираются — как раньше (их сигналы не теряются: watch и канал
//! рассылки дождутся основного цикла). Для всех сетей, всех видов пулов.
//! Кто вызывает: pools/session.rs.
//! От чего зависит: admit.rs (begin, load, finish), session_take.rs, session.rs (deep_log), group.rs, session_lanes.rs.
//! Настройки: нет (через вызываемые — как у приёма и разбора событий).

use alloy::rpc::types::Log;
use serde_json::value::RawValue;

use super::admit::{self, Members};
use super::group::{Group, Msg};
use super::listen::{End, Pools};
use super::session;
use super::session_lanes::EventLanes;
use super::session_take::{self, Keys};

/// Отложенные за время приёма логи (разобранный и сырой — для полосы) по порядку прихода.
pub type Backlog = Vec<(Log, Box<RawValue>)>;

/// Лог разбирается сразу: глубокий пул пачки до приёма, не пара общего / многомонетного контракта (их ведут
/// listen_site.rs и per_block.rs по составу пачки); отменённый реоргом — тем же признаком (порядок пула). Открыта для
/// теста порядка (tests/bsc_dex_feed_order.rs). Принимает: пачку, индекс до приёма, лог. Ошибок нет.
pub fn immediate(m: &Members, (index, sites): Keys<'_>, log: &Log) -> bool {
    !sites.contains(&log.address()) && session::deep_pool(m, index, log)
}

/// Приём `new` (см. шапку). Принимает: окружение, пачку, индексы новых пулов, индекс и адреса Multi ДО приёма, полосы и
/// `seen` (решение 357). Возвращает: отложенные логи и «соединение закрыто». Ошибки: End — как у приёма и разбора лога.
pub async fn admit_live(
    p: &Pools,
    (g, m): (&mut Group, &mut Members),
    new: Vec<usize>,
    keys: Keys<'_>,
    (lanes, seen): (&mut EventLanes, &mut u64),
) -> Result<(Backlog, bool), End> {
    let mut backlog = Backlog::new();
    let Some(plan) = admit::begin(p, g, m, new).await? else {
        return Ok((backlog, false));
    };
    let mut closed = false;
    let results = {
        let read = admit::load(p, &plan);
        tokio::pin!(read);
        loop {
            tokio::select! {
                // Чтение закончилось — приём доводится сразу (не ждёт очередного лога).
                biased;
                res = &mut read => break res?,
                done = lanes.next_done(), if lanes.running() => {
                    let Some(done) = done else { continue };
                    lanes.finish(m, done)?;
                    lanes.dispatch(p, m)?;
                }
                msg = g.rx.recv(), if !closed => {
                    let raw = match msg {
                        Some(Msg::Log(raw)) => raw,
                        Some(Msg::Closed) | None => {
                            closed = true;
                            continue;
                        }
                    };
                    let log = session_take::parse(&raw)?;
                    if immediate(m, keys, &log) {
                        session_take::take_log(p, (&mut *g, &mut *m), keys, (&mut *lanes, &mut *seen), &log, raw)
                            .await?;
                    } else {
                        backlog.push((log, raw));
                    }
                }
            }
        }
    };
    admit::finish(p, g, m, plan, results).await?;
    Ok((backlog, closed))
}
