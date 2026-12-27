//! Файл: core/cycle_watch.rs
//! Что делает: исполнение направления DEX ↔ DEX (решение 124; направление — 85, гейт — 86). Одна задача на зарегистрированную площадку:
//! ждёт толчка (новые состояния пулов — tick.rs или, решение 701, служба своей вселенной; толчки во время поиска сливаются в один повтор), для своей площадки
//! DEX с dex_dex.execute = да берёт сигналы циклов (Venue::dex_cycles — тот же граф пулов решения 80, оба обхода цикла —
//! отдельные сигналы, считаются независимо; вход сигнала — оптимальный в пределах dex_dex.probe_input_base), отбирает
//! кандидатов (исполним как есть, чистая прибыль > 0; лучший первым; порог dex_dex.min_profit_usd — в плане) и по
//! первому годному: предпроверка risk::can_open (money.*, risk.*, режим
//! системы, пауза площадки, карантин) → план (cycle_plan.rs: бюджет, размер, порог, граница) →
//! - сухой режим (dry.enabled, решение 74): сухая сделка цикла (Venue::dex_dry_cycle: сборка и eth_simulateV1, ничего
//!   не уходит) → журнал core.cycle_dry и уведомление cycle.dry — один раз на смену итога по циклу;
//! - живой: сделка (cycle_deal.rs). Не больше одного цикла за проход: очередь nonce кошелька общая (решение 45),
//!   циклы идут по одному.
//!
//! Решение 404: итог каждого прохода — журнал core.cycle_scan свёрнуто (cycle_scan_log.rs): сколько циклов просмотрено и
//! с курсом круга > 1, где отобранные отпали (адаптер), сколько сигналов неисполнимы / без прибыли (ядро).
//! Причины отказа — в журнал core.cycle один раз на смену причины по циклу (cycle_state.rs), а не на каждом блоке;
//! причины на всю площадку (поиск циклов не удался, нет кошелька «DEX ↔ DEX» в маппинге) — один раз на площадку (решение 139).
//! dex_dex.scan_min_interval_ms (необязательная) — наименьший промежуток между проходами (как
//! signal.eval_min_interval_ms, решение 109); не задана — без предела (проход сразу за толчком).
//! Этап 3 полного цикла: каждое решение по сигналу цикла (отбор, отказ, сухая сделка, запуск) — запись журнала
//! сигналов без свёртки (signal_rec.rs cycle; сигнал перемещается, сериализация — в потоке записи).
//! Решения 563, 567, 571, 573 (этап 3 DEX↔DEX): в начале задачи — Venue::dex_universe(толчок); ключ на паузе после отката
//! (cycle_pause.rs) — следующий кандидат; X кошельков — cycle_wallets.rs (W-1 до поиска, первый свободный, правило пулов,
//! сделки отдельными задачами; один кошелёк — как раньше); проход без цикла → обмен выручки (proceeds_convert::after).
//! Решение 582 (E): цикл проходов (толчок → проход → пауза) — core/cycle_pulse.rs (счёт толчков и поисков для сторожа
//! расчётов).
//! Кто вызывает: core/engine.rs (задача run).
//! От чего зависит: core/{cycle_pulse, cycle_plan, cycle_deal, cycle_state, cycle_scan_log, risk, dry, deps, dex_account}.rs, gateway (Venue,
//! VenueKind).
//! Настройки: venue.enabled (решение 489: выключенная DEX циклов не исполняет), dex_dex.execute, dex_dex.min_profit_usd,
//! dex_dex.scan_min_interval_ms [площадка DEX]; через вызываемые —
//! money.*, risk.*, size.*, dex_dex.size_step_base, dry.*.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::{CycleTradeRequest, DexCycle, VenueId};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::cycle_deal::{self, Outcome};
use super::cycle_pulse::passes;
use super::cycle_plan::{self, CyclePlan};
use super::cycle_state::{key, venue_key};
use super::engine::Core;

