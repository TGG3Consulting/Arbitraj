//! Файл: venues/bsc_dex/check/tax_pass.rs
//! Что делает: проверка налогов списка монет (один проход или его часть). Итог Known / Failed — в состояние и событие
//! ядру; «ждёт» (нет достоверного пула, сбой узла — 429, нет связи) и «не задана настройка» — прошлый итог не
//! меняется (у монеты без итога — NotChecked с причиной ожидания для экранов), монета — в список ждущих (не вердикт,
//! не чёрный список). Монета, чьи пулы ещё загружаются, ждёт только их (Why::Loading) и только пока у неё нет
//! прочитанного пула для пробы (уточнение решения 63, живой бот 29.11.2026: tax_wait.rs loading_holds). Журнал по монете — только при смене состояния
//! (прошла ↔ не прошла, сменилась причина без учёта цифр) и не в первом проходе (там — одна сводка, tax_cycle.rs).
//! Ошибка настройки — одна запись в журнал и одно событие dex.check_not_configured на каждую разную причину.
//! Решение 583 (B): порядок монет — ярусы приоритета пробы и возраст замера (check/probe_order.rs Order), не порядок списка;
//! монета, дошедшая до запаса срока tax.max_age_s, — снова в этом же проходе (check/tax_age_due.rs).
//! Решение 583 (H): пробы — пачками check.probe_parallel монет (check/probe_parallel.rs), итог монеты —
//! check/tax_pass_apply.rs (вынос без изменений логики).
//! Кто вызывает: check/tax_cycle.rs.
//! От чего зависит: check/taxes.rs, check/tax_wallet.rs (кошелёк сделки у перепроверки после отката продажи выхода), check/state.rs, pools/listen.rs (Pools), pools/progress.rs, node/heads.rs.
//! t78 (дополнение 10.11 к 247/252, Тигран: согласовано): монета с кошельком сделки проверяется им отдельно (итог — только
//! для продажи этой сделки, tax_wallet::deal_check; вид итога — Pass::deal_done), и, как до t77, кошельком строки
//! «Пробы» — общие налоги, событие ядру, журнал и счётчики прохода.
//! Решение 333: уведомление «не задана настройка» — gateway/core_out_must.rs (не теряется молча).
//! Настройки: через вызываемые; venue.info_events_max (core_out_must.rs).

use std::collections::HashSet;

use alloy_primitives::Address;

use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::tax_asks::Asks;
use super::tax_deep::has_deep;
use super::taxes;
use super::taxes_util::Sources;

/// Почему монета ждёт.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Нет достоверного пула — проверка по сигналу «пул готов».
    NoPool,
    /// Пул был, помешал узел или окружение (429, нет связи) — повтор через tax.retry_s.
    Node,
    /// Достоверные пулы есть, но ни одного глубокого в оба направления (решение 73) — повтор не по таймеру, а по
    /// сигналу «пул готов», когда у монеты появился глубокий пул (пересчёт глубины на смене состояния, пробуждение
    /// мелкого пула — pools/admit.rs wake).
    Shallow,
    /// Не задана настройка — проверка при изменении настроек (tax_cycle.rs, tax_wait::due_config), не ждёт полного прохода.
    Config,
    /// Пулы монеты ещё загружаются — проверка, как только они прочитаны (сигнал «пул готов»).
    Loading,
    /// Данные пулов отстают или лента сброшена (решение 72) — проверка, как только отметка снята (tax_wait::due_lag:
    /// проверяется и на каждом шаге цикла, сигнал до постановки в ожидание не теряется). Живой бот 26.10: 82 монеты
    /// висели «данные пулов отстают» после снятия отметки, пока были в Why::NoPool.
    Lag,
}

/// Итоги прохода.
#[derive(Default)]
pub struct Pass {
    /// Ждущие монеты: адрес, тикер, почему.
    pub waiting: Vec<(Address, String, Why)>,
    pub ok: usize,
    pub failed: usize,
    pub no_pool: usize,
    pub config: usize,
    /// Монеты, чьи пулы ещё загружаются (проверки не было).
    pub loading: usize,
    /// Ждущие «не задана настройка»: адрес и имена этих настроек — перепроверка при их задании (tax_wait::due_config).
    pub config_names: Vec<(Address, Vec<String>)>,
    /// Монеты, по которым проверка была (итог или причина ожидания — не «пулы загружаются»): адрес и вид итога —
    /// для сводки первого прохода (tax_cycle.rs).
    pub done: Vec<(Address, Res)>,
    /// t78: итоги проверок кошельком сделки (tax_wallet::deal_check) — снятие кошелька и повтор (tax_cycle.rs).
    pub deal_done: Vec<(Address, Res)>,
    /// Решение 583 (B, Н7): посещённые монеты, у которых во время прохода появился пул яруса 0, — в «Перепроверить».
    pub again: Vec<Address>,
    /// Решение 583 (М12): монеты заявок, взятых во время прохода (могут быть не из его списка).
    pub asked: Vec<(Address, String)>,
}

