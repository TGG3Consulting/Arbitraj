//! Файл: venues/bsc_dex/pools/universe_asleep.rs
//! Что делает: решение 669 — спящий пул вселенной не спит бесконечно. Будило его только добавление ликвидности: пул, куда деньги
//! пришли обменом или чья монета подорожала, не просыпался. Служба по кругу перечитывает деньги спящих пачками Multicall3:
//! - не подключённые (ниже порога предотбора, uni_sleep) — прежний предотбор (universe_screen.rs); прошёл — в канал найденного,
//!   дальше как разбуженный событием: предотбор ещё раз, проверка, подключение (universe_live.rs);
//! - подключённые, но слушаемые только по добавлению ликвидности — universe_thin.rs;
//! - перед кругом курсы монет обновляются по графу вселенной (universe_fresh.rs): раньше курс жил до пула ещё денежнее.
//!
//! Темп: чтения распределены ровно по сроку круга, круг не короче срока. Место — в очереди волн (темп dex_dex.universe_rps) последним:
//! пока там кто-то ждёт, перепроверка стоит (service_pace.rs last); круг не начинается, пока идёт проход волн; рынку служба
//! уступает, как всегда. У очереди пробуждений и подключений мест не берёт. Сбой узла пропускает пачку до следующего круга.
//! Начало круга по uni_sleep — случайное: частые перезапуски не оставят хвост списка без перепроверки.
//! Итог — UniStatus.recheck (экран вселенной) и строка журнала dex.universe на круг.
//!
//! Кто вызывает: pools/universe_rise.rs. От чего зависит: ctx.rs, parts_universe.rs, storage/universe_db.rs, node/service_pace.rs,
//! pools/{universe_screen, universe_store, universe_thin, universe_fresh, universe_asleep_lap}.rs.
//! Настройки: dex_dex.asleep_recheck_s [площадка DEX] — не задана: перепроверки нет, как раньше.

use std::convert::Infallible;
use std::time::Duration;

use alloy_primitives::Address;
use serde_json::json;
use tokio::sync::mpsc;

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::service_pace;
use super::super::parts::Parts;
use super::super::parts_universe::Universe;
use super::universe::KIND;
use super::universe_asleep_lap::Lap;
use super::universe_store::{SLEEP, UniPool, db, internal};
use super::{universe_fresh, universe_screen, universe_thin};

/// Срок круга, секунды.
pub const EVERY: &str = "dex_dex.asleep_recheck_s";
/// Срок круга. None — не задан (перепроверки нет). Ошибок нет.
pub fn every(ctx: &Ctx) -> Option<Duration> {
    ctx.int(EVERY).ok().filter(|n| *n > 0).map(Duration::from_secs)
}