/// Пул будит только свою площадку. Один проход и один объединённый повтор на площадку.
pub async fn run(core: Core, venue: VenueId) {
    let Some(lane) = core.inner.cycles.lane(&venue) else {
        return;
    };
    // Решение 563 (Г-11): служба вселенной площадки получает толчок этой задачи; не DEX ↔ DEX без бирж — NotApplicable.
    if let Ok(x) = core.inner.deps.gw.get(&venue).await {
        match x.dex_universe(lane.clone()).await {
            // Решение 701: толчок даёт служба вселенной; событие пула рынка бирж проход больше не будит (tick.rs). Первый
            // проход — сразу: причина «вселенная не готова» видна в журнале, а не ждёт первого события своего пула.
            Ok(()) if x.cycles_on_own_pools() => {
                core.inner.cycles.on_own_pools(&venue);
                lane.notify_one();
            }
            Err(e) if e.code != crate::gateway::errors::ErrorCode::NotApplicable => {
                say(&core, &venue, &venue_key(&venue, "universe"), &format!("вселенная пулов: {}", e.message)).await;
            }
            _ => {}
        }
    }
    // Решение 571: смена настроек обмена выручки — флаг «новое».
    tokio::spawn(super::proceeds_convert::watch(core.clone(), venue.clone()));
    passes(&venue, lane, || async {
        if !enabled(&core, &venue) {
            return None;
        }
        let gap = core
            .inner
            .deps
            .settings
            .integer(
                "dex_dex.scan_min_interval_ms",
                At {
                    venue: Some(&venue.0),
                    coin: None,
                },
            )
            .ok()
            .map(Duration::from_millis);
        // Решение 571 (Н18): обмен выручки — только после прохода без цикла, отдельной задачей (проход не ждёт).
        if !pass(&core, &venue).await {
            super::proceeds_convert::after(&core, &venue);
        }
        gap
    })
    .await;
}

pub(super) fn enabled(core: &Core, v: &VenueId) -> bool {
    super::registry_sync::enabled(core, v)
        && core
            .inner
            .deps
            .settings
            .flag(
                "dex_dex.execute",
                At {
                    venue: Some(&v.0),
                    coin: None,
                },
            )
            .unwrap_or(false)
}

