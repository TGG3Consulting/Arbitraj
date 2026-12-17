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
//! Порядок nonce — строгая очередь кошелька (решения 45, 502); висящий обмен отменяет существующий трекер (496/497).
//! Кто вызывает: core/cycle_watch.rs (after, watch), core/proceeds_pot.rs (touch), core/proceeds_deal.rs (failed, ok),
//! интерфейс (kick, resume — api этапа 7).
//! От чего зависит: proceeds_pot.rs, proceeds_deal.rs, cycle_wallets.rs, wallet_pause.rs, settings, deps.rs.
//! Настройки: dex_dex.proceeds_token, dex_dex.convert_gas_max_pct [площадка DEX] (не заданы — обмена нет, выручка
//! остаётся в базе, причина в журнале core.proceeds один раз на смену); risk.max_errors_in_row [площадка DEX].

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::{Core, lk};

/// Настройки, смена которых ставит флаг «новое».
const WATCHED: [&str; 3] = [
    "dex_dex.proceeds_token",
    "dex_dex.convert_gas_max_pct",
    "exec.dex_slippage_pct",
];

/// Память обменов площадок.
#[derive(Default)]
pub struct Converts(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    fresh: HashSet<VenueId>,
    running: HashSet<String>,
    fails: HashMap<String, u64>,
    paused: HashSet<String>,
    told: HashMap<String, String>,
}

/// Настройки обмена площадки.
#[derive(Debug, Clone)]
pub struct Cfg {
    pub ticker: String,
    pub token: Address,
    pub gas_max_pct: Decimal,
    pub slip_pct: Decimal,
}

/// Что делает: читает настройки обмена. Принимает: ядро, площадку. Ошибки: причина (не задана валюта выручки / доля /
/// допуск / неверный формат «ТИКЕР адрес»).
pub fn cfg(core: &Core, v: &VenueId) -> Result<Cfg, String> {
    let s = &core.inner.deps.settings;
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let t = s
        .text("dex_dex.proceeds_token", at)
        .map_err(|_| "не задана валюта выручки (dex_dex.proceeds_token)")?;
    let mut it = t.split_whitespace();
    let (Some(ticker), Some(addr), None) = (it.next(), it.next(), it.next()) else {
        return Err(format!("dex_dex.proceeds_token «{t}»: нужно «ТИКЕР адрес»"));
    };
    if ticker != "USDT" && ticker != "USDC" {
        return Err(format!(
            "dex_dex.proceeds_token: тикер {ticker} — только USDT или USDC"
        ));
    }
    let token = addr
        .parse()
        .map_err(|e| format!("dex_dex.proceeds_token: адрес {addr}: {e}"))?;
    let gas_max_pct = s
        .decimal("dex_dex.convert_gas_max_pct", at)
        .map_err(|e| e.message)?;
    let slip_pct = s
        .decimal("exec.dex_slippage_pct", at)
        .map_err(|e| e.message)?;
    Ok(Cfg {
        ticker: ticker.to_string(),
        token,
        gas_max_pct,
        slip_pct,
    })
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

/// Что делает: неудача обмена кошелька (C5b): +1; при risk.max_errors_in_row — пауза обмена кошелька и risk.stop.
/// Принимает: ядро, площадку, кошелёк. Ошибок нет.
pub async fn failed(core: &Core, v: &VenueId, wallet: &str) {
    let wk = wkey(v, wallet);
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let max = core
        .inner
        .deps
        .settings
        .integer("risk.max_errors_in_row", at);
    let n = {
        let mut m = lk(&core.inner.cycles.convert.0);
        let n = m.fails.entry(wk.clone()).or_default();
        *n += 1;
        let n = *n;
        if max.as_ref().is_ok_and(|m| n >= *m) && !m.paused.insert(wk.clone()) {
            return;
        }
        n
    };
    if max.is_ok_and(|m| n >= m) {
        let t = format!(
            "Обмен выручки: {n} неудач подряд (risk.max_errors_in_row) — обмен кошелька {wallet} на {} на паузе до \
             «Возобновить обмен выручки»; циклы не останавливаются",
            v.0
        );
        core.inner
            .deps
            .log(Level::Warn, "core.proceeds", Some(&v.0), &t, None)
            .await;
        core.inner.deps.notify("risk.stop", Some(&v.0), &t).await;
    }
}

/// Обмен исполнен — счёт неудач кошелька 0. Ошибок нет.
pub fn ok(core: &Core, v: &VenueId, wallet: &str) {
    lk(&core.inner.cycles.convert.0)
        .fails
        .remove(&wkey(v, wallet));
}

/// Кнопка «Возобновить обмен выручки»: пауза и счёт сняты, флаг «новое». Ошибок нет.
pub fn resume(core: &Core, v: &VenueId, wallet: &str) {
    {
        let mut m = lk(&core.inner.cycles.convert.0);
        m.paused.remove(&wkey(v, wallet));
        m.fails.remove(&wkey(v, wallet));
    }
    touch(core, v);
}

/// Обмен кошелька на паузе (экран). Ошибок нет.
pub fn paused(core: &Core, v: &VenueId, wallet: &str) -> bool {
    lk(&core.inner.cycles.convert.0)
        .paused
        .contains(&wkey(v, wallet))
}

/// Что делает: следит за сменой настроек обмена площадки — флаг «новое». Принимает: ядро, площадку. Ошибок нет.
pub async fn watch(core: Core, v: VenueId) {
    let mut rx = core.inner.deps.changes.subscribe();
    loop {
        match rx.recv().await {
            Ok(c) if WATCHED.contains(&c.name.as_str()) => touch(&core, &v),
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => touch(&core, &v),
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        }
    }
}
