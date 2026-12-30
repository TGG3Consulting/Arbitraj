//! Файл: core/candidates.rs
//! Что делает: отдельная очередь тяжёлого расчёта (ТЗ: «шаг 4 идёт отдельной очередью и только по
//! прошедшим фильтр»). Расчёты идут ПАРАЛЛЕЛЬНО — на каждый кандидат свой (решение 88): тяжёлый счёт в памяти не
//! нагружает узел (цена газа — общий кэш на блок gas.rs, пулы из стрима), поэтому ни один расчёт не ждёт другого;
//! предел одновременных — profit.calc_concurrency (0 / не задана — без предела, достигнут — направление снимается из
//! очереди и встанет снова на следующем тике), общий срок одного расчёта — profit.calc_timeout_ms (не даёт зависнуть на
//! медленном узле, отмена decide безопасна — блокировки через await не держатся; не задан — без срока).
//! Кандидат от signal.rs попадает в очередь один раз, пока не посчитан; расчёт —
//! profit.rs, класс Trade, как всегда (эпизоды на торговый путь не влияют, решение 74). Режим (сухой / обычный)
//! фиксируется один раз на расчёт и передаётся явно (dry.rs). Итог — на «Живой экран» (событие candidate, у прошедшего —
//! метка «сухой»); прошедший — на исполнение (executor.rs; в сухом режиме — нет), в эпизод (episode_run.rs — только
//! память и сообщение), карточка сигнала — отдельной задачей (card_job.rs), очередь её не ждёт; отказ — в журнал с
//! причиной (повтор того же вида причины — счётчиком в той же строке, решение 155) и закрывает эпизод направления. Окно монеты (решение 125,
//! window_run.rs): прошедший открывает его или входит в него ДО исполнителя; отказ — «направление не проходит».
//! Журнал и Telegram deal.candidate: эпизоды ведутся — при открытии эпизода (episode_notify.rs); не ведутся — на каждый
//! прошедший, в сухом режиме — один раз, пока направление проходит (inner.dry_told).
//! Решение 129: каждый расчёт замеряется по этапам (calc_timing.rs: очередь до старта, этапы и части, запросы к узлу и
//! агрегатору) — поле `timing` строки «Кандидатов»; отказ по сроку называет этап, на котором расчёт стоит (calc_report.rs),
//! повтор той же причины в журнал не пишется по ключу без чисел.
//! Решение 155: core.candidate_rejected — одна строка на смену вида причины по направлению (числа в сравнение не входят),
//! повторы — счётчиком и временем последнего в той же строке (reject_log.rs, частота обновления journal.repeat_flush_ms;
//! не задана — прежний режим, строка на каждый отказ с другим текстом); прошёл — строка закрывается итоговым счётчиком.
//! Решение 147: исполнитель отказал на входе (направление не торгуемо, по монете занято) — точная причина в поле
//! `start` строки «Кандидатов», в тексте карточки (журнал/Telegram deal.candidate) и в журнале core.start_refused
//! (Warn; задача t165 — тем же механизмом повторов, что core.precheck: счётчик и время последнего повтора в той же
//! строке, сделка запущена — строка закрывается; start_note.rs). Итог старта (запущена / сухой / отказ) — всегда в
//! записи core.candidate под карточкой (start_note::note; при эпизодах — через EpMsg::Record).
//! Решение 267: монета занята сделкой — при window.busy_calc = да вместо молчаливого выхода enqueue ставит теневой
//! расчёт (busy_calc.rs: только наблюдение — ни исполнителя, ни окна, ни эпизода, ни строки «Кандидатов», ни журнала
//! отказов); его очередь разбирает run после очереди кандидатов. Выключено / не задано — как раньше.
//! Решение 141: прошедший без запущенной сделки и отклонённый с расчётом — в фоновый расчёт «без потолка»
//! (uncapped_entry.rs, очередь не ждёт); прежний итог «без потолка» в строке остаётся до нового.
//! Решение 334 (задача t155): кандидат не пропадает молча — очередь полна или достигнут предел: profit.calc_wait_ms
//! задана — ждёт места не дольше неё (cand_wait.rs; ждущие стартуют первыми, по порядку, раньше теневых); не задана —
//! как раньше снимается, но со счётом и записью журнала core.candidate_lost.
//! Решение 372: в начале расчёта — отсев по доказанной границе прибыли (sieve_gate.rs, только память): отсечён — строка с
//! причиной и числами (sieve_log.rs, при записи журнала — решение 386), расчёта нет; иначе расчёт как раньше. Решение 377:
//! доля sieve.audit_share отсечённых — контрольный обычный расчёт на том же месте (Background, метка audit).
//! Решение 582: предел одновременных (cap, full) и счёт расчётов для сторожа расчётов — core/cand_cap.rs.
//! Кто вызывает: core/tick.rs (enqueue), core/engine.rs (задача run), тесты (accepted).
//! От чего зависит: engine.rs, profit.rs, dry.rs, executor.rs, card_job.rs, episode_run.rs, view.rs, calc_timing.rs,
//! calc_report.rs, reject_log.rs, reject_shape.rs, gateway/calc_meter.rs, busy_calc.rs (решение 267), cand_wait.rs (334),
//! cand_signal_note.rs (решение 359: сигнал и возраст цен — в data записи отказа), signal_rec.rs (этап 3 полного цикла:
//! каждое решение — запись журнала сигналов без свёртки, только постановка в очередь).
//! Настройки: через profit.rs, dry.rs, card.rs, episode_cfg.rs; journal.repeat_flush_ms (решение 155);
//! profit.calc_concurrency, profit.calc_wait_ms (решение 334), log.events_lost_interval_s (cand_wait.rs).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::core::types::Direction;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::{calc_report, size_loss_run, size_topup};
// Решение 582: cap и full — core/cand_cap.rs (там же счёт расчётов для сторожа).
use super::cand_cap::{cap, full};
use super::calc_timing::{self, Timing};
use super::cand_wait::{self, Why};
use super::card_job::{Job, submit};
use super::costs::Calc;
use super::dry::Mode;
use super::engine::{Core, lk};
use super::episode_run::Accepted;
use super::executor::Start;
use super::profit::Verdict;
use super::reject_log::Note;
use super::reject_shape;
use super::view::CoreEvent;
use crate::gateway::calc_meter;
use crate::gateway::quote_purpose::{self, Purpose};
use crate::gateway::urgency::{self, Urgency};

