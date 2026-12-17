//! Файл: core/proceeds_pot.rs
//! Что делает: решение 571 (Т1 изменён Тиграном 17.12.2026; Н17, И2, З2) — копилка выручки циклов DEX ↔ DEX:
//! единственный владелец записи вида `proceeds_pot` в core_state файла учёта (persist.rs), id = площадка·кошелёк·база.
//! Строки — (id сделки цикла, количество базы, оценка в USD-монете сети на закрытии); converting — id сделки обмена в
//! полёте; reserved — сумма базы, отданная обмену (резерв И2 до исхода: план цикла режима кошелька вычитает её из
//! свободной базы). Все записи — функциями модуля под его замком:
//! - приход credit — из учёта цикла ДО ledger::finish(Closed); память под замком, запись — persist::save_nowait (тот же
//!   писатель файла учёта, что и запись сделки: в файле приход всегда раньше Closed, путь цикла базу не ждёт); повтор
//!   с тем же id сделки — ничего (идемпотентно); ноль и минус — менять нечего;
//! - расход — только обменом (proceeds_convert.rs): start (converting + reserved), done (строки из плана исполненного
//!   обмена снимаются; converting и reserved — None/0).
//!
//! Кто вызывает: core/cycle_fact.rs (credit), core/proceeds_convert.rs, core/restart_convert.rs, core/cycle_plan.rs
//! (reserved), core/ledger_load.rs (load).
//! От чего зависит: persist.rs, deal.rs, cycle_state.rs (память), proceeds_convert.rs (touch — флаг «новое»).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::Mutex;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, VenueId};
use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::{Core, lk};

/// Вид записи в учёте ядра.
pub const KIND: &str = "proceeds_pot";

/// Строка копилки — прибыль одной сделки цикла.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub cycle: String,
    pub qty: Decimal,
    pub usd: Decimal,
    /// Курс натива сети в USD-монете сети на закрытии цикла (газ сделки обмена — в затраты этим курсом).
    #[serde(default)]
    pub native: Decimal,
}

/// Копилка (площадка, кошелёк, база).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pot {
    pub venue: VenueId,
    pub wallet: String,
    pub base: Asset,
    pub rows: Vec<Row>,
    #[serde(default)]
    pub converting: Option<String>,
    #[serde(default)]
    pub reserved: Decimal,
}

impl Pot {
    /// id записи: площадка·кошелёк·база (адрес; без адреса — тикер). Ошибок нет.
    pub fn id(&self) -> String {
        key(&self.venue, &self.wallet, &self.base)
    }

    /// Сумма базы и оценка. Ошибок нет.
    pub fn total(&self) -> (Decimal, Decimal) {
        self.rows
            .iter()
            .fold((Decimal::ZERO, Decimal::ZERO), |(q, u), r| {
                (q + r.qty, u + r.usd)
            })
    }
}

/// Ключ копилки. Ошибок нет.
pub fn key(v: &VenueId, wallet: &str, base: &Asset) -> String {
    let b = base
        .contract
        .map_or_else(|| base.ticker.clone(), |a| format!("{a:#x}"));
    format!("{}·{wallet}·{b}", v.0)
}

/// Память копилок: id → копилка.
#[derive(Default)]
pub struct Pots(Mutex<HashMap<String, Pot>>);

/// Что делает: загрузка копилок при запуске (ledger_load.rs); каждая непустая — флаг «новое» обмену. Ошибок нет (сбой —
/// журнал core.proceeds).
pub async fn load(core: &Core) {
    let deps = &core.inner.deps;
    match super::persist::load::<Pot>(&deps.db, KIND).await {
        Ok(all) => {
            let venues: Vec<VenueId> = all
                .iter()
                .filter(|p| !p.rows.is_empty())
                .map(|p| p.venue.clone())
                .collect();
            lk(&core.inner.cycles.pot.0).extend(all.into_iter().map(|p| (p.id(), p)));
            for v in venues {
                super::proceeds_convert::mark(core, &v);
            }
        }
        Err(e) => {
            let t = format!("Копилки выручки не загружены: {e}");
            deps.log(Level::Error, "core.proceeds", None, t, None).await;
        }
    }
}

