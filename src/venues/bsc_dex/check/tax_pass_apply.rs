//! Файл: venues/bsc_dex/check/tax_pass_apply.rs
//! Что делает: итог проверки одной монеты в проходе налогов — счётчики прохода, журнал при смене состояния, ожидание с
//! причиной, «не задана настройка» (одна запись и одно событие на причину), запись итога и событие ядру. Вынесено из
//! check/tax_pass.rs без изменений логики (решение 583, часть H: итоги нескольких монет одной пачки применяются по
//! очереди, в порядке выдачи; при check.probe_parallel не задана или 1 — ровно как раньше, по одной).
//! Кто вызывает: check/tax_pass.rs.
//! От чего зависит: check/taxes.rs (Outcome), check/taxes_util.rs (note_wait*), check/tax_deep.rs, check/newest.rs (tell), pools/progress.rs,
//! gateway/core_out_must.rs.
//! Настройки: venue.info_events_max (core_out_must.rs).

use std::collections::HashSet;
use std::time::Instant;

use alloy_primitives::Address;

use crate::core::types::{CheckState, CoinCheck};
use crate::gateway::core_out_must::MustOut;
use crate::gateway::events::MarketEvent;
use crate::storage::journal::Level;

use super::super::pools::listen::Pools;
use super::super::pools::progress::reason_key;
use super::tax_deep::{Deep, deep, has_valid};
use super::tax_pass::{Pass, Res, Why};
use super::taxes::Outcome;

/// Применяет итог монеты (см. шапку). Принимает: окружение, проход, записанные причины «не задана настройка», первая ли
/// проверка монеты, адрес, тикер, начало её проверки (опоздавший итог не пишется, решение 631), итог проверки. Возвращает: false — канал ядра закрыт (проход прекращается). Ошибок нет.
#[allow(clippy::too_many_arguments)]
pub async fn apply(
    p: &Pools,
    pass: &mut Pass,
    seen: &mut HashSet<String>,
    first: bool,
    addr: Address,
    ticker: &str,
    start: Instant,
    (c, out): (CoinCheck, Outcome),
) -> bool {
    let prev = p.checks.coin(&addr).map(|c| c.taxes);
    match out {
        Outcome::Known(_) | Outcome::OneShare(_) => {
            pass.ok += 1;
            pass.done.push((addr, Res::Ok));
            if !first && matches!(prev, Some(CheckState::Failed { .. })) {
                let msg = format!("{ticker}: проверка налогов снова прошла");
                p.ctx.log(Level::Info, "dex.check", msg, None).await;
            }
        }
        Outcome::Failed(reason) => {
            pass.failed += 1;
            pass.done.push((addr, Res::Failed));
            let same = matches!(&prev, Some(CheckState::Failed { reason: r }) if reason_key(r) == reason_key(&reason));
            if !first && !same {
                let msg = format!("{ticker}: проверка налогов не прошла: {reason}");
                p.ctx.log(Level::Warn, "dex.check", msg, None).await;
            }
        }
        Outcome::Wait(_) | Outcome::Doubt(_) => {
            pass.no_pool += 1;
            pass.done.push((addr, Res::Wait));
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
            super::taxes_util::note_wait_doubt(p, &prev, c, doubt, Some(start)).await;
            // Нет глубокого пула — своя причина (не сбой узла): повтор по «пул готов», не каждые tax.retry_s.
            let why = if !has_valid(p, &addr) {
                Why::NoPool
            } else if deep(p, &addr) == Deep::No {
                // Глубина не считается (Deep::Unknown) — помеха, а не «мелкий»: повтор через tax.retry_s (Node).
                Why::Shallow
            } else {
                Why::Node
            };
            pass.waiting.push((addr, ticker.to_string(), why));
            return true;
        }
        Outcome::Config(why, names) => {
            pass.config += 1;
            pass.config_names.push((addr, names));
            pass.done.push((addr, Res::Config));
            super::taxes_util::note_wait_doubt(p, &prev, c, false, Some(start)).await;
            pass.waiting.push((addr, ticker.to_string(), Why::Config));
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
            return true;
        }
    }
    // С ожиданием места в канале: итог проверки не должен теряться, когда ядро занято (первый проход — сотни монет).
    p.checks.tell(&p.out, Some(start), c).await
}