/// Ставит направление в очередь расчёта (если его там ещё нет). Очередь полна — решение 334 (cand_wait.rs):
/// profit.calc_wait_ms задана — ждёт места в памяти ядра; не задана — пропуск (следующий тик поставит снова) со счётом и
/// записью журнала core.candidate_lost. Ошибок нет.
pub fn enqueue(core: &Core, d: &Direction) {
    // По монете уже идёт сделка — новый расчёт не нужен (решение 118, Я-2: одна сделка на монету). Решение 394 (t179):
    // докупка (exec.top_up = да) — расчёт нужен направлению идущей группы (coin_ride.rs blocks_new).
    if super::coin_ride::blocks_new(core, d) {
        // Решение 267: включён замер window.busy_calc — теневой расчёт (только наблюдение, своя очередь); выключен
        // или не задан — одно чтение настройки и тот же молчаливый выход.
        super::busy_calc::enqueue(core, d);
        return;
    }
    if !lk(&core.inner.queued).insert(d.clone()) {
        return;
    }
    let now = Instant::now();
    super::window_queue_trace::queued(core, d);
    match core.inner.cand_tx.try_send((d.clone(), now)) {
        Ok(()) => {}
        // Решение 334: очередь полна — ждать места (profit.calc_wait_ms) или потеря со счётом; не молча.
        Err(mpsc::error::TrySendError::Full(_)) => match cand_wait::wait_for(core) {
            Some(w) => core.inner.cand_wait.park(d.clone(), now, w),
            None => cand_wait::lost(core, d, Why::Full),
        },
        Err(mpsc::error::TrySendError::Closed(_)) => {
            lk(&core.inner.queued).remove(d);
        }
    }
}