/// Что делает: приход прибыли цикла (см. шапку). Принимает: ядро, сделку цикла (площадка, кошелёк, база), количество,
/// оценку, курс натива. Ошибок нет.
pub fn credit(core: &Core, deal: &Deal, qty: Decimal, usd: Decimal, native: Decimal) {
    let Some(w) = deal.dex_account.as_ref() else {
        return;
    };
    if qty <= Decimal::ZERO {
        return;
    }
    let (v, base) = (deal.direction.buy_on.clone(), deal.direction.asset.clone());
    let id = key(&v, &w.0, &base);
    let mut m = lk(&core.inner.cycles.pot.0);
    let p = m.entry(id.clone()).or_insert_with(|| Pot {
        venue: v.clone(),
        wallet: w.0.clone(),
        base,
        rows: Vec::new(),
        converting: None,
        reserved: Decimal::ZERO,
    });
    if p.rows.iter().any(|r| r.cycle == deal.id) {
        return;
    }
    p.rows.push(Row {
        cycle: deal.id.clone(),
        qty,
        usd,
        native,
    });
    super::persist::save_nowait(&core.inner.deps.db, KIND, &id, p);
    drop(m);
    super::proceeds_convert::touch(core, &v);
}

/// Копилки площадки (копии). Ошибок нет.
pub fn of_venue(core: &Core, v: &VenueId) -> Vec<Pot> {
    lk(&core.inner.cycles.pot.0)
        .values()
        .filter(|p| p.venue == *v)
        .cloned()
        .collect()
}

/// Копилка по id (копия). Ошибок нет.
pub fn get(core: &Core, id: &str) -> Option<Pot> {
    lk(&core.inner.cycles.pot.0).get(id).cloned()
}

/// Резерв базы кошелька в идущем обмене (И2: план цикла режима кошелька вычитает его). Ошибок нет.
pub fn reserved(core: &Core, v: &VenueId, wallet: &str, base: &Asset) -> Decimal {
    lk(&core.inner.cycles.pot.0)
        .get(&key(v, wallet, base))
        .map_or(Decimal::ZERO, |p| p.reserved)
}

/// Что делает: обмен начат — converting = id сделки обмена, reserved = q (сохраняется). Принимает: ядро, id копилки,
/// id сделки обмена, сумму. Возвращает: строки копилки на момент начала (план обмена). Ошибки: копилки нет; обмен уже идёт.
pub fn start(core: &Core, pot: &str, deal: &str, q: Decimal) -> Result<Vec<Row>, String> {
    let mut m = lk(&core.inner.cycles.pot.0);
    let p = m.get_mut(pot).ok_or_else(|| format!("копилки {pot} нет"))?;
    if let Some(c) = &p.converting {
        return Err(format!("обмен выручки {c} уже идёт"));
    }
    p.converting = Some(deal.to_string());
    p.reserved = q;
    super::persist::save_nowait(&core.inner.deps.db, KIND, pot, p);
    Ok(p.rows.clone())
}

/// Что делает: исход обмена. Принимает: ядро, id копилки, id сделки обмена, строки исполненного обмена (снимаются; пусто —
/// не исполнен, копилка цела). Ошибок нет (обмен не тот — ничего).
pub fn done(core: &Core, pot: &str, deal: &str, spent: &[String]) {
    let mut m = lk(&core.inner.cycles.pot.0);
    let Some(p) = m.get_mut(pot) else { return };
    if p.converting.as_deref() != Some(deal) {
        return;
    }
    p.rows.retain(|r| !spent.contains(&r.cycle));
    p.converting = None;
    p.reserved = Decimal::ZERO;
    super::persist::save_nowait(&core.inner.deps.db, KIND, pot, p);
}