/// Один проход по площадке: сигналы → кандидаты → первый годный в сделку (или сухую сделку). Возвращает: true — цикл
/// дошёл до сделки или сухой сделки (решение 571: обмен выручки после такого прохода не запускается). Ошибок нет.
/// Решение 573: кошельков в списке больше одного — W-1 (все заняты в полёте — выход без поиска, изменения копятся),
/// выбор первого свободного и правило пулов (cycle_wallets.rs), сделки — отдельными задачами; один — как раньше.
async fn pass(core: &Core, v: &VenueId) -> bool {
    let deps = &core.inner.deps;
    let wallets = super::cycle_wallets::list(core, v);
    let multi = wallets.len() > 1;
    if multi && super::cycle_wallets::all_busy(core, v, &wallets) {
        return false;
    }
    let mut sent = false;
    let scan_at = Instant::now();
    let (list, tally) = match deps.gw.get(v).await {
        // Решение 582 (E, Б4): поиск циклов — со счётом «начат / кончен» для сторожа расчётов (правило R3).
        Ok(x) => (super::cycle_pulse::scan(v, x.dex_cycles()).await, x.dex_cycle_tally()),
        Err(e) => (Err(e), Vec::new()),
    };
    let scan_ms = scan_at.elapsed().as_millis() as u64;
    let list = match list {
        Ok(l) => l,
        Err(e) => {
            let why = format!("поиск циклов: {}", e.message);
            say(core, v, &venue_key(v, "scan"), &why).await;
            return false;
        }
    };
    core.inner.cycles.fresh(&venue_key(v, "scan"), "");
    // Решение 404: итог прохода (адаптер — по базовым, ядро — отбор кандидатов) в журнал core.cycle_scan, свёрнуто.
    super::cycle_scan_log::note(core, v, tally, &list, scan_ms).await;
    // Тот же отбор, что раньше (своя площадка, исполним, чистая > 0). Этап 3 полного цикла: не прошедший отбор — запись
    // журнала сигналов без свёртки с кодом отбора (signal_rec.rs; сигнал перемещается, без копии).
    let mut cands: Vec<DexCycle> = Vec::new();
    for c in list {
        match pick_code(&c, v) {
            None => cands.push(c),
            Some(code) => super::signal_rec::cycle(core, c, Some(code), None, None),
        }
    }
    let alive: HashSet<String> = cands.iter().map(key).collect();
    core.inner.cycles.retain(&v.0, &alive);
    // Решение 139: причина на всю площадку (нет кошелька «DEX ↔ DEX» в маппинге) — одна запись на смену причины, а не
    // по записи на каждый цикл каждого блока (ключи циклов меняются вместе с сигналами).
    if !cands.is_empty() {
        let wk = venue_key(v, "wallet");
        if deps
            .settings
            .accounts()
            .row_at(crate::settings::accounts::ROW_DEX_DEX, &v.0) // решение 540: строка сети площадки
            .is_none()
        {
            say(core, v, &wk, super::dex_account::NO_WALLET).await;
            for c in cands {
                rec(core, c, super::dex_account::NO_WALLET);
            }
            return false;
        }
        core.inner.cycles.fresh(&wk, "");
    }
    let mut rest = cands.into_iter();
    while let Some(c) = rest.next() {
        let k = key(&c);
        let d = match cycle_plan::direction(core, &c) {
            Ok(d) => d,
            Err(why) => {
                say(core, v, &k, &why).await;
                rec(core, c, &why);
                return sent;
            }
        };
        // Решение 567 (К4): ключ цикла на паузе после отката — следующий кандидат.
        if super::cycle_pause::left(core, &k).is_some() {
            say(core, v, &k, super::cycle_pause::REASON).await;
            rec(core, c, super::cycle_pause::REASON);
            continue;
        }
        // З3 (этап 5): один кошелёк — режим сигнала по его заёмщику (без заёмщика — режим кошелька, как раньше).
        if let [one] = wallets.as_slice()
            && !super::cycle_wallets::fits(core, v, one, c.flash.is_some())
        {
            let why = super::cycle_wallets::mode_why(c.flash.is_some());
            say(core, v, &k, why).await;
            rec(core, c, why);
            continue;
        }
        let w = if multi {
            match super::cycle_loan_wallet::pick(core, v, &c, &wallets).await {
                Ok(w) => Some(w),
                Err(super::cycle_wallets::Skip::Next(why)) => {
                    say(core, v, &k, &why).await;
                    rec(core, c, &why);
                    continue;
                }
                Err(super::cycle_wallets::Skip::Stop(why)) => {
                    say(core, v, &venue_key(v, "wallets"), &why).await;
                    for x in std::iter::once(c).chain(rest) {
                        rec(core, x, &why);
                    }
                    return sent;
                }
            }
        } else {
            None
        };
        let opened = match &w {
            Some(w) => super::risk::can_open_as(core, &d, Some(w.clone())),
            None => super::risk::can_open(core, &d),
        };
        if let Err(why) = opened {
            say(core, v, &k, &why).await;
            rec(core, c, &why);
            return sent;
        }
        // Суд Р4: при X > 1 или в режиме займа дневной лимит пары обязателен — видимая причина, без расчёта плана.
        if (multi || c.flash.is_some())
            && let Err(why) = super::day_reserve::required(core, &super::day_pair::of_direction(core, &d))
        {
            say(core, v, &k, &why).await;
            rec(core, c, &why);
            return sent;
        }
        // Суд С-8-2 (Н-3): X > 1, режим кошелька — первый свободный кошелёк с базой сигнала (cycle_pick_base.rs).
        let plan = match super::cycle_pick_base::plan(core, v, &c, &d, w.clone(), &wallets).await {
            Ok(p) => p,
            Err(why) => {
                say(core, v, &k, &why).await;
                rec(core, c, &why);
                continue;
            }
        };
        if super::dry::mode(&deps.settings).is_dry() {
            dry(core, &k, plan).await;
            super::signal_rec::cycle(core, c, None, None, Some("dry"));
            return true;
        }
        let out = if w.is_some() {
            // Решение 573 (W3–W4): сделка в задаче; после сигнала «отправка началась» есть свободный кошелёк — дальше.
            match super::cycle_wallets::launch(core, plan, &wallets, spawn_deal).await {
                Some(o) => o,
                None => {
                    sent = true;
                    super::signal_rec::cycle(core, c, None, None, Some("started"));
                    continue;
                }
            }
        } else {
            cycle_deal::run(core, plan).await
        };
        match out {
            Outcome::Done => {
                super::signal_rec::cycle(core, c, None, None, Some("started"));
                return true;
            }
            Outcome::Busy => {
                // Решение 404: раньше молча. Причина — один раз на смену (как прочие отказы цикла).
                let why = "по базовой монете уже идёт сделка (замок «одна сделка на монету»)";
                say(core, v, &k, why).await;
                rec(core, c, why);
                continue;
            }
            Outcome::Refused(why) => {
                say(core, v, &k, &why).await;
                rec(core, c, &why);
            }
        }
    }
    sent
}