/// Задача очереди: раздаёт расчёты параллельно — на каждый кандидат свой расчёт (решение 88), ни один не ждёт другого.
/// Предел одновременных расчётов — profit.calc_concurrency (0 или не задана — без предела); достигнут — решение 334
/// (cand_wait.rs): profit.calc_wait_ms задана — кандидат ждёт места (ждущие стартуют первыми, по порядку); не задана —
/// снимается из очереди со счётом и записью журнала, следующий тик поставит снова. Работает, пока жив канал.
/// Решение 267: та же задача разбирает очередь теневых расчётов занятых монет (busy_calc.rs Shadows) — под тем же
/// пределом и только когда очередь кандидатов пуста; условие допуска кандидата прежнее (теневые в inflight не входят).
pub async fn run(core: Core, mut rx: mpsc::Receiver<(Direction, Instant)>) {
    let inflight = core.inner.cand_wait.running.clone();
    // Решение 267: теневые расчёты занятых монет — своя очередь; берётся, только когда очередь кандидатов пуста
    // (biased: кандидат всегда первый). Замер выключен — очередь теневых пуста всегда.
    let mut shadows = super::busy_calc::Shadows::take(&core);
    let wait = &core.inner.cand_wait;
    // Ревью 333, Н6: смена profit.calc_concurrency будит ждущих (слушается, только пока ждущие есть).
    let mut changes = Some(core.inner.deps.settings.subscribe());
    loop {
        // Решение 334: ждущие места кандидаты — первыми, пока место есть (ждущих нет — одно чтение пустой очереди).
        if !wait.is_empty() && !full(&core, &inflight) {
            if let Some((d, at)) = wait.pop(&core) {
                start(&core, &inflight, &mut shadows, d, at);
            }
            continue;
        }
        // Ревью 333, Н5: ждущий без срока (огромная profit.calc_wait_ms) — ждущие есть, а срока нет.
        let parked = !wait.is_empty();
        let due = wait.next_due();
        let (d, at) = tokio::select! {
            biased;
            // Место освободилось (или поставлен ждущий) — снова к ждущим.
            _ = wait.free.notified(), if parked => continue,
            // Ревью 333, Н6: предел сменился — снова к ждущим (поднятый предел пускает их сразу).
            _ = cand_wait::cap_changed(&mut changes), if parked => continue,
            // Срок ждущего вышел — потеря со счётом, направление снимается из очереди.
            _ = tokio::time::sleep_until(due.unwrap_or_else(Instant::now).into()), if due.is_some() => {
                wait.expire(&core);
                continue;
            }
            m = rx.recv() => match m {
                Some(m) => m,
                None => return,
            },
            s = shadows.recv(), if !parked => {
                shadows.start(&core, s, inflight.load(Ordering::Acquire));
                continue;
            }
        };
        if full(&core, &inflight) {
            // Предел одновременных расчётов достигнут (решение 334): ждать места или потеря со счётом — не молча.
            match cand_wait::wait_for(&core) {
                Some(w) => wait.park(d, at, w),
                None => cand_wait::lost(&core, &d, Why::Cap),
            }
            continue;
        }
        start(&core, &inflight, &mut shadows, d, at);
    }
}

/// Запускает расчёт кандидата своей задачей; конец расчёта — толчок ждущим (решение 334). Принимает: ядро, счётчик
/// идущих, теневые расчёты, направление, момент постановки в очередь. Ошибок нет.
fn start(
    core: &Core,
    inflight: &Arc<AtomicUsize>,
    shadows: &mut super::busy_calc::Shadows,
    d: Direction,
    at: Instant,
) {
    inflight.fetch_add(1, Ordering::AcqRel);
    // Решение 267: кандидат занял место — лишний теневой расчёт снимается (теневых нет — ничего).
    shadows.give_way(cap(core), inflight.load(Ordering::Acquire));
    let core = core.clone();
    let inflight = inflight.clone();
    // Свой расчёт на каждый кандидат: тяжёлый счёт (в памяти) идёт параллельно, узел не нагружается
    // (цена газа — общий кэш на блок, пулы из стрима). Класс Trade ставится внутри задачи (task_local не наследуется).
    tokio::spawn(async move {
        // 602 (t159): верх прибыли — своей задачей после ответа; сторож расчётов (582) считает только сам расчёт.
        super::size_seed::after(&core, &d, super::cand_cap::counted(calc_one(&core, &d, at))).await;
        lk(&core.inner.queued).remove(&d);
        inflight.fetch_sub(1, Ordering::AcqRel);
        // Решение 334: место освободилось — задача очереди проверит ждущих (ждущих нет — толчок ничего не меняет).
        core.inner.cand_wait.free.notify_one();
    });
}

