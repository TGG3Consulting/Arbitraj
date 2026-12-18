//! Файл: core/proceeds_view.rs
//! Что делает: решение 571 (этап 7, design 13 «Копилка выручки») — представление копилок выручки площадки для экрана:
//! по (кошелёк, база) — сколько базы и оценка в USD-монете сети, строк (циклов), состояние (копится / обменивается /
//! пауза / не задана валюта), последняя причина «копится» (газ обмена, «окупится от» — текст proceeds_quote.rs из памяти
//! tell, без нового расчёта), резерв идущего обмена и последний исполненный обмен. Только чтение памяти ядра; кнопки
//! «Обменять сейчас» и «Возобновить обмен выручки» — proceeds_convert::kick / resume (api/proceeds.rs).
//! remember — запись «последний обмен» из исхода сделки обмена (proceeds_settle.rs), только память экрана.
//! Кто вызывает: api/proceeds.rs (view), core/proceeds_settle.rs (remember).
//! От чего зависит: proceeds_pot.rs (of_venue), proceeds_convert.rs (память told / last, paused), proceeds_cfg.rs (cfg).
//! Настройки: dex_dex.proceeds_token, dex_dex.convert_gas_max_pct (через cfg — только чтобы показать валюту и причину).

use rust_decimal::Decimal;
use serde::Serialize;

use crate::core::types::{Asset, VenueId};

use super::engine::{Core, lk};

/// Копилка для экрана.
#[derive(Debug, Clone, Serialize)]
pub struct PotView {
    pub id: String,
    pub wallet: String,
    pub base: Asset,
    /// Сумма базы и оценка в USD-монете сети на закрытии циклов.
    pub qty: Decimal,
    pub usd: Decimal,
    /// Сколько циклов в копилке.
    pub cycles: usize,
    /// «копится» / «обменивается» / «пауза» / «не задана валюта».
    pub state: &'static str,
    /// Последняя причина «копится» (журнал core.proceeds) — пусто, если причины не было.
    pub reason: Option<String>,
    /// id сделки обмена в полёте и резерв базы под неё (И2).
    pub converting: Option<String>,
    pub reserved: Decimal,
    /// Последний исполненный обмен этой копилки (с запуска процесса).
    pub last: Option<String>,
}

/// Копилки площадки и общая настройка.
#[derive(Debug, Clone, Serialize)]
pub struct View {
    /// Валюта обмена (тикер) и доля газа, % — если настройки заданы верно.
    pub currency: Option<String>,
    pub gas_max_pct: Option<Decimal>,
    /// Почему обмена нет (не задана / неверна dex_dex.proceeds_token или dex_dex.convert_gas_max_pct).
    pub cfg_error: Option<String>,
    pub pots: Vec<PotView>,
}

/// Что делает: копилки площадки для экрана (см. шапку). Принимает: ядро, площадку. Ошибок нет.
pub fn view(core: &Core, v: &VenueId) -> View {
    let cfg = super::proceeds_convert::cfg(core, v);
    let cfg_error = cfg.as_ref().err().cloned();
    let pots = super::proceeds_pot::of_venue(core, v)
        .into_iter()
        .map(|p| {
            let id = p.id();
            let (qty, usd) = p.total();
            let (reason, last) = {
                let m = lk(&core.inner.cycles.convert.0);
                let r = m.told.get(&format!("{}:{id}", v.0)).filter(|t| !t.is_empty()).cloned();
                (r, m.last.get(&id).cloned())
            };
            let state = if super::proceeds_convert::paused(core, v, &p.wallet) {
                "пауза"
            } else if p.converting.is_some() {
                "обменивается"
            } else if cfg_error.is_some() {
                "не задана валюта"
            } else {
                "копится"
            };
            PotView {
                id,
                wallet: p.wallet,
                base: p.base,
                qty,
                usd,
                cycles: p.rows.len(),
                state,
                reason,
                converting: p.converting,
                reserved: p.reserved,
                last,
            }
        })
        .collect();
    View {
        currency: cfg.as_ref().ok().map(|c| c.ticker.clone()),
        gas_max_pct: cfg.as_ref().ok().map(|c| c.gas_max_pct),
        cfg_error,
        pots,
    }
}

/// Что делает: «последний обмен» копилки — текст исполненного обмена (proceeds_settle.rs). Принимает: ядро, id копилки,
/// id сделки обмена, текст. Ошибок нет.
pub fn remember(core: &Core, pot: &str, deal: &str, text: String) {
    lk(&core.inner.cycles.convert.0)
        .last
        .insert(pot.to_string(), format!("{deal}: {text}"));
}
