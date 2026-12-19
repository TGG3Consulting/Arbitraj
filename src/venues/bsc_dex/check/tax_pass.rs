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
//! Кто вызывает: check/tax_cycle.rs.
//! От чего зависит: check/taxes.rs, check/tax_wallet.rs (кошелёк сделки у перепроверки после отката продажи выхода), check/state.rs, pools/listen.rs (Pools), pools/progress.rs, node/heads.rs.
//! t78 (дополнение 10.11 к 247/252, Тигран: согласовано): монета с кошельком сделки проверяется им отдельно (итог — только
//! для продажи этой сделки, tax_wallet::deal_check; вид итога — Pass::deal_done), и, как до t77, кошельком строки
//! «Пробы» — общие налоги, событие ядру, журнал и счётчики прохода.
//! Решение 333: уведомление «не задана настройка» — gateway/core_out_must.rs (не теряется молча).
//! Настройки: через вызываемые; venue.info_events_max (core_out_must.rs).

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use crate::core::types::CheckState;
use crate::gateway::core_out_must::MustOut;
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::pools::progress::reason_key;
use super::tax_deep::{Deep, deep, has_deep, has_valid};
use super::taxes::{self, Outcome};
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
}

/// Вид итога монеты для сводки первого прохода.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Res {
    Ok,
    Failed,
    Wait,
    Config,
}