/// Один расчёт кандидата. Режим и общий срок фиксируются на расчёт. Срок profit.calc_timeout_ms не даёт расчёту
/// зависнуть (отмена decide безопасна — блокировки через await не держатся); не задан — без срока. Замер этапов —
/// решение 129. Принимает: ядро, направление, момент постановки в очередь. Ошибок нет — итог в «Кандидаты» и журнал.
async fn calc_one(core: &Core, d: &Direction, queued_at: Instant) {
    // Режим — один раз на расчёт: бюджет считается в нём же, решение по исполнителю — тоже (решение 74).
    let observed = super::window_queue_trace::started(core, d);
    let mode = super::dry::mode(&core.inner.deps.settings);
    // Решения 372, 377: отсев по доказанной границе прибыли (sieve_gate.rs) — до тяжёлого расчёта, только память.
    // Отсечён — журнал; строка и эпизод — при записи журнала (решение 386), расчёта нет; доля sieve.audit_share отсечённых —
    // контрольный обычный расчёт ниже (класс Background, метка audit); иначе расчёт как раньше, с готовым контекстом.
    let (pre, audit) = match Box::pin(super::sieve_gate::run(core, d, &mode)).await {
        super::sieve_gate::Gate::Done => {
            if observed.is_some() {
                super::window_queue_trace::result(core, d, observed, "sieve", None);
            }
            return;
        }
        super::sieve_gate::Gate::Calc { cx, audit } => (cx, audit),
    };
    let (class, purpose) = if audit {
        (Urgency::Background, Purpose::Audit)
    } else {
        (Urgency::Trade, Purpose::Size)
    };
    let t = Timing::new(queued_at);
    // Решение 359: сигнал на начало расчёта — в запись отказа (только журнал).
    let sig = super::cand_signal_note::start(core, d);
    // Решение 345 (ревью t159 Б2): начало общего срока profit.calc_timeout_ms — от него мягкий срок подбора.
    let from = Instant::now();
    // Расчёт кандидата — путь сделки: котировки площадок идут классом Trade (gateway/urgency.rs, решение 61).
    let work = urgency::scope(
        class,
        calc_meter::scope(
            t.meter.clone(),
            // Решение 348: назначение «подбор» (контроль отсева — «audit») — замер «кто вызвал котировку» (на расчёт
            // не влияет). Решение 345 — мягкий срок подбора от `from`; отсев (решение 372) отдаёт готовый контекст `pre`.
            calc_timing::scope(
                t.clone(),
                quote_purpose::scope(
                    purpose,
                    size_loss_run::watch(core, d, size_topup::decide(core, d, &mode, pre, from)),
                ),
            ),
        ),
    );
    // Ключ повтора причины в журнале: у отказа по сроку — без чисел замера (иначе каждый повтор — новая строка).
    let mut key = None;
    let limit = core
        .inner
        .deps
        .settings
        .integer("profit.calc_timeout_ms", At::default())
        .ok()
        .filter(|ms| *ms > 0);
    // Общий срок V3 отсчитывается один раз от начала расчёта торгового сигнала.
    let deadline = limit
        .filter(|_| !audit && matches!(mode, Mode::Live))
        .and_then(|ms| from.checked_add(Duration::from_millis(ms)));
    let work = super::final_depth::before_order(deadline, Box::pin(work));
    let end = limit
        .and_then(|ms| from.checked_add(Duration::from_millis(ms)))
        .map(Into::into);
    let work = crate::gateway::quote_stage::with_calc_deadline(end, work);
    let (verdict, remaining_depth) = match limit {
        Some(ms) => match timeout(Duration::from_millis(ms), work).await {
            Ok(v) => v,
            Err(_) => {
                // Решение 129: причина называет этап, на котором расчёт стоит, и сколько длились прошедшие.
                let (reason, k) = calc_report::timeout_reason(ms, &calc_report::report(&t));
                key = Some(k);
                (Verdict::Reject { reason, best: None }, None)
            }
        },
        None => work.await,
    };
    let timing = serde_json::to_value(calc_report::report(&t)).unwrap_or_default();
    match verdict {
        Verdict::Accept(calc) => {
            if observed.is_some() {
                super::window_queue_trace::result(
                    core,
                    d,
                    observed,
                    "accept",
                    Some(calc.profit_usd),
                );
            }
            // Решение 377: контроль отсева принял отсечённого — сверка границы и запись (sieve_audit.rs); сам кандидат —
            // обычным путём принятого.
            if audit {
                Box::pin(super::sieve_audit::accepted(core, d, &calc)).await;
            }
            accepted_timed(core, d, calc, &mode, timing, remaining_depth).await
        }
        Verdict::Reject { reason, best } => {
            if observed.is_some() {
                super::window_queue_trace::result(
                    core,
                    d,
                    observed,
                    &reason,
                    best.as_ref().map(|c| c.profit_usd),
                );
            }
            let row = json!({ "direction": d, "verdict": Verdict::Reject { reason: reason.clone(), best: best.clone() }, "at": chrono::Utc::now(), "timing": timing });
            publish(core, d, row);
            // Решение 141: отказ с расчётом — фоновый расчёт «без потолка» (путь не ждёт).
            if let Some(b) = &best {
                super::uncapped_entry::cand(core, d, b, Some(&reason), &mode);
            }
            // Направление перестало проходить — эпизод закрывается с этой причиной (решение 74).
            super::episode_run::failed(core, d, &reason);
            // Решение 155: одна строка журнала на смену вида причины (без чисел), повторы — счётчиком в ней же.
            let exact = key.unwrap_or_else(|| reason.clone());
            let pair = format!("{} {} → {}", d.asset.ticker, d.buy_on.0, d.sell_on.0);
            let note = Note {
                level: Level::Info,
                kind: "core.candidate_rejected",
                venue: Some(&d.buy_on.0),
                shape: reject_shape::shape(&exact),
                exact,
                message: format!("{pair}: отказ — {reason}"),
                data: super::cand_signal_note::data(best.as_ref(), &sig),
            };
            let deps = &core.inner.deps;
            let noted = core
                .inner
                .last_reject
                .note(&deps.journal, &reject_key(d), note, flush_every(core))
                .await;
            if !matches!(noted, super::reject_log::Noted::Held)
                && let Some(plan) = &best
                && let Some(check) = &plan.sigma_check
            {
                check.enqueue_candidate(core, plan.at, "candidate_rejected");
            }
            // Этап 3 полного цикла: отказ — запись журнала сигналов без свёртки (signal_rec.rs: только постановка в
            // очередь перемещением; сериализация — в потоке записи).
            super::signal_rec::calc(core, d.clone(), Some(reason), best, None, audit);
        }
    }
}

