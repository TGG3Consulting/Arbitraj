//! Файл: venues/bsc_dex/pools/session_take.rs
//! Что делает: приём одного сообщения канала сессии пачки (pools/session.rs) — разбор лога, отметка «принят лог глубокого
//! пула блока B» (решение 357, seen) и обработка (session.rs on_log: полоса пула, применение, пробуждение мелкого) — одним
//! местом для всех путей сессии; и разбор УЖЕ ПРИНЯТЫХ сообщений канала до чтения нового блока (drain_queued).
//!
//! Зачем drain_queued (живой бот base_dex 29.11.2026, сборка 087153750): ветка «новый блок» сессии ждёт чтения пулов
//! каждым блоком (per_block.rs: виды «каждым блоком» и лёгкое чтение комиссии) — запросы к узлу. tokio::select! из
//! готовых веток берёт случайную, а голова при блоке 200 мс готова почти всегда: за одно чтение блока сессия разбирала в
//! среднем один лог, остальные копились в канале. Факт журнала: перечитывание по событию шло через 20–175 с после блока
//! события (dex.pool_refresh: hydrex-integral блок 63797090 — в 10:59:09, nami блок 63796775 — в 10:58:26), а
//! «память неверна» (решение 382) у aero-slipstream-base доказывалась по событиям, ещё ждавшим в канале. Теперь перед
//! чтением блока разбираются все сообщения, которые уже были в канале к его началу (не больше их числа — новые идут
//! следующим кругом, голова не голодает): событие ждёт не дольше одного чтения блока. Порядок событий одного пула —
//! прежний (канал один, разбор по порядку); такой порядок «логи, потом голова» и раньше был одним из возможных
//! исходов случайного выбора select!, поэтому смысл обработки не меняется — меняется только задержка. Для всех сетей.
//! Кто вызывает: pools/session.rs (ветки канала и нового блока), pools/session_admit.rs (приём новых пулов).
//! От чего зависит: session.rs (on_log, deep_log), group.rs (Msg), admit.rs (Members), session_lanes.rs, listen.rs.
//! Настройки: нет (через on_log — как раньше).

use std::collections::{HashMap, HashSet};

use alloy::rpc::types::Log;
use alloy_primitives::Address;
use serde_json::value::RawValue;

use crate::core::types::PoolRef;

use super::admit::Members;
use super::group::{Group, Msg};
use super::listen::{End, Pools};
use super::session;
use super::session_lanes::EventLanes;

/// Индекс пулов пачки и адреса контрактов пар Multi (session.rs: group::index, group::multi_sites).
pub type Keys<'a> = (&'a HashMap<PoolRef, usize>, &'a HashSet<Address>);

/// Итог приёма сообщения.
#[derive(Debug, PartialEq, Eq)]
pub enum Took {
    /// Сообщение обработано — сессия идёт дальше.
    Go,
    /// Соединение закрыто (Msg::Closed или канал кончился) — сессия выходит из цикла.
    Closed,
}

/// Разбор лога канала. Ошибки: End — лог не разобран (обрыв сессии, как раньше в session.rs).
pub fn parse(raw: &RawValue) -> Result<Log, End> {
    serde_json::from_str(raw.get()).map_err(|e| End::Broken(format!("лог не разобран: {e}")))
}

/// Одно сообщение канала (см. шапку). Принимает: окружение, пачку, индекс, полосы, `seen` (решение 357 — самый поздний
/// блок принятых логов глубоких пулов), сообщение (None — канал кончился). Возвращает: Go или Closed.
/// Ошибки: End — как у session.rs on_log, лог не разобран.
pub async fn take(
    p: &Pools,
    (g, m): (&mut Group, &mut Members),
    keys: Keys<'_>,
    (lanes, seen): (&mut EventLanes, &mut u64),
    msg: Option<Msg>,
) -> Result<Took, End> {
    let raw = match msg {
        Some(Msg::Log(raw)) => raw,
        Some(Msg::Closed) | None => return Ok(Took::Closed),
    };
    let log = parse(&raw)?;
    take_log(p, (g, m), keys, (lanes, seen), &log, raw).await?;
    Ok(Took::Go)
}

/// Уже разобранный лог (тот же путь, что take). Ошибки: End — как у session.rs on_log.
pub async fn take_log(
    p: &Pools,
    (g, m): (&mut Group, &mut Members),
    keys: Keys<'_>,
    (lanes, seen): (&mut EventLanes, &mut u64),
    log: &Log,
    raw: Box<RawValue>,
) -> Result<(), End> {
    if let Some(b) = log.block_number
        && session::deep_log(m, keys.0, log)
    {
        *seen = (*seen).max(b);
    }
    session::on_log(p, g, m, keys, log, (lanes, raw)).await
}

/// Сообщения, уже лежащие в канале к этому моменту (не больше их числа), — по порядку тем же путём (см. шапку).
/// Возвращает: Closed — среди них было закрытие соединения (остальное после него не разбирается). Ошибки: как у take.
pub async fn drain_queued(
    p: &Pools,
    (g, m): (&mut Group, &mut Members),
    keys: Keys<'_>,
    (lanes, seen): (&mut EventLanes, &mut u64),
) -> Result<Took, End> {
    let n = g.rx.len();
    for _ in 0..n {
        let Ok(msg) = g.rx.try_recv() else {
            break;
        };
        if take(
            p,
            (&mut *g, &mut *m),
            keys,
            (&mut *lanes, &mut *seen),
            Some(msg),
        )
        .await?
            == Took::Closed
        {
            return Ok(Took::Closed);
        }
    }
    Ok(Took::Go)
}
