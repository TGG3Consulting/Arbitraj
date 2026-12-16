//! Файл: core/unit_symbols.rs
//! Что делает: решение 561 — память символов токенов сети (symbol() с узла) для признака «единица тикера не
//! подтверждена» (ticker_unit.rs) и фоновое чтение по площадкам DEX. Символ только сравнивается с тикером биржи; числа
//! из него нет (Р2). Читаются только монеты, у которых тикер хотя бы одной биржи начинается с цифры (изменение
//! владельца В1: признак — только у тикера «цифры + символ»), и только те, чьего символа ещё нет в памяти.
//! Задача — одна на площадку DEX (сети независимы: ошибка одной не трогает другие; сеть без узла или без
//! dex.verify_batch — задача кончается, признак держится на сравнении с тикерами других площадок). Ответ «символа нет»
//! (NotString) хранится; сбой узла (NodeFailed) не хранится — повтор на следующем толчке, а толчок идёт на каждой
//! пересборке справочника, в том числе без изменений (правка критика П3). Кеша на диске нет: после перезапуска символы
//! читаются заново, а до этого действует сравнение с тикерами других площадок и показным именем.
//! Паника задачи: отметка «идёт» снимается охраной в Drop — следующий толчок запустит чтение снова.
//! Кто вызывает: core/rebuild.rs (kick), core/ticker_unit.rs (get).
//! От чего зависит: gateway (Venue::token_symbols), core/chain.rs (dex_of_asset), core/engine.rs.
//! Настройки: через шлюз DEX — dex.verify_batch.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, RwLock};

use alloy_primitives::Address;

use crate::core::types::{Asset, VenueId};
use crate::gateway::contract::{SymbolRead, VenueKind};

use super::engine::{Core, lk, rd, wr};

/// Символ токена: Some — строка symbol(); None — у токена символа нет (откат, не строка, пусто).
pub type Sym = Option<String>;

/// Память символов и отметки идущих задач. Писатели: map — только задача своей площадки DEX; running — kick и охрана.
#[derive(Default)]
pub struct Symbols {
    map: RwLock<HashMap<Asset, Sym>>,
    running: Mutex<HashSet<VenueId>>,
}

/// Снимает отметку «идёт» площадки при любом конце задачи (в том числе паника).
struct Running(Core, VenueId);

impl Drop for Running {
    fn drop(&mut self) {
        lk(&self.0.inner.units561.symbols.running).remove(&self.1);
    }
}

/// Что делает: символ токена монеты из памяти. Принимает: ядро, монету. Возвращает: None — ещё не прочитан;
/// Some(None) — символа у токена нет; Some(Some(s)) — символ. Только память. Ошибок нет.
pub(super) fn get(core: &Core, asset: &Asset) -> Option<Sym> {
    rd(&core.inner.units561.symbols.map).get(asset).cloned()
}

/// Что делает: монеты, чьи символы нужно прочитать, по площадкам DEX их сети. Принимает: ядро. Возвращает: площадка
/// DEX → (монета, адрес). Монета без адреса или без DEX своей сети — пропускается. Ошибок нет.
fn wanted(core: &Core) -> HashMap<VenueId, Vec<(Asset, Address)>> {
    let cex: HashSet<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k != VenueKind::Dex)
        .map(|(v, _)| v.clone())
        .collect();
    let coins = rd(&core.inner.coins).live.clone();
    let known = rd(&core.inner.units561.symbols.map);
    let mut out: HashMap<VenueId, Vec<(Asset, Address)>> = HashMap::new();
    for c in coins.iter() {
        let Some(token) = c.asset.contract else { continue };
        let digit = c.presence.iter().any(|p| {
            cex.contains(&p.venue) && p.ticker.starts_with(|ch: char| ch.is_ascii_digit())
        });
        if !digit || known.contains_key(&c.asset) {
            continue;
        }
        if let Ok(dex) = super::chain::dex_of_asset(core, &c.asset) {
            out.entry(dex).or_default().push((c.asset.clone(), token));
        }
    }
    out
}

/// Что делает: толчок чтения символов — по каждой площадке DEX, у которой есть непрочитанные монеты и нет идущей
/// задачи, — фоновая задача. Принимает: ядро. Ошибок нет: сбой шлюза или узла — задача кончается, повтор на
/// следующем толчке.
pub(super) fn kick(core: &Core) {
    for (dex, list) in wanted(core) {
        if !lk(&core.inner.units561.symbols.running).insert(dex.clone()) {
            continue;
        }
        let guard = Running(core.clone(), dex.clone());
        tokio::spawn(async move {
            let core = guard.0.clone();
            let Ok(venue) = core.inner.deps.gw.get(&guard.1).await else {
                return;
            };
            let tokens: Vec<Address> = list.iter().map(|(_, t)| *t).collect();
            let Ok(read) = venue.token_symbols(&tokens).await else {
                return;
            };
            let mut map = wr(&core.inner.units561.symbols.map);
            for ((asset, _), r) in list.into_iter().zip(read) {
                match r {
                    SymbolRead::Symbol(s) => {
                        map.insert(asset, Some(s));
                    }
                    SymbolRead::NotString(_) => {
                        map.insert(asset, None);
                    }
                    SymbolRead::NodeFailed(_) => {}
                }
            }
            drop(map);
            drop(guard);
        });
    }
}