/// Что делает: прошедший кандидат (см. шапку). Обычный режим — сразу исполнитель; сухой (режим расчёта) — исполнитель
/// не вызывается. Затем строка «Кандидатов», эпизод (память и сообщение), карточка — отдельной задачей.
/// Принимает: ядро, направление, расчёт, режим, в котором он посчитан. Ошибок нет. Без замера этапов (тесты).
pub async fn accepted(core: &Core, d: &Direction, calc: Calc, mode: &Mode) {
    accepted_timed(core, d, calc, mode, serde_json::Value::Null, None).await
}

/// То же с замером этапов расчёта (решение 129) — поле `timing` строки. Ошибок нет.
async fn accepted_timed(
    core: &Core,
    d: &Direction,
    calc: Calc,
    mode: &Mode,
    timing: serde_json::Value,
    remaining_depth: Option<Instant>,
) {
    // Решение 155: кандидат прошёл — строка отказа закрывается итоговым счётчиком.
    core.inner
        .last_reject
        .close(&core.inner.deps.journal, &reject_key(d))
        .await;
    // Решение 125: окно монеты — до исполнителя, чтобы запись на биржах началась раньше сделки (только память).
    super::window_run::pass(core, &calc, matches!(mode, Mode::Dry(_)));
    let start = match mode {
        Mode::Dry(_) => {
            Start::Dry("сухой режим (dry.enabled): ордера и переводы не выполняются".into())
        }
        // Решение 770: у плана деньги не в валюте сети — сделки нет, пока это не включено (П7.5).
        Mode::Live => match super::cash_route::unready(&calc) {
            Some(why) => Start::NotTradable(why),
            None => super::executor::accepted_with_depth(core, calc.clone(), remaining_depth).await,
        },
    };
    let dry = matches!(start, Start::Dry(_));
    // Решение 147: отказ исполнителя на входе — причина в строку, журнал (повторы — счётчиком, t165) и текст карточки.
    let refused = super::start_note::refused(&start);
    refused_log(core, d, &start, refused.as_deref()).await;
    // Решение 141: сделка не запущена — расчёт «без потолка» кандидата; запущена — его ставит исполнитель после покупки.
    if start != Start::Started {
        if let Some(check) = &calc.sigma_check {
            check.enqueue_candidate(core, calc.at, "candidate_not_started");
        }
        super::uncapped_entry::cand(core, d, &calc, None, mode);
    }
    // Прежняя карточка остаётся видна, пока card_job.rs не построит новую.
    let prev = lk(&core.inner.candidates)
        .get(d)
        .map(|r| r["card"].clone())
        .unwrap_or_default();
    let row = json!({
        "direction": d,
        "verdict": Verdict::Accept(calc.clone()),
        "at": chrono::Utc::now(),
        "dry": dry,
        "card": prev,
        "timing": timing,
        "start": refused.clone(),
    });
    publish(core, d, row);
    let ep = super::episode_run::on_accept(core, &calc, dry);
    let (told, wait) = match &ep {
        Accepted::Off => (!dry || lk(&core.inner.dry_told).insert(d.clone()), true),
        Accepted::Skip => (false, false),
        Accepted::Ep { .. } => (false, true),
    };
    // Задача t165: итог старта (запущена / сухой режим / отказ) — всегда в запись core.candidate (и эпизода).
    let note = Some(super::start_note::note(&start));
    // Этап 3 полного цикла: вход — запись журнала сигналов без свёртки (signal_rec.rs). Calc нужен дальше карточке —
    // копия только при включённом журнале (signal_log.enabled); сериализация — в потоке записи.
    if super::signal_rec::wanted(core) {
        super::signal_rec::calc(
            core,
            d.clone(),
            None,
            Some(calc.clone()),
            note.clone(),
            false,
        );
    }
    submit(
        core,
        Job {
            calc,
            dry,
            ep,
            told,
            note,
        },
        wait,
    );
}

