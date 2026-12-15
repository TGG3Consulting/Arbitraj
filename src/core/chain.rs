//! Файл: core/chain.rs
//! Что делает: сети ядра (решение 416 — шаг 1; решение 430 — шаг 2 «много DEX», Тигран 19.11.2026: один бот, две сети,
//! по одной площадке DEX на сеть). Сеть — только из настроек площадки DEX (dex.chain); ядро конкретных сетей не знает.
//! **Сеть по умолчанию** (решение 430): у всех площадок DEX одна сеть — она; сетей несколько — dex.default_chain (вся
//! система). Монета сети по умолчанию — всегда `chain: None` (канонический вид, функция tag): записи учёта до решения 416
//! и все ключи BSC (замки, учёт, настройки монет, пары) остаются прежними — переносить базу не нужно. Монета другой сети —
//! `chain: Some(id)`. Площадка DEX сети — dex_of (одна площадка на сеть). Одна площадка DEX — ответы без чтения
//! настроек, как до решения 430 (поведение BSC прежнее).
//! Решение 489: два понятия — «DEX реестра» (dexes: зарегистрирована; сеть площадки и сеть по умолчанию, учёт и история)
//! и «DEX в игре» (core/chain_play.rs: какие сети есть у ядра).
//! Решение 532 (шаг 7): всё выше про «сеть по умолчанию» и None — только старая база (core/chain_rec.rs legacy); в новой
//! базе сети по умолчанию нет: tag/tag_of_dex — всегда Some(сеть), монета без сети — ошибка с причиной (chain_rec::no_net).
//! Кто вызывает: ядро (coin_account, gas_ticker, native, registry_*, rebuild*, transfers, dirctx, net_cash и др.), report/*,
//! api/wallets_dex.rs; тесты tests/core_chain_416.rs, core_chain_430.rs, core_net_chain_489*.rs, net_record_532.rs.
//! От чего зависит: settings (store, read), core/types (Asset, ChainId, VenueId), engine.rs (виды площадок).
//! Настройки: dex.chain (по площадке DEX), dex.default_chain (вся система; только при нескольких сетях).

use crate::core::types::{Asset, ChainId, Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::engine::{Core, rd};

/// Имя настройки сети по умолчанию (решение 430).
pub const DEFAULT: &str = "dex.default_chain";

/// Что делает: сеть площадки DEX (dex.chain). Принимает: хранилище, площадку. Возвращает: id сети.
/// Ошибки: текст — не задана или пуста.
pub fn chain_at(s: &Store, v: &VenueId) -> Result<ChainId, String> {
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let id = s
        .text("dex.chain", at)
        .map_err(|e| format!("{}: {}", v.0, e.message))?;
    if id.trim().is_empty() {
        return Err(format!("{}: dex.chain пуста — задайте id сети", v.0));
    }
    Ok(ChainId(id))
}

/// Что делает: сеть по умолчанию (монеты без сети) по площадкам DEX: одна сеть у всех — она; разные — dex.default_chain,
/// если это сеть одной из площадок. Принимает: хранилище, площадки DEX. Возвращает: id сети.
/// Ошибки: текст — площадок DEX нет; dex.chain не задана; площадки в разных сетях, а dex.default_chain не задана или
/// не сеть ни одной площадки DEX.
pub fn dex_chain(s: &Store, dex: &[VenueId]) -> Result<ChainId, String> {
    if !super::chain_rec::legacy(s) {
        return Err(super::chain_rec::no_net());
    }
    // Явно заданная домашняя сеть подтверждается собственной площадкой. Неподготовленная
    // соседняя площадка не меняет сеть старых записей и не останавливает профили с известной сетью.
    if dex.len() > 1
        && let Ok(d) = s.text(DEFAULT, At::default())
        && dex.iter().any(|v| chain_at(s, v).is_ok_and(|c| c.0 == d))
    {
        return Ok(ChainId(d));
    }
    let mut found: Vec<(VenueId, ChainId)> = vec![];
    for v in dex {
        found.push((v.clone(), chain_at(s, v)?));
    }
    let first = match found.first() {
        None => return Err("площадок DEX нет — сеть монеты неизвестна".into()),
        Some((_, c)) => c.clone(),
    };
    if found.iter().all(|(_, x)| *x == first) {
        return Ok(first);
    }
    match s.text(DEFAULT, At::default()) {
        Ok(d) if found.iter().any(|(_, x)| x.0 == d) => Ok(ChainId(d)),
        Ok(d) => Err(format!(
            "{DEFAULT} = «{d}» — нет площадки DEX этой сети ({found:?})"
        )),
        Err(_) => Err(format!(
            "площадки DEX в разных сетях ({found:?}) — сеть монеты без сети не выбрать: задайте {DEFAULT}"
        )),
    }
}

/// Что делает: сеть монеты — своя (Asset.chain) или сеть по умолчанию (dex_chain). Принимает: хранилище, площадки DEX,
/// монету. Возвращает: id сети. Ошибки: как у dex_chain.
pub fn of(s: &Store, dex: &[VenueId], a: &Asset) -> Result<ChainId, String> {
    match &a.chain {
        Some(c) => Ok(c.clone()),
        None => dex_chain(s, dex),
    }
}

/// Что делает: канонический вид сети монеты (решение 430): сеть по умолчанию — None, иначе Some(сеть).
/// Принимает: хранилище, площадки DEX, сеть. Возвращает: значение для Asset.chain. Ошибки: как у dex_chain.
pub fn tag(s: &Store, dex: &[VenueId], c: &ChainId) -> Result<Option<ChainId>, String> {
    if !super::chain_rec::legacy(s) {
        return Ok(Some(c.clone()));
    }
    let d = dex_chain(s, dex)?;
    if *c == d {
        Ok(None)
    } else {
        Ok(Some(c.clone()))
    }
}

/// Что делает: площадки DEX РЕЕСТРА (решение 489, «DEX реестра»; venue.enabled не смотрится) — на нём сеть площадки и
/// сеть по умолчанию: выключенная площадка знает свою сеть и не становится сетью по умолчанию. Какие сети в игре —
/// chain_play.rs (active_dexes). Принимает: ядро. Ошибок нет.
pub fn dexes(core: &Core) -> Vec<VenueId> {
    rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Dex)
        .map(|(v, _)| v.clone())
        .collect()
}

