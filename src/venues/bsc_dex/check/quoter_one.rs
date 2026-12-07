//! Файл: venues/bsc_dex/check/quoter_one.rs
//! Что делает: сверка ОДНОГО пула с квотером и запись итога (вынесено из check/quoter_cycle.rs, решение 261 — файл
//! был больше 200 строк; логика та же): стороны независимо (решение 73), мелкая — без итога, кроме мелкой, которую
//! пропускает сумма пробы (решение 393, quote/side_fit.rs); решение 261 — голова H и
//! пул, прочитанный на ней, один раз на пул (check/quoter_block.rs), пауза и снятие стороны с алертами
//! (check/quoter_pause.rs), «не сверено (блок)» — итог прежний; сравнение памяти с сетью на H (memory) — причина в
//! журнал (dex.quoter_memory) и на экран «Глубина», без паузы; решение 382 — и полное перечитывание пула
//! (check/quoter_memory_fix.rs).
//! Сверенные стороны пула — отметкой в реестр (pools/quoter_marks.rs: порядок рёбер графа на пару).
//! Задача settle-base-verify: в пачке (check/quoter_batch.rs) — голова H одна на пачку; доказанный пул (событий после
//! памяти до H нет, вид без изменений состояния и комиссии вне своих событий) сверяется ПО ПАМЯТИ: квотер на H против
//! математики по памяти, без полного чтения; не «прошла» — повтор прежним путём (чтение на H), так что пауза и
//! исключение выносятся только по свежему чтению; «память против сети» — только по свежему чтению.
//! Кто вызывает: check/quoter_cycle.rs.
//! От чего зависит: check/quoter_verify.rs, check/quoter_batch.rs, check/quoter_block.rs, check/quoter_pause.rs, check/quoter_side.rs,
//! check/quoter_tally.rs, quote/select.rs (deep_side), pools/depth_book.rs (missing_setting), check/state.rs.
//! Настройки: через вызываемые — dex.quoter_max_diff_pct, dex.quoter_memory_lag_blocks, money.max_per_trade_usd,
//! check.probe_usdt, глубина (dex.depth_band_pct и др.).

use crate::core::types::{PoolRef, Side};
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::pools::progress::reason_key;
use super::super::pools::registry::Entry;
use super::super::quote::select;
use super::quoter_batch::Batch;
use super::quoter_block::{self, Head};
use super::quoter_pause;
use super::quoter_sides::{QuoterSides, SideCheck};
use super::quoter_tally::Tally;
use super::quoter_verify::{Verdict, usdt_decimals, verify};

/// Сверка одного пула и запись итога. Мелкий пул — итога нет (None), без журнала. До сводки первого прохода итог
/// идёт в неё (`first`), журнал по пулу — только после. Возвращает: была ли проверка (пула нет или он недостоверен —
/// false: пул не отмечается проверенным и сверится, как только станет достоверным, check/fresh.rs). Ошибок нет.
pub async fn one(p: &Pools, r: &PoolRef, first: &mut Option<Tally>) -> bool {
    match run_one(p, r, first.is_some(), None).await {
        None => false,
        Some(res) => {
            if let Some(t) = first {
                t.set(r, res);
            }
            true
        }
    }
}

