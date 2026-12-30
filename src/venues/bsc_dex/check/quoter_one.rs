//! Файл: venues/bsc_dex/check/quoter_one.rs
//! Что делает: сверка ОДНОГО пула с квотером и запись итога (вынесено из check/quoter_cycle.rs, решение 261 — файл
//! был больше 200 строк; логика та же): стороны независимо (решение 73), мелкая — без итога, кроме мелкой, которую
//! пропускает сумма пробы (решение 393, quote/side_fit.rs); решение 261 — голова H и
//! пул, прочитанный на ней, один раз на пул (check/quoter_block.rs), пауза и снятие стороны с алертами
//! (check/quoter_pause.rs), «не сверено (блок)» — итог прежний; сравнение памяти с сетью на H — причина в журнал
//! (dex.quoter_memory) и на экран «Глубина», без паузы (check/quoter_memory_note.rs; решение 382 — и полное
//! перечитывание пула, решение 581 — у видов «каждым блоком» только отставание чтения).
//! Сверенные стороны пула — отметкой в реестр (pools/quoter_marks.rs: порядок рёбер графа на пару).
//! Задача settle-base-verify: в пачке (check/quoter_batch.rs) — голова H одна на пачку; доказанный пул (событий после
//! памяти до H нет, вид без изменений состояния и комиссии вне своих событий) сверяется ПО ПАМЯТИ: квотер на H против
//! математики по памяти, без полного чтения; не «прошла» — повтор прежним путём (чтение на H), так что пауза и
//! исключение выносятся только по свежему чтению; «память против сети» — только по свежему чтению.
//! Кто вызывает: check/quoter_cycle.rs.
//! От чего зависит: check/quoter_verify.rs, check/quoter_memory_note.rs, check/quoter_batch.rs, check/quoter_block.rs,
//! check/quoter_pause.rs, check/quoter_side.rs,
//! check/quoter_tally.rs, quote/select.rs (deep_side), pools/depth_book.rs (missing_setting), check/state.rs.
//! Настройки: через вызываемые — dex.quoter_max_diff_pct, dex.quoter_memory_lag_blocks, money.max_per_trade_usd,
//! check.probe_usdt, глубина (dex.depth_band_pct и др.).

use crate::core::types::{PoolRef, Side};
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::quote::select;
use super::quoter_batch::Batch;
use super::quoter_block::Head;
use super::quoter_pause;
use super::quoter_sides::SideCheck;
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
    // Решение 583 (G): DEX выключена на лету (dex.pool_enabled = нет) — квотер не зовётся, итог прежний (pools/dex_off.rs).
    if super::super::pools::dex_off::off(&p.ctx, e.family.id) {
        return Some(p.checks.pool_arc(r).quoter.combined());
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
    // Решение 581 (Г3): пауза, известная до перезапуска, — флаг стороны без нового алерта (check/quoter_known.rs).
    super::quoter_known::seed(p, &e, &mut now);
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
        super::quoter_memory_note::memory(p, &e, h, &mut now).await;
    }
    let res = now.combined();
    // Сверенные стороны (прошла и не на паузе) — отметка по сторонам для отбора рёбер графа (pools/quoter_marks.rs:
    // ранг — глубина сверенных сторон); смена отметки отмечает пул изменённым — пара графа пересобирается.
    // Решение 583 (F): и бит fail — итог Err или пауза (граф не берёт сторону, которую select отверг бы).
    use super::super::pools::quoter_marks::{bit, fail};
    let verified = [Side::Buy, Side::Sell].into_iter().fold(0u8, |m, s| {
        let ok = matches!(now.side(s), Some(Ok(()))) && !now.paused(s);
        let bad = matches!(now.side(s), Some(Err(_))) || now.paused(s);
        m | if ok { bit(s) } else { 0 } | if bad { fail(s) } else { 0 }
    });
    // Решение 750: пока шла сверка, запись сняли или перевернули (pools/market_sides.rs) — это итог других сторон, не пишется.
    let wrote = p.checks.update_pool_if(r, |f| {
        let same = p.reg.entry(r).is_some_and(|x| x.coin == e.coin);
        if same {
            f.quoter = now;
        }
        same
    });
    if !wrote {
        return None;
    }
    // Решение 583 (Н8): новый бит fail — в счётчик всплеска (check/tax_progress.rs, сводка dex.check_progress).
    if verified & !p.reg.verified().get(r) & (fail(Side::Buy) | fail(Side::Sell)) != 0 {
        p.checks.progress().fail_new();
    }
    p.reg.set_verified(r, verified);
    Some(res)
}