/// Проверяет монеты списка (см. шапку). Монета, чьи пулы ещё загружаются (pools/loading.rs), не проверяется — ждёт
/// своих пулов, а не пулов всех монет (решение 61), — если у неё ещё нет прочитанного пула для пробы (уточнение
/// решения 63 от 29.11.2026, tax_wait.rs loading_holds); окончательно не прочитанные пулы не ждутся (pools/load_spent.rs). Принимает: окружение, монеты, USDT, уже записанные ошибки
/// настроек, монеты, у которых ещё не было первой проверки (журнал по ним — только сводкой), кошельки сделок у монет на
/// перепроверке ещё и кошельком сделки (check/tax_wallet.rs; пусто — только кошельком строки «Пробы»). Ошибок нет.
pub async fn check(
    p: &Pools,
    list: &[(Address, String)],
    usdt: Address,
    seen: &mut HashSet<String>,
    firsts: &HashSet<Address>,
    accounts: &HashMap<Address, super::recheck::By>,
) -> Pass {
    let mut pass = Pass::default();
    // Балансы источников пробы — один раз на проход (check/taxes_util.rs).
    let sources = Sources::default();
    // Решение 583 (B): порядок — ярусы приоритета пробы (check/probe_want.rs), каждая монета ровно раз.
    let mut order = super::probe_order::Order::new(p, list, usdt).await;
    // Решение 583 (C): ход прохода больше одной монеты — в сводку dex.check_progress (check/tax_progress.rs).
    let big = list.len() > 1;
    if big {
        p.checks.progress().pass(order.total());
    }
    while let Some((addr, ticker)) = order.next(p) {
        let (addr, ticker) = (&addr, &ticker);
        if big {
            p.checks.progress().coin();
        }
        let first = firsts.contains(addr);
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
                // Решение 583 (Н7): остаток — эта и не посещённые монеты (порядок динамический, не list[i..]).
                let mut rest = vec![(*addr, ticker.clone())];
                rest.extend(order.rest());
                for (a, t) in &rest {
                    pass.waiting.push((*a, t.clone(), Why::Node));
                }
                pass.no_pool += rest.len();
                pass.again = order.again;
                return pass;
            }
        }
        // Дополнение 10.11 к 247/252: перепроверка после отката продажи выхода — и кошельком сделки; t78: его итог —
        // только для продажи этой сделки (tax_wallet.rs, deal_taxes.rs), общие — ниже, кошельком строки «Пробы».
        if let Some(by) = accounts.get(addr) {
            let r = super::tax_wallet::deal_check(p, &sources, by, ticker, *addr, usdt).await;
            pass.deal_done.push((*addr, r));
        }
        // Решение 583 (A, Н3): Disk-факты пулов, появившихся после подъёма, — при первой встрече (facts_restore.rs late).
        super::facts_restore::late(p).await;
        let (c, out) = taxes::check_coin(
            &p.ctx, &p.reg, &p.checks, &p.tokens, &sources, ticker, *addr, usdt, &p.heads, first,
        )
        .await;
        let prev = p.checks.coin(addr).map(|c| c.taxes);
        match out {
            Outcome::Known(_) | Outcome::OneShare(_) => {
                pass.ok += 1;
                pass.done.push((*addr, Res::Ok));
                if !first && matches!(prev, Some(CheckState::Failed { .. })) {
                    let msg = format!("{ticker}: проверка налогов снова прошла");
                    p.ctx.log(Level::Info, "dex.check", msg, None).await;
                }
            }
            Outcome::Failed(reason) => {
                pass.failed += 1;
                pass.done.push((*addr, Res::Failed));
                let same = matches!(&prev, Some(CheckState::Failed { reason: r }) if reason_key(r) == reason_key(&reason));
                if !first && !same {
                    let msg = format!("{ticker}: проверка налогов не прошла: {reason}");
                    p.ctx.log(Level::Warn, "dex.check", msg, None).await;
                }
            }
            Outcome::Wait(_) | Outcome::Doubt(_) => {
                pass.no_pool += 1;
                pass.done.push((*addr, Res::Wait));
                // Причину ожидания видно на «Монетах» и «Живом экране»: монета без итога получает NotChecked с причиной;
                // уже известный итог (прошла / не прошла) из-за помехи не меняется — кроме Doubt (ревью t178, Б1): был
                // вердикт по пулу — прежний «прошла» снимается (taxes_util.rs keeps).
                let doubt = matches!(out, Outcome::Doubt(_));
                if doubt && !first && matches!(prev, Some(CheckState::Known(_))) {
                    let msg = format!(
                        "{ticker}: проба дала вердикт по пулу, итога нет из-за помех — прежний итог «прошла» снят, монета «не проверено» до чистого прохода: {}",
                        c.wait.clone().unwrap_or_default()
                    );
                    p.ctx.log(Level::Warn, "dex.check", msg, None).await;
                }
                super::taxes_util::note_wait_doubt(p, &prev, c, doubt).await;
                // Нет глубокого пула — своя причина (не сбой узла): повтор по «пул готов», не каждые tax.retry_s.
                let why = if !has_valid(p, addr) {
                    Why::NoPool
                } else if deep(p, addr) == Deep::No {
                    // Глубина не считается (Deep::Unknown) — помеха, а не «мелкий»: повтор через tax.retry_s (Node).
                    Why::Shallow
                } else {
                    Why::Node
                };
                pass.waiting.push((*addr, ticker.clone(), why));
                continue;
            }
            Outcome::Config(why, names) => {
                pass.config += 1;
                pass.config_names.push((*addr, names));
                pass.done.push((*addr, Res::Config));
                super::taxes_util::note_wait(p, &prev, c.clone()).await;
                pass.waiting.push((*addr, ticker.clone(), Why::Config));
                if seen.insert(why.clone()) {
                    let text = format!("Проверка налогов: не задана настройка — {why}");
                    p.ctx
                        .log(Level::Error, "dex.check_not_configured", text.clone(), None)
                        .await;
                    let code = "dex.check_not_configured".to_string();
                    let venue = p.ctx.venue();
                    // Решения 333, 362: полный канал ядра — ждёт места (сверх venue.info_events_max — потеря со счётом).
                    let must = MustOut::new(p.out.clone(), &p.ctx.settings, &p.ctx.journal);
                    must.send(MarketEvent::Notice { venue, code, text });
                }
                continue;
            }
        }
        p.checks.set_coin(c.clone());
        // С ожиданием места в канале: итог проверки не должен теряться, когда ядро занято (первый проход — сотни монет).
        if p.out.send(MarketEvent::CoinCheck(c)).await.is_err() {
            pass.again = order.again;
            return pass;
        }
    }
    pass.again = order.again;
    pass
}