/// Решение 573: сделка цикла в отдельной задаче с сигналом «отправка началась»; защитник занятости кошелька и пулов
/// живёт в задаче (W5). Принимает: ядро, план, сигнал, защитник. Возвращает: задачу. Ошибок нет.
fn spawn_deal(
    core: Core,
    plan: CyclePlan,
    sig: tokio::sync::oneshot::Sender<()>,
    claim: super::cycle_wallets::Claim,
) -> tokio::task::JoinHandle<Outcome> {
    tokio::spawn(async move {
        let _claim = claim;
        cycle_deal::run_signal(&core, plan, Some(sig)).await
    })
}

/// Этап 3 полного цикла: код отбора кандидатов (тот же фильтр, что раньше): None — кандидат; иначе — почему нет.
/// Принимает: сигнал, площадку прохода. Ошибок нет.
fn pick_code(c: &DexCycle, v: &VenueId) -> Option<&'static str> {
    if c.venue != *v {
        Some("other_venue")
    } else if !c.executable {
        Some("not_executable")
    } else if c.net_profit.is_none() {
        Some("no_net")
    } else if c.net_profit.is_some_and(|p| p <= Decimal::ZERO) {
        Some("net_not_positive")
    } else {
        None
    }
}

/// Этап 3 полного цикла: отказ кандидата-цикла — запись журнала сигналов (перемещение сигнала, без ожидания).
fn rec(core: &Core, c: DexCycle, why: &str) {
    super::signal_rec::cycle(core, c, None, Some(why.to_string()), None);
}