/// Вид итога монеты для сводки первого прохода.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Res {
    Ok,
    Failed,
    Wait,
    Config,
}

/// Проверяет монеты списка (см. шапку). Монета, чьи пулы ещё загружаются (pools/loading.rs), не проверяется — ждёт своих
/// пулов (решение 61), если у неё нет прочитанного пула для пробы (решение 63, tax_wait.rs loading_holds); окончательно не
/// прочитанные пулы не ждутся (pools/load_spent.rs). Принимает: окружение, монеты, USDT, уже записанные ошибки
/// настроек, монеты, у которых ещё не было первой проверки (журнал по ним — только сводкой), заявки цикла и кошельки сделок у
/// монет на перепроверке ещё и кошельком сделки (check/tax_asks.rs, tax_wallet.rs). Ошибок нет.
pub async fn check(
    p: &Pools,
    list: &[(Address, String)],
    usdt: Address,
    seen: &mut HashSet<String>,
    firsts: &HashSet<Address>,
    asks: &mut Asks<'_>,
) -> Pass {
    let mut pass = Pass::default();
    // Балансы источников пробы — один раз на проход (check/taxes_util.rs).
    let sources = Sources::default();
    // Решение 583 (B): порядок — ярусы приоритета пробы (check/probe_want.rs), каждая монета ровно раз.
    let mut order = super::probe_order::Order::new(p, list, usdt).await;
    order.first_checks(firsts);
    // Решение 583 (C): ход прохода больше одной монеты — в сводку dex.check_progress (check/tax_progress.rs).
    let big = list.len() > 1;
    if big {
        p.checks.progress().pass(order.total());
    }
    let width = super::probe_parallel::width(&p.ctx);
    let mut batch: Vec<Item> = Vec::new();
    let mut tried: HashSet<Address> = HashSet::new(); // монеты, уже бравшиеся в пачку этого прохода
    loop {
        // Решение 583 (М12): между пачками — заявки «перепроверить сейчас», первыми (check/tax_asks.rs).
        if batch.is_empty() {
            asks.intake(p, &mut order, &mut pass);
        }
        let Some((addr, ticker)) = order.next(p) else { break };
        let (addr, ticker) = (&addr, &ticker);
        // Повтор: прежнее ожидание монеты в этом проходе снято; повтор по заявке в счётчик хода уже вошёл.
        pass.waiting.retain(|w| w.0 != *addr);
        if big && !(asks.asked(addr) && tried.contains(addr)) {
            p.checks.progress().coin();
        }
        let left = p.loading.pending(p, *addr);
        // Уточнение решения 63 (живой бот 29.11.2026): есть прочитанный пул для пробы — проверка сразу через него,
        // недочитанные пулы монету не держат (tax_wait.rs loading_holds).
        if super::tax_wait::loading_holds(left, || has_deep(p, addr)) {
            pass.loading += 1;
            let why = format!("пулы монеты ещё загружаются ({left})");
            super::taxes_util::note_wait(
                p,
                &p.checks.coin(addr).map(|c| c.taxes),
                super::taxes_util::loading_check(p, ticker, *addr, why),
            )
            .await;
            pass.waiting.push((*addr, ticker.clone(), Why::Loading));
            continue;
        }
        // Живой бот 29.11.2026 (rest_15): «застрявшие» пулы (ждут незаданную настройку) в pending не считаются; монета без
        // пула для пробы получает их причину с именем настройки, а не вечное «загружаются». Перепроверка — при задании
        // этой настройки (Why::Config, tax_wait::due_config); сводка первого прохода — как раньше (loading, stuck_only).
        if let Some((r, setting)) = p.loading.awaiting(p, *addr)
            && !has_deep(p, addr)
        {
            pass.loading += 1;
            let why = format!(
                "ждёт настройку {setting} у пула {}",
                crate::venues::bsc_dex::pools::depth_book::label(&r)
            );
            super::taxes_util::note_wait(
                p,
                &p.checks.coin(addr).map(|c| c.taxes),
                super::taxes_util::loading_check(p, ticker, *addr, why),
            )
            .await;
            pass.config_names.push((*addr, vec![setting]));
            pass.waiting.push((*addr, ticker.clone(), Why::Config));
            continue;
        }
        // Данные пулов отстают (лента догоняет, решение 72) — вердикта нет: известный итог не меняется, проверка — по
        // сигналу «пул готов» (его даёт и снятие отметки).
        if p.lag.busy() {
            let why = match p.lag.get() {
                0 => "лента квитанций сброшена, пулы перечитываются — проверка после перечитывания"
                    .to_string(),
                n => format!("данные пулов отстают на {n} блоков — проверка после догона"),
            };
            super::taxes_util::note_wait(
                p,
                &p.checks.coin(addr).map(|c| c.taxes),
                super::taxes_util::loading_check(p, ticker, *addr, why),
            )
            .await;
            pass.no_pool += 1;
            pass.waiting.push((*addr, ticker.clone(), Why::Lag));
            continue;
        }
        // Узел отвечает и время блока есть — иначе проход откладывается (срок пробы берётся свежим в probe.rs).
        match p.heads.at(&p.ctx).await {
            Ok(_) => {}
            Err(e) => {
                let msg = format!("Проверка налогов отложена: {}", e.message);
                p.signals.once(&p.ctx, Level::Warn, "dex.check", msg).await;
                // Решение 583 (Н7, H): остаток — собранная, ещё не пробованная пачка, эта и не посещённые монеты.
                let mut rest: Vec<(Address, String)> = batch.drain(..).map(|(a, t, ..)| (a, t)).collect();
                rest.push((*addr, ticker.clone()));
                rest.extend(order.rest());
                for (a, t) in &rest {
                    pass.waiting.retain(|w| w.0 != *a);
                    pass.waiting.push((*a, t.clone(), Why::Node));
                }
                pass.no_pool += rest.len();
                pass.again = order.again;
                return pass;
            }
        }
        // Дополнение 10.11 к 247/252: перепроверка после отката продажи выхода — и кошельком сделки; t78: его итог —
        // только для продажи этой сделки (tax_wallet.rs, deal_taxes.rs), общие — ниже, кошельком строки «Пробы».
        if let Some(by) = asks.acc.get(addr) {
            let r = super::tax_wallet::deal_check(p, &sources, by, ticker, *addr, usdt).await;
            asks.deal(*addr, r, &mut pass.deal_done);
        }
        // Решение 583 (A, Н3): Disk-факты пулов, появившихся после подъёма, — при первой встрече (facts_restore.rs late).
        super::facts_restore::late(p).await;
        // Решение 583 (H): монета — в пачку check.probe_parallel проб; полна — пробы пачки разом, итоги по очереди. М12:
        // проба по заявке — настоящая и в первой проверке (факт с диска её не заменяет).
        let first = tried.insert(*addr) && firsts.contains(addr);
        batch.push((*addr, ticker.clone(), first, first && !asks.asked(addr)));
        if batch.len() >= width && !flush(p, &sources, usdt, &mut batch, (&mut pass, seen), asks).await {
            pass.again = order.again;
            return pass;
        }
    }
    flush(p, &sources, usdt, &mut batch, (&mut pass, seen), asks).await;
    pass.waiting.iter().for_each(|w| asks.done(&w.0)); // заявки монет, ждущих своего (пулы грузятся, лента отстаёт)
    pass.again = order.again;
    pass
}

