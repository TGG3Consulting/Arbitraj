//! Файл: core/proceeds_convert.rs
//! Что делает: решение 571 (Т1 изменён Тиграном 17.12.2026: «после того, как выручка уже лежит на кошельке, находим
//! самый выгодный обмен и меняем на USDT либо USDC — что выбрано в настройке»; Н18, З2, И2) — когда пробовать обмен
//! выручки циклов (копилки proceeds_pot.rs) в валюту dex_dex.proceeds_token. Цикл приоритетнее обмена:
//! - after зовёт задача циклов только после прохода, в котором цикл не дошёл до сделки или сухой сделки
//!   (cycle_watch.rs); синхронно смотрит флаг «новое» площадки (приход в копилку, загрузка при запуске, смена
//!   dex_dex.proceeds_token / dex_dex.convert_gas_max_pct / exec.dex_slippage_pct — watch, кнопка «Обменять сейчас» —
//!   kick) и запускает по ОДНОЙ задаче обмена на кошелёк (tokio::spawn, proceeds_deal.rs) и сразу возвращается —
//!   проход обмена не ждёт;
//! - кошелёк занят в полёте (X > 1: cycle_wallets::free) или его обмен уже идёт — флаг остаётся до следующего прохода;
//!   задача сама занимает кошелёк (cycle_wallets::claim «обмен»), его циклы берут другие свободные кошельки;
//! - неудачи обмена подряд по кошельку; при risk.max_errors_in_row — пауза обмена кошелька до человека («Возобновить
//!   обмен выручки» — resume) и risk.stop «обмен выручки: N неудач подряд»; циклы не останавливаются.
//!
//! Порядок nonce — строгая очередь кошелька (решения 45, 502); висящий обмен отменяет существующий трекер (496/497).
//! Кто вызывает: core/cycle_watch.rs (after, watch), core/proceeds_pot.rs (touch), core/proceeds_deal.rs (failed, ok),
//! интерфейс (kick, resume — api/proceeds.rs), core/proceeds_view.rs (told, last — экран).
//! От чего зависит: proceeds_pot.rs, proceeds_deal.rs, cycle_wallets.rs, wallet_pause.rs, settings, deps.rs.
//! Настройки: dex_dex.proceeds_token, dex_dex.convert_gas_max_pct [площадка DEX] (не заданы — обмена нет, выручка
//! остаётся в базе, причина в журнале core.proceeds один раз на смену); risk.max_errors_in_row [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;


use crate::core::types::VenueId;
use crate::storage::journal::Level;

use super::engine::{Core, lk};

pub use super::proceeds_cfg::{Cfg, cfg, watch};
pub use super::proceeds_pause::{failed, ok, paused, resume};


/// Память обменов площадок.
#[derive(Default)]
pub struct Converts(pub(super) Mutex<Inner>);

#[derive(Default)]
pub(super) struct Inner {
    fresh: HashSet<VenueId>,
    running: HashSet<String>,
    pub(super) fails: HashMap<String, u64>,
    pub(super) paused: HashSet<String>,
    pub(super) told: HashMap<String, String>,
    /// Этап 7: последний исполненный обмен копилки (id копилки → текст) — экран «Копилка выручки» (proceeds_view.rs).
    pub(super) last: HashMap<String, String>,
}

/// Флаг «новое» площадки и толчок задачи циклов. Ошибок нет.
pub fn touch(core: &Core, v: &VenueId) {
    lk(&core.inner.cycles.convert.0).fresh.insert(v.clone());
    core.inner.cycles.changed(v);
}

/// Флаг «новое» без толчка (повтор на следующем проходе — например, монета базы занята сделкой). Ошибок нет.
pub fn mark(core: &Core, v: &VenueId) {
    lk(&core.inner.cycles.convert.0).fresh.insert(v.clone());
}

/// Кнопка «Обменять сейчас»: флаг «новое» и толчок. Ошибок нет.
pub fn kick(core: &Core, v: &VenueId) {
    touch(core, v)
}

/// Ключ кошелька площадки для памяти обмена. Ошибок нет.
pub fn wkey(v: &VenueId, wallet: &str) -> String {
    format!("{}·{wallet}", v.0)
}

/// Что делает: после прохода без цикла — запуск задач обмена (см. шапку). Принимает: ядро, площадку. Ошибок нет.
pub fn after(core: &Core, v: &VenueId) {
    if !lk(&core.inner.cycles.convert.0).fresh.remove(v) {
        return;
    }
    let cfg = match cfg(core, v) {
        Ok(c) => c,
        Err(why) => return tell(core, v, "cfg", why),
    };
    tell(core, v, "cfg", String::new());
    let multi = super::cycle_wallets::multi(core, v);
    let mut again = false;
    for p in super::proceeds_pot::of_venue(core, v) {
        if p.rows.is_empty() || p.converting.is_some() {
            continue;
        }
        let wk = wkey(v, &p.wallet);
        {
            let m = lk(&core.inner.cycles.convert.0);
            if m.paused.contains(&wk) {
                continue;
            }
            if m.running.contains(&wk) {
                again = true;
                continue;
            }
        }
        if multi && !super::cycle_wallets::free(core, v, &p.wallet, false) {
            again = true;
            continue;
        }
        let Some(claim) = super::cycle_wallets::claim(core, v, &p.wallet, Vec::new(), "обмен")
        else {
            again = true;
            continue;
        };
        lk(&core.inner.cycles.convert.0).running.insert(wk.clone());
        let run = Running {
            core: core.clone(),
            wk,
        };
        tokio::spawn(super::proceeds_deal::run(
            core.clone(),
            p.id(),
            cfg.clone(),
            claim,
            run,
        ));
    }
    if again {
        lk(&core.inner.cycles.convert.0).fresh.insert(v.clone());
    }
}

/// Защитник «обмен кошелька идёт»: снимается при любом выходе задачи, в том числе при панике.
pub struct Running {
    core: Core,
    wk: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        lk(&self.core.inner.cycles.convert.0)
            .running
            .remove(&self.wk);
    }
}

/// Что делает: причина «копится» / «обмена нет» — журнал core.proceeds один раз на смену. Принимает: ядро, площадку,
/// предмет (копилка / «cfg»), текст (пусто — сброс). Ошибок нет.
pub fn tell(core: &Core, v: &VenueId, what: &str, why: String) {
    let key = format!("{}:{what}", v.0);
    {
        let mut m = lk(&core.inner.cycles.convert.0);
        if m.told.get(&key) == Some(&why) {
            return;
        }
        m.told.insert(key, why.clone());
    }
    if why.is_empty() {
        return;
    }
    let (c, v) = (core.clone(), v.clone());
    tokio::spawn(async move {
        let t = format!("Обмен выручки DEX ↔ DEX на {}: {why}", v.0);
        c.inner
            .deps
            .log(Level::Info, "core.proceeds", Some(&v.0), t, None)
            .await;
    });
}