/// Что делает: площадка DEX сети монеты (сеть `chain` в каноническом виде: None — сеть по умолчанию). Одна площадка DEX
/// — она, без чтения настроек (как до решения 430). Принимает: хранилище, площадки DEX, сеть монеты.
/// Возвращает: площадку. Ошибки: текст — площадок DEX нет; сети нет ни у одной; у сети две площадки DEX.
pub fn dex_of(s: &Store, dex: &[VenueId], chain: Option<&ChainId>) -> Result<VenueId, String> {
    if let [one] = dex
        && chain.is_none()
        && super::chain_rec::legacy(s)
    {
        return Ok(one.clone());
    }
    let want = match chain {
        Some(c) => c.clone(),
        None => dex_chain(s, dex)?,
    };
    let mut hit = dex
        .iter()
        .filter(|v| chain_at(s, v).is_ok_and(|c| c == want));
    match (hit.next(), hit.next()) {
        (Some(v), None) => Ok(v.clone()),
        (None, _) => Err(format!("нет площадки DEX сети {want} (dex.chain)")),
        (Some(a), Some(b)) => Err(format!(
            "у сети {want} две площадки DEX ({}, {}) — одна площадка DEX на сеть",
            a.0, b.0
        )),
    }
}

/// Что делает: сеть монеты по площадкам DEX ядра. Принимает: ядро, монету. Возвращает: id сети. Ошибки: как у dex_chain.
pub fn of_core(core: &Core, a: &Asset) -> Result<ChainId, String> {
    of(&core.inner.deps.settings, &dexes(core), a)
}

/// Что делает: площадка DEX сети монеты (dex_of). Принимает: ядро, монету. Ошибки: как у dex_of.
pub fn dex_of_asset(core: &Core, a: &Asset) -> Result<VenueId, String> {
    dex_of(&core.inner.deps.settings, &dexes(core), a.chain.as_ref())
}

/// Что делает: площадка DEX сети по умолчанию — замена «первой DEX» (бывший Core::dex_id): кошельки, пара «DEX ↔ DEX»
/// сети по умолчанию. Принимает: ядро. Возвращает: площадку; None — DEX нет или сеть по умолчанию не выбрать.
/// Ошибок нет.
pub fn default_dex(core: &Core) -> Option<VenueId> {
    dex_of(&core.inner.deps.settings, &dexes(core), None).ok()
}

/// Что делает: сеть площадки DEX в каноническом виде (None — сеть по умолчанию). Площадок DEX в реестре не больше одной —
/// None без чтения настроек. Решение 489: по реестру (dexes) — выключенная площадка тоже знает свою сеть (её сделки и учёт);
/// в игре ли площадка — chain_play::in_play. Принимает: ядро, площадку DEX. Ошибки: как у chain_at / dex_chain.
pub fn tag_of_dex(core: &Core, v: &VenueId) -> Result<Option<ChainId>, String> {
    let dex = dexes(core);
    let s = &core.inner.deps.settings;
    // Площадок DEX в реестре не больше одной — сеть одна, это сеть по умолчанию (как до решения 430; только старая база).
    // Реестр бывает пуст (тесты на записанных данных, площадка ещё не зарегистрирована): ответ тот же, без настроек.
    if dex.len() <= 1 && super::chain_rec::legacy(s) {
        return Ok(None);
    }
    tag(s, &dex, &chain_at(s, v)?)
}

/// Что делает: сеть направления (решение 430) — сеть его монеты: биржа ↔ DEX — сеть DEX, биржа ↔ биржа — сеть перевода.
/// Принимает: ядро, направление. Возвращает: id сети. Ошибки: как у dex_chain.
pub fn of_dir(core: &Core, d: &Direction) -> Result<ChainId, String> {
    // До раздельных задач циклы сохраняли None даже у другой сети (старая база; в новой — сеть в записи).
    if d.buy_on == d.sell_on
        && d.asset.chain.is_none()
        && super::chain_rec::legacy(&core.inner.deps.settings)
    {
        if let Some(p) = crate::settings::evm_profiles::profile(&d.buy_on.0) {
            return Ok(ChainId(p.chain.to_owned()));
        }
        if dexes(core).contains(&d.buy_on) {
            return chain_at(&core.inner.deps.settings, &d.buy_on);
        }
    }
    of_core(core, &d.asset)
}

/// Виды площадок реестра для сети (решение 430; правило старой и новой базы — core/chain_rec.rs).
pub use super::chain_rec::kinds_in;