/// Ветвь службы (см. шапку); смена срока начинает круг заново. Принимает: состояние адаптера, окружение службы (очередь волн),
/// вселенную, Multicall3 и пачку, канал найденного. Не кончается; ошибок нет.
pub async fn run(p: &Parts, ctx: &Ctx, u: &Universe, at: (Address, usize), tx: &mpsc::Sender<Vec<UniPool>>) -> Infallible {
    let mut seen = universe_thin::Seen::default();
    loop {
        // Подписка — до чтения срока.
        let mut w = ctx.watch(vec![EVERY.into()]);
        let work = async {
            match every(ctx) {
                Some(t) => service_pace::last(round(p, (ctx, u, at), tx, t, &mut seen)).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = work => {}
            c = w.next() => if c.is_none() {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// Круг (см. шапку). Ошибок нет.
async fn round(
    p: &Parts,
    (ctx, u, at): (&Ctx, &Universe, (Address, usize)),
    tx: &mpsc::Sender<Vec<UniPool>>,
    every: Duration,
    seen: &mut universe_thin::Seen,
) {
    drop(u.turn.lock().await); // Проход волн — вперёд: от него и курсы хабов.
    universe_fresh::renew(p, u).await;
    let thin = universe_thin::list(u);
    let asleep = match count(ctx).await {
        Ok(n) => n,
        Err(e) => {
            ctx.log(Level::Warn, KIND, e.message, None).await;
            0
        }
    };
    let thin_n = thin.len();
    let mut lap = Lap::new((ctx, u, at), every, asleep + thin_n);
    lap.risen.turn(&thin);
    u.note(|s| (s.recheck.asleep, s.recheck.thin, s.recheck.read) = (asleep, thin_n, 0));
    let before = u.status().recheck.woken;
    sleepers(&mut lap, tx).await;
    universe_thin::pass(&mut lap, thin, seen).await;
    lap.risen.announce();
    let took = lap.from().elapsed().as_secs();
    let done = lap.done();
    u.note(|s| (s.recheck.read, s.recheck.lap_read, s.recheck.lap_s) = (done, done, Some(took)));
    let (woken, thin_woken) = (u.status().recheck.woken - before, lap.risen.woken());
    let mut text = format!(
        "вселенная DEX ↔ DEX, перепроверка спящих: круг за {took} с при сроке {} с; перечитано пулов {} (не подключено {asleep}, \
         подключено и спит {thin_n}); не подключённых прошло порог {woken}; подключённых разбужено с запуска {thin_woken}",
        every.as_secs(),
        lap.done()
    );
    if let (n, Some(why)) = lap.failed() {
        text.push_str(&format!("; пачек не прочитано {n}, первая: {why}"));
    }
    let data = json!({
        "asleep": asleep, "thin": thin_n, "read": lap.done(), "woken": woken, "woken_thin": thin_woken, "lap_s": took,
        "failed": lap.failed().0,
    });
    ctx.log(Level::Info, KIND, text, Some(data)).await;
    lap.finish().await;
}

/// Сколько адресов спит в базе. Ошибки: Internal — база.
async fn count(ctx: &Ctx) -> GatewayResult<usize> {
    db(ctx)?.count(ctx.place.id, SLEEP).await.map_err(|e| internal(ctx, SLEEP, e))
}

/// Не подключённые: предотбор по кругу списка от случайного места; прошедшие — в канал найденного. Ошибок нет.
async fn sleepers(lap: &mut Lap<'_>, tx: &mpsc::Sender<Vec<UniPool>>) {
    // Курсы круга — своя копия: перепроверка не занимает мест мелких пулов пары (universe_small.rs) до подключения.
    let prices = lap.u.prices.copy();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let start = format!("0x{:03x}", nanos / 1000 % 0x1000);
    for (from, to) in [(start.clone(), None), (String::new(), Some(start))] {
        let mut after = from;
        loop {
            let (last, rows, pools) = match page(lap, &after, to.as_deref()).await {
                Ok(x) => x,
                Err(e) => {
                    lap.fail(&e);
                    break;
                }
            };
            let Some(last) = last else { break };
            after = last;
            for part in pools.chunks(lap.step()) {
                let of = (&lap.u.tokens, &lap.u.reg);
                match universe_screen::screen(lap.ctx, lap.at.0, lap.at.1, of, &prices, part.to_vec()).await {
                    Ok(v) if v.on.is_empty() => {}
                    Ok(v) => {
                        lap.u.note(|s| s.recheck.woken += v.on.len());
                        let _ = tx.send(v.on.into_iter().map(|x| x.0).collect()).await;
                    }
                    Err(e) => lap.fail(&e),
                }
            }
            lap.read(rows).await;
        }
    }
}

/// Спящие после ключа `after` до `to`, не больше `n` записей. Возвращает: последний ключ (None — конец), сколько адресов спит и их
/// пулы (пары одного адреса вместе); снятые из спящих — пропущены, неразбираемая запись — в счёт сбоев. Ошибки: Internal — база.
async fn page(lap: &mut Lap<'_>, after: &str, to: Option<&str>) -> GatewayResult<(Option<String>, usize, Vec<UniPool>)> {
    let (ctx, n) = (lap.ctx, lap.step());
    let mut rows = db(ctx)?.page(ctx.place.id, SLEEP, after, n).await.map_err(|e| internal(ctx, SLEEP, e))?;
    rows.retain(|(k, _)| to.is_none_or(|to| k.as_str() <= to));
    let last = rows.last().map(|x| x.0.clone());
    let (mut addresses, mut out) = (0, Vec::with_capacity(rows.len()));
    for (k, body) in rows {
        match serde_json::from_str::<Vec<UniPool>>(&body) {
            Ok(list) => {
                addresses += usize::from(!list.is_empty());
                out.extend(list);
            }
            Err(e) => lap.fail(&internal(ctx, &k, e)),
        }
    }
    Ok((last, addresses, out))
}