/// Монета пачки: адрес, тикер, первая ли проверка (журнал — только сводкой), можно ли взять факты с диска (583, Б6).
type Item = (Address, String, bool, bool);

/// Решение 583 (H): пробы пачки одним join в этой задаче (класс Check), итоги по очереди. Пачка опустошается.
/// Возвращает: false — канал ядра закрыт. Ошибок нет.
async fn flush(
    p: &Pools,
    sources: &Sources,
    usdt: Address,
    batch: &mut Vec<Item>,
    (pass, seen): (&mut Pass, &mut HashSet<String>),
    asks: &mut Asks<'_>,
) -> bool {
    let list = std::mem::take(batch);
    let probes = list.iter().map(|(a, t, _, disk)| {
        taxes::check_coin(&p.ctx, &p.reg, &p.checks, &p.tokens, sources, t, *a, usdt, &p.heads, *disk)
    });
    let (started, tried) = (tokio::time::Instant::now(), p.checks.progress().tried());
    let outs = super::probe_parallel::run(probes.collect()).await;
    let tried = p.checks.progress().tried() - tried;
    p.checks.progress().batch(started.elapsed().as_millis() as u64, tried, list.len() as u64); // запас, tax_age_due.rs
    for ((a, t, first, _), res) in list.iter().zip(outs) {
        if !super::tax_pass_apply::apply(p, pass, seen, *first, *a, t, started.into_std(), res).await {
            return false;
        }
        asks.done(a);
    }
    true
}