/// Решение 147, задача t165: журнал core.start_refused (Warn) тем же механизмом повторов, что core.precheck
/// (reject_log.rs, ключ start_note::key): новый вид причины — новая строка, повтор — счётчик и время последнего в той же
/// строке (journal.repeat_flush_ms; не задана — как раньше, строка на другой текст); сделка запущена — строка
/// закрывается итоговым счётчиком. Принимает: ядро, направление, итог входа, текст отказа (None — не отказ).
/// Ошибок нет.
async fn refused_log(core: &Core, d: &Direction, start: &Start, refused: Option<&str>) {
    let deps = &core.inner.deps;
    let key = super::start_note::key(d);
    let Some(why) = refused else {
        if *start == Start::Started {
            core.inner.last_reject.close(&deps.journal, &key).await;
        }
        return;
    };
    let note = Note {
        level: Level::Warn,
        kind: "core.start_refused",
        venue: Some(&d.buy_on.0),
        shape: reject_shape::shape(why),
        exact: why.to_string(),
        message: format!(
            "{} {} → {}: расчёт прошёл, {why}",
            d.asset.ticker, d.buy_on.0, d.sell_on.0
        ),
        data: None,
    };
    core.inner
        .last_reject
        .note(&deps.journal, &key, note, flush_every(core))
        .await;
}

/// Решение 155: ключ строки отказа в журнале — направление целиком. Ошибок нет.
pub(super) fn reject_key(d: &Direction) -> String {
    serde_json::to_string(d).unwrap_or_else(|_| format!("{d:?}"))
}

/// Решение 155: journal.repeat_flush_ms — как часто обновлять строку повторов (0 — каждый повтор); не задана — None
/// (прежний режим: новая строка на каждый отказ с другим текстом). Ошибок нет.
pub(super) fn flush_every(core: &Core) -> Option<Duration> {
    let s = &core.inner.deps.settings;
    s.integer("journal.repeat_flush_ms", At::default())
        .ok()
        .map(Duration::from_millis)
}

/// Строка «Кандидатов» — в память и живой поток. Прежний итог «без потолка» (решение 141, поле uncapped) остаётся
/// виден, пока фоновый расчёт не даст новый. Ошибок нет.
fn publish(core: &Core, d: &Direction, mut row: serde_json::Value) {
    {
        let mut rows = lk(&core.inner.candidates);
        if let Some(u) = rows.get(d).and_then(|r| r.get("uncapped")).cloned() {
            row["uncapped"] = u;
        }
        rows.insert(d.clone(), row.clone());
    }
    core.inner.live.send(CoreEvent::Candidate(row));
}
