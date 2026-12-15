//! Файл: venues/bsc_dex/dex_venues.rs
//! Что делает: состав площадок DEX процесса из настроек (решение 435, задача 433-к; решение 531 — шаг 6 плана сетей).
//! Один код адаптера обслуживает площадки DEX всех сетей (по одной на сеть, решение 433); какие из них в процессе —
//! только настройка «вся система» dex.venues. Ни одна сеть не особенная: обязательной площадки нет (решение 516 п. 3 —
//! процесс с любым набором сетей, в том числе только Base, без подключений, подписок и настроек BSC).
//! Старая база (без метки новой базы, storage/base_mark.rs; живая база BSC): записи без сети принадлежат bsc (решение
//! 516 п. 9) — её площадка записей без сети bsc_dex всегда первая, dex.venues — площадки СВЕРХ неё (как до решения
//! 531; bsc_dex в списке — повтор). Новая база: dex.venues — полный список (bsc_dex — как любая другая); не задана или
//! пуста — площадок DEX нет.
//! Читается при запуске процесса (main.rs → compose): площадка регистрируется в шлюзе до запуска ядра, смена списка
//! вступает в силу после перезапуска. Первая площадка состава — площадка ошибок без окружения (errors.rs, first).
//! Кто вызывает: main.rs (compose), api/secrets.rs (extra — ключи узла площадок), тесты.
//! От чего зависит: settings (store, read, evm_profiles), ctx_place.rs (BSC_ID — площадка записей без сети старой
//! базы), gateway/registry.rs (занятые id), storage/journal.rs.
//! Настройки: dex.venues (вся система).

use std::sync::OnceLock;

use crate::gateway::registry::Registry;
use crate::settings::scope::Scope;
use crate::settings::store::Store;
use crate::storage::journal::{Journal, Level};

use super::ctx_place::BSC_ID;

/// Имя настройки списка площадок DEX.
pub const SETTING: &str = "dex.venues";

/// Первая площадка DEX состава процесса (compose → all); не задана — bsc_dex (тесты и утилиты без состава).
static FIRST: OnceLock<&'static str> = OnceLock::new();

/// Что делает: пригодные площадки из dex.venues и причины отказов по отдельным записям. Старая база — площадки сверх
/// bsc_dex (bsc_dex в списке — повтор); новая — все записанные. Принимает: настройки. Ошибок нет: отказы — во втором.
pub fn extra(s: &Store) -> (Vec<String>, Vec<String>) {
    let Some(value) = s.get_exact(SETTING, &Scope::Global) else {
        return (vec![], vec![]);
    };
    let Some(list) = value.as_array() else {
        return (
            vec![],
            vec![format!("{SETTING}: ожидается список id площадок DEX")],
        );
    };
    let legacy = s.legacy_base();
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for v in list {
        let Some(id) = v.as_str().map(str::trim) else {
            errors.push(format!("{SETTING}: id площадки должен быть строкой"));
            continue;
        };
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            errors.push(format!("{SETTING}: недопустимый id «{id}»"));
        } else if (legacy && id == BSC_ID) || out.iter().any(|existing| existing == id) {
            errors.push(format!("{SETTING}: повтор площадки «{id}»"));
        } else if let Some(p) = crate::settings::evm_profiles::configured(s, id)
            && let Err(why) = p.ready_as(s, id)
        {
            errors.push(why);
        } else {
            out.push(id.to_string());
        }
    }
    (out, errors)
}

/// Прежняя площадка с данными учёта сохраняет своё имя при конфликте сети или chainId с новым профилем. Сравнение — с
/// площадками состава: в старой базе и с bsc_dex (она всегда в процессе), в новой — только со списком.
pub fn unique_profiles(s: &Store, ids: &mut Vec<String>) -> Vec<String> {
    let anchor = s.legacy_base().then_some(BSC_ID);
    let mut errors = Vec::new();
    let mut conflicts = Vec::new();
    for p in crate::settings::evm_profiles::PROFILES {
        if !ids.iter().any(|id| id == p.venue) {
            continue;
        }
        for id in anchor.into_iter().chain(ids.iter().map(String::as_str)) {
            if id == p.venue {
                continue;
            }
            let scope = Scope::Venue(id.to_string());
            if ["dex.chain", "dex.evm_chain_id"]
                .iter()
                .any(|name| p.overlaps(name, s.get_exact(name, &scope).as_ref()))
            {
                errors.push(format!(
                    "{}: сеть {} или chainId {} уже принадлежит {id}",
                    p.venue, p.chain, p.evm_chain_id
                ));
                conflicts.push(p.venue);
                break;
            }
        }
    }
    ids.retain(|id| !conflicts.contains(&id.as_str()));
    errors
}

/// Что делает: id всех площадок DEX процесса — в старой базе bsc_dex первой, затем `listed`; в новой — `listed` как
/// есть. Строки живут весь процесс (Box::leak — один раз при запуске). Первая площадка запоминается (first).
/// Принимает: старая ли база, пригодные id из dex.venues. Возвращает: срез id (может быть пустым). Ошибок нет.
pub fn all(legacy: bool, listed: Vec<String>) -> &'static [&'static str] {
    let mut ids: Vec<&'static str> = if legacy { vec![BSC_ID] } else { vec![] };
    for s in listed {
        let id: &'static str = Box::leak(s.into_boxed_str());
        ids.push(id);
    }
    if let Some(&first) = ids.first() {
        let _ = FIRST.set(first);
    }
    Box::leak(ids.into_boxed_slice())
}

/// Что делает: первая площадка DEX состава процесса (площадка ошибок без окружения, errors.rs); состав не собирался —
/// bsc_dex, как до решения 531. Ошибок нет.
pub fn first() -> &'static str {
    FIRST.get().copied().unwrap_or(BSC_ID)
}

/// Что делает: состав площадок DEX процесса при запуске (решение 531): dex.venues (extra), отказы — в журнал
/// venue.dex_venues; id, уже занятый площадкой шлюза (биржи зарегистрированы раньше), пропускается (иначе у площадки
/// alone() = false и каналы, виды DEX и справочник читали бы dex.default_chain, ctx_place.rs); конфликт сети профиля
/// (unique_profiles); итог — all. Принимает: настройки, шлюз, журнал. Возвращает: id площадок. Ошибок нет.
pub async fn compose(s: &Store, registry: &Registry, journal: &Journal) -> &'static [&'static str] {
    let (listed, rejected) = extra(s);
    let mut reasons = rejected;
    let mut free: Vec<String> = Vec::with_capacity(listed.len());
    for id in listed {
        let vid = crate::core::types::VenueId(id.clone());
        if registry.get(&vid).await.is_ok() {
            reasons.push(format!(
                "{SETTING}: id «{id}» уже занят площадкой шлюза — пропущен"
            ));
            continue;
        }
        free.push(id);
    }
    reasons.extend(unique_profiles(s, &mut free));
    for why in reasons {
        let _ = journal
            .write(Level::Error, "venue.dex_venues", None, why, None)
            .await;
    }
    all(s.legacy_base(), free)
}