/// То же, что one, без доступа к сводке (задача settle-base-quoter2: несколько пулов сверяются одновременно —
/// check/quoter_cycle.rs, dex.quoter_parallel): `tally` — идёт ли ещё первый проход (журнал по пулу — только после него).
/// Возвращает: None — проверки не было (как one = false); Some(сводный итог пула для сводки первого прохода). Ошибок нет.
/// Задача settle-base-verify: `batch` — голова пачки и доказательство памяти (check/quoter_batch.rs); None — своя
/// голова, как раньше.
pub async fn run_one(
    p: &Pools,
    r: &PoolRef,
    tally: bool,
    batch: Option<&Batch>,
) -> Option<SideCheck> {
    // Данные пулов отстают (лента догоняет, решение 72) — вердикта нет: пул не отмечен проверенным, сверится после
    // снятия отметки (она будит циклы сигналом «пул готов»).
    if p.lag.busy() {
        return None;
    }
    let e = p.reg.get(r)?;
    if !e.valid {
        return None;
    }
    let dec = usdt_decimals(p).await;
    // Решение 261: голова H и пул, прочитанный на ней, — один раз на пул, лениво (первая глубокая сторона с заданными
    // настройками, check/quoter_verify.rs).
    let mut head = None;
    // Задача settle-base-verify: пул доказан (событий после памяти до H нет, вид — белый список quoter_batch.rs) —
    // математика по памяти против квотера на H; принимается только «прошла», иначе — повтор полным чтением на том же H.
    let at = batch.map(|b| b.head);
    let mut by_memory = false;
    if let Some(b) = batch.filter(|b| b.memory(&e)) {
        head = Some(Head::Ready {
            block: b.head,
            entry: Box::new(e.clone()),
        });
        by_memory = true;
    }
    // Решение 335 (ревью Н4): перемер влияния крючка на блоке H — один на пул (check/quoter_reprobe.rs).
    let mut reprobed = None;
    // Стороны — независимо (решение 73): сторона сверяется, когда она глубокая; мелкая — без итога, другая не меняется.
    let mut now = p.checks.pool(r).quoter;
    for side in [Side::Buy, Side::Sell] {
        let deep = match &dec {
            Ok(dec) => select::deep_side(
                &p.ctx,
                &p.reg,
                &p.tokens,
                &e,
                *dec,
                select::Need::Side(side),
            )
            .map(|shallow| (shallow, *dec)),
            Err(why) => Err(why.clone()),
        };
        let prev = now.side(side).clone();
        // Итог и имя незаданной настройки — из ошибки там, где она возникла (решение 75): по нему сторона
        // перепроверяется при задании именно этой настройки. Глубина — её настройки (pools/depth_book.rs).
        // Решение 393 (t178): мелкая сторона сверяется, если её пропускает сумма пробы (quote/side_fit.rs) и пул не
        // спит — она идёт в котировку (quote/select.rs), сверка с квотером ей обязательна.
        // Аудит 28.11.2026, п. 8: мелкая сторона без сверки — с причиной в заметке стороны (экран «Монеты», котировка
        // quote/select.rs), а не молча.
        let skip = match &deep {
            Ok((Some(why), dec)) => super::quoter_side::shallow_skip(p, &e, *dec, side, why),
            _ => None,
        };
        let v = match deep {
            Ok((_, _)) if skip.is_some() => {
                now.set(side, None);
                now.set_wait(side, None);
                now.set_note(side, skip);
                continue;
            }
            Ok((_, dec)) => {
                let v = verify(p, &e, (&mut head, &mut reprobed, at), dec, side).await;
                if by_memory && !matches!(v, Verdict::Ok { .. }) {
                    // Не «прошла» по памяти — прежний путь: полное чтение пула на том же H и сверка заново.
                    by_memory = false;
                    head = None;
                    Box::pin(verify(p, &e, (&mut head, &mut reprobed, at), dec, side)).await
                } else {
                    v
                }
            }
            Err(why) => Verdict::Fail((
                why,
                super::super::pools::depth_book::missing_setting(&p.ctx),
            )),
        };
        // Решение 261: пауза по расхождению на одном блоке, снятие — прошедшей сверкой; «не сверено (блок)» — итог прежний.
        let change = quoter_pause::apply(&mut now, side, &v);
        if let Verdict::NoBlock(why) = &v {
            let msg = format!(
                "{} {} ({}): {why}",
                e.family.title,
                e.ticker,
                quoter_pause::side_name(side)
            );
            p.signals.once(&p.ctx, Level::Info, "dex.quoter", msg).await;
        }
        match change {
            Some(c) => quoter_pause::alert(p, &e, side, &v, c).await,
            None => {
                if !tally
                    && let Some(res) = now.side(side)
                    && super::quoter_side::changed(prev.as_ref(), res)
                {
                    super::quoter_side::log_change(p, &e, side, res).await;
                }
            }
        }
    }
    // Решение 261: память против сети на H — отдельная причина в журнал и на экран, без паузы и без алерта.
    // Память против сети — только по настоящему чтению на H (по памяти сравнивать не с чем).
    if let Some(h) = head.as_ref().filter(|_| !by_memory) {
        memory(p, &e, h, &mut now).await;
    }
    let res = now.combined();
    // Сверенные стороны (прошла и не на паузе) — отметка по сторонам для отбора рёбер графа (pools/quoter_marks.rs:
    // ранг — глубина сверенных сторон); смена отметки отмечает пул изменённым — пара графа пересобирается.
    let verified = [Side::Buy, Side::Sell]
        .into_iter()
        .filter(|s| matches!(now.side(*s), Some(Ok(()))) && !now.paused(*s))
        .fold(0u8, |m, s| m | super::super::pools::quoter_marks::bit(s));
    p.checks.update_pool(r, |f| f.quoter = now);
    p.reg.set_verified(r, verified);
    Some(res)
}

/// Сравнение памяти с сетью на H (check/quoter_block.rs memory_note) → заметка пула и запись в журнал при смене
/// (появилась, сменился вид причины, ушла). Принимает: пулы, запись из памяти, голову, сверку сторон. Ошибок нет.
async fn memory(p: &Pools, e: &Entry, h: &Head, now: &mut QuoterSides) {
    // Пул на H не прочитан — сравнивать не с чем, прежняя заметка остаётся. Настройка не задана — сравнение не
    // выполняется, заметки нет (без записи в журнал).
    let Head::Ready { block, entry } = h else {
        return;
    };
    if p.ctx.int(quoter_block::MEMORY_LAG).is_err() {
        now.memory = None;
        return;
    }
    let note = quoter_block::memory_note(&p.ctx, e, h);
    // Решение 382: «память отстаёт» — пул на полное чтение, только если ошибка доказана на блоке памяти
    // (check/quoter_memory_fix.rs, ревью Б1).
    if note.is_some() {
        super::quoter_memory_fix::on_lag(p, e, *block, entry);
    }
    let changed = match (&now.memory, &note) {
        (None, None) => false,
        (Some(a), Some(b)) => reason_key(a) != reason_key(b),
        _ => true,
    };
    if changed {
        let (level, text) = match &note {
            Some(n) => (Level::Warn, format!("{} {}: {n}", e.family.title, e.ticker)),
            None => (
                Level::Info,
                format!("{} {}: память снова равна сети", e.family.title, e.ticker),
            ),
        };
        let data = serde_json::json!({
            "pool": e.pool.reference,
            "memory_block": e.synced_block,
            "head_block": block,
        });
        p.ctx
            .log(level, "dex.quoter_memory", text, Some(data))
            .await;
    }
    now.memory = note;
}
