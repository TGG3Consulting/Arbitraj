//! Файл: venues/bsc_dex/pools/index_watch.rs
//! Что делает: справочник пулов во время подписки (решение 58). Перепроверка и подключение новых пулов к идущей
//! подписке (attach.rs): по обновлённым монетам (directory/refresh.rs), целиком — при изменении настройки dex.* своей
//! площадки, её ключей DEX или всей системы (ctx_place.rs watch: правка другой сети не будит; вид DEX, адреса,
//! включатель — без перезапуска; пачка изменений — одна перепроверка, решение 279). Если узел не ответил на часть
//! проверки или настройки сменились во время чтения (settings_epoch.rs), её монеты повторяются через
//! dex.verify_retry_s. Своя комиссия пар V2 — в реестр;
//! её же перечитывает сверка с квотером (refresh_fees).
//! Решение 560: комиссию пары V2 здесь пишут только Registry::set_source_fee и решение по пулу v2_router_fee_reg.rs
//! pass (прямого присваивания нет — оно стёрло бы комиссию пары, найденную по роутеру): у DEX с источником fixed
//! найденная комиссия держится, источник прочитан и не fixed — снимается с записью в журнал (dex.pool).
//! С2 (ревью 28.11.2026): после обработки — счёт забранных монет в первый проход справочника (directory/boot.rs handled).
//! Кто вызывает: pools/market.rs (watch), check/quoter_cycle.rs (refresh_fees).
//! От чего зависит: ctx.rs, index.rs, verify.rs, attach.rs, created.rs (Watch), discover.rs, families.rs,
//! directory (pool_key), ctx_place.rs (watch — подписка с отбором по области), check/recheck.rs, v2_router_fee.rs,
//! v2_router_fee_reg.rs.
//! Настройки: dex.verify_retry_s [bsc_dex]; изменения dex.*.

use alloy_primitives::Address;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::super::check::recheck::Recheck;
use super::super::directory::{boot, pool_key};
use super::attach::attach;
use super::created::Watch;
use super::discover::{Found, against};
use super::families::Proto;
use super::index;
use super::index_retry::{Retry, Work};
use super::listen::Pools;
use super::verify::{self, Candidate, Verdict};

/// Работает, пока жива подписка (см. шапку). Ошибок не возвращает: всё — в журнал.
pub(super) async fn watch(
    p: Pools,
    mut rx: UnboundedReceiver<Address>,
    mut retry: Retry,
    watches: Vec<Watch>,
    wake: Recheck,
) {
    // Аудит нескольких сетей: правка dex.* другой площадки справочник этой не перепроверяет.
    let mut changes = p.ctx.watch(vec!["dex.".into()]);
    retry.arm(&p.ctx);
    loop {
        let only = match retry.next(&mut rx, &mut changes).await {
            Some(Work::All) => None,
            Some(Work::Coins(coins)) => Some(coins),
            None => return,
        };
        let took = match index::take(&p.ctx, only.as_ref()).await {
            Ok(t) => t,
            Err(e) => {
                let msg = format!("Справочник: проверка пулов не выполнена: {}", e.message);
                p.ctx.log(Level::Warn, "dex.index", msg, None).await;
                // С2: монеты забраны и обработаны (неудача — повтор по изменению настроек), счёт первого прохода.
                boot::handled(&p.ctx, retry.received());
                continue;
            }
        };
        retry.checked(&p.ctx, only.as_ref(), took.retry_coins);
        dropped(&p, fees(&p, &took.found)).await;
        let mut n = 0;
        for w in &watches {
            let mine: Vec<Found> = took
                .found
                .iter()
                .filter_map(|x| against(x, w.usdt))
                .collect();
            match attach(&p, w, mine, true).await {
                Ok(k) => n += k,
                Err(e) => p.ctx.log(Level::Error, "dex.index", e.message, None).await,
            }
        }
        if n > 0 {
            wake.new_pools();
        }
        // С2: отправленные источниками монеты обработаны — пулы в «загружаются» (directory/boot.rs).
        boot::handled(&p.ctx, retry.received());
    }
}

/// Комиссия пар V2 из проверки — в реестр: своя у пары или None (одна на DEX, dex.v2_fee_pct). Решение 560: запись —
/// Registry::set_source_fee (пустая комиссия проверки найденную по роутеру не стирает). Возвращает: пулы, у которых
/// своя комиссия пары сняла найденную по роутеру, и снятую комиссию — для журнала. Ошибок нет.
fn fees(p: &Pools, found: &[Found]) -> Vec<(PoolRef, u32)> {
    found
        .iter()
        .filter(|f| f.family.proto == Proto::V2 && !f.family.variant.v2_block_state())
        .filter_map(|f| {
            let was = p.reg.set_source_fee(&f.reference, f.fee_pips)?;
            Some((f.reference.clone(), was))
        })
        .collect()
}

/// Решение 560: запись Info (dex.pool) о каждой снятой найденной комиссии — источник комиссии DEX больше не fixed.
/// Принимает: пулы и снятые комиссии. Ошибок нет (пула уже нет в реестре — записи нет).
async fn dropped(p: &Pools, gone: Vec<(PoolRef, u32)>) {
    for (r, was) in gone {
        let Some(e) = p.reg.entry(&r) else { continue };
        let msg = super::v2_router_fee::dropped_text(&e, was);
        p.ctx.log(Level::Info, "dex.pool", msg, None).await;
    }
}

/// Перечитывает комиссию пар V2 в реестре той же проверкой на узле (сверка с квотером, check/quoter_cycle.rs):
/// своя у пары — заново с пары, источник «одна на DEX» — прежняя своя снимается. Решение 560: что делать с парой —
/// v2_router_fee_reg.rs pass (найденная по роутеру комиссия держится, пока источник DEX — fixed или не читается).
/// Ошибок нет: сбой — в журнал.
pub async fn refresh_fees(p: &Pools) {
    let mut cands = Vec::new();
    let mut gone = Vec::new();
    for r in p.reg.refs() {
        let Some(e) = p.reg.get(&r) else { continue };
        if e.family.proto != Proto::V2 || e.family.variant.v2_block_state() {
            continue;
        }
        let pass = super::v2_router_fee_reg::pass(&p.ctx, &p.reg, &e);
        gone.extend(pass.dropped.map(|was| (r.clone(), was)));
        if !pass.read {
            continue;
        }
        cands.push(Candidate {
            family: e.family,
            pool: pool_key(&r),
            coin: e.coin,
            quote: e.usdt,
        });
    }
    if !cands.is_empty() {
        match verify::verify(&p.ctx, &cands).await {
            Ok(list) => {
                let found: Vec<Found> = list
                    .into_iter()
                    .filter_map(|v| match v {
                        Verdict::Taken(f) => Some(*f),
                        _ => None,
                    })
                    .collect();
                gone.extend(fees(p, &found));
            }
            Err(e) => {
                let msg = format!("Комиссия пар V2 не перечитана: {}", e.message);
                p.ctx.log(Level::Warn, "dex.index", msg, None).await;
            }
        }
    }
    dropped(p, gone).await;
}