/// Сухой режим: сухая сделка цикла и итог — в журнал и cycle.dry (один раз на смену итога). Ошибок нет.
async fn dry(core: &Core, k: &str, plan: CyclePlan) {
    let deps = &core.inner.deps;
    let v = plan.cycle.venue.clone();
    let req = request(&plan, "dry-cycle");
    let r = match deps.gw.get_as(&v, Some(&plan.account)).await {
        Ok(x) => x.dex_dry_cycle(req, false).await,
        Err(e) => Err(e),
    };
    let text = match &r {
        Ok(x) if x.ok => format!(
            "Сухой режим: цикл {} прошёл бы — вход {}, граница {}, по симуляции {} ({}), чистая ≈ {} {}",
            plan.cycle.base_ticker,
            plan.input,
            plan.min_out,
            x.sim_out.map(|o| o.to_string()).unwrap_or_default(),
            x.form.clone().unwrap_or_default(),
            plan.profit_usd.round_dp(4),
            // Аудит Base/Ethereum: монета кассы сети площадки цикла.
            super::quote_unit::of(core, &plan.cycle.venue)
        ),
        Ok(x) => format!(
            "Сухой режим: цикл {} не прошёл бы — {}",
            plan.cycle.base_ticker,
            x.reason.clone().unwrap_or_default()
        ),
        Err(e) => format!(
            "Сухой режим: сухая сделка цикла не выполнена — {}",
            e.message
        ),
    };
    // Память причины — по самому итогу (без чисел входа и симуляции, они меняются на каждом блоке).
    let tag = match &r {
        Ok(x) if x.ok => "ok".to_string(),
        Ok(x) => x.reason.clone().unwrap_or_default(),
        Err(e) => e.message.clone(),
    };
    if core.inner.cycles.fresh(k, &tag) {
        let data = r.ok().and_then(|x| serde_json::to_value(x).ok());
        deps.log(Level::Info, "core.cycle_dry", Some(&v.0), &text, data)
            .await;
        deps.notify("cycle.dry", Some(&v.0), &text).await;
    }
}

/// Запрос сделки цикла из плана. Ошибок нет.
pub fn request(plan: &CyclePlan, deal_id: &str) -> CycleTradeRequest {
    CycleTradeRequest {
        venue: plan.cycle.venue.clone(),
        deal_id: deal_id.to_string(),
        cycle: plan.cycle.clone(),
        input: plan.input,
        min_out: plan.min_out,
    }
}

/// Причина отказа по циклу — в журнал core.cycle, только при смене причины. Ошибок нет.
async fn say(core: &Core, v: &VenueId, k: &str, why: &str) {
    if core.inner.cycles.fresh(k, why) {
        let text = format!("Цикл DEX ↔ DEX на {}: сделки нет — {why}", v.0);
        core.inner
            .deps
            .log(Level::Info, "core.cycle", Some(&v.0), text, None)
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cycle_state::CycleState;
    use crate::gateway::contract::VenueKind;
    use futures_util::FutureExt;
    use std::cell::Cell;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn other_chain_processes_blocks_while_peer_is_waiting_and_wakes_once() {
        let base = VenueId("base_dex".into());
        let eth = VenueId("eth_dex".into());
        for (slow, fast) in [(&base, &eth), (&eth, &base)] {
            let lanes = CycleState::registered(&[
                (slow.clone(), VenueKind::Dex),
                (fast.clone(), VenueKind::Dex),
            ]);
            let release = Notify::new();
            let blocked = Cell::new(0);
            let healthy = Cell::new(0);
            let mut slow_pass = std::pin::pin!(passes(slow, lanes.lane(slow).unwrap(), || async {
                blocked.set(blocked.get() + 1);
                release.notified().await;
                None
            }));
            let mut fast_pass = std::pin::pin!(passes(fast, lanes.lane(fast).unwrap(), || async {
                healthy.set(healthy.get() + 1);
                None
            }));
            lanes.changed(slow);
            assert!(slow_pass.as_mut().now_or_never().is_none());
            assert!(fast_pass.as_mut().now_or_never().is_none());
            assert_eq!((blocked.get(), healthy.get()), (1, 0));
            for _ in 0..8 {
                lanes.changed(slow);
            }
            for expected in 1..=3 {
                lanes.changed(fast);
                assert!(fast_pass.as_mut().now_or_never().is_none());
                assert_eq!((blocked.get(), healthy.get()), (1, expected));
            }
            release.notify_one();
            assert!(slow_pass.as_mut().now_or_never().is_none());
            release.notify_one();
            assert!(slow_pass.as_mut().now_or_never().is_none());
            assert_eq!((blocked.get(), healthy.get()), (2, 3));
        }
    }
}
