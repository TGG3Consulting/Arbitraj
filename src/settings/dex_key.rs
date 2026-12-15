//! Файл: settings/dex_key.rs
//! Что делает: решение 490 — суффикс сети ключа области «DEX» (решение 435/433-з) одним правилом для всех, кто его
//! знает, и проверка ключа «id@сеть», который вводит человек («Добавить DEX» на экране «Настройки»).
//! Правило суффикса (раньше жило только в venues/bsc_dex/ctx_place.rs): площадка DEX в процессе одна — её сеть по
//! умолчанию, суффикса нет, настройки не читаются; несколько — dex.chain площадки равна dex.default_chain → суффикса
//! нет (ключ = id, как все живые настройки BSC), иначе «@» + dex.chain. Площадка (ctx_place dex_suffix), интерфейс
//! (GET /api/venues/{id}/dex-key-suffix, api/dex_key.rs) и проверка ключа (check_net) берут его отсюда — правило одно.
//! Проверка ключа (check_net): «id@сеть» допустим, только если в шлюзе есть площадка DEX, у которой суффикс ровно
//! «@сеть» (её сеть — не сеть по умолчанию). Иначе причина: сеть — сеть по умолчанию (ключ без «@») или площадки DEX
//! этой сети нет. Ключ без «@» и уже существующий ключ (есть хоть одно значение) не проверяются — как
//! check_new_dex_id_len: живые настройки не запираются. Грамматику ключа проверяет scope.rs check_dex_id.
//! Свои ключи площадки (owns, раньше — только venues/bsc_dex/ctx_place.rs own_dex): сети по умолчанию — ключи без «@»,
//! другой сети — оканчивающиеся на её «@сеть». Отбор изменений по области для подписки площадки DEX (place_filter,
//! settings/live.rs Watch::scoped): вся система — да; площадка — только своя; DEX — только свои ключи (суффикс не
//! определить — да, событие не теряется); монета, событие, канал, площадка + тип направления — да (общие для сетей).
//! Решение 532 (шаг 7): правило выше — только старая база (живая база BSC). В новой базе сети по умолчанию нет: суффикс
//! всегда «@» + dex.chain площадки (suffix_in) — ключи сети не зависят от состава процесса («только Base» и «BSC + Base»
//! — одни и те же ключи); новый ключ без «@» — отказ с причиной (check_net).
//! Кто вызывает: venues/bsc_dex/ctx_place.rs (suffix_in, owns, place_filter), api/dex_key.rs (venue_suffix — эндпоинт суффикса),
//! api/settings.rs (check_net — PUT /api/settings), тесты tests/settings_dex_key_490.rs.
//! От чего зависит: settings/store.rs, settings/read.rs (At), settings/scope.rs, settings/live.rs (ScopeFilter),
//! gateway/errors.rs.
//! Настройки: dex.chain [площадка DEX], dex.default_chain [вся система] — только читает.

use std::sync::Arc;

use crate::gateway::errors::GatewayError;

use super::live::ScopeFilter;
use super::read::At;
use super::scope::Scope;
use super::store::Store;

/// Что делает: суффикс ключа области «DEX» площадки (правило — шапка файла).
/// Принимает: одна ли площадка DEX в процессе; чтение dex.chain площадки; чтение dex.default_chain (вызываются, только
/// когда площадок несколько, в этом порядке). Возвращает: None — сеть по умолчанию; Some(«@сеть») — другая сеть.
/// Ошибки: ошибка чтения (не задана dex.chain или dex.default_chain) — как вернул читатель.
pub fn suffix<E>(
    alone: bool,
    own: impl FnOnce() -> Result<String, E>,
    default: impl FnOnce() -> Result<String, E>,
) -> Result<Option<String>, E> {
    if alone {
        return Ok(None);
    }
    let own = own()?;
    let def = default()?;
    if own.trim() == def.trim() {
        return Ok(None);
    }
    Ok(Some(format!("@{}", own.trim())))
}

/// Что делает: решение 532 — суффикс по базе: старая база (`legacy`) — suffix; новая — всегда «@» + dex.chain площадки
/// (сети по умолчанию нет, dex.default_chain не читается). Принимает: старая ли база, остальное — как у suffix.
/// Возвращает: как suffix. Ошибки: ошибка чтения dex.chain (и dex.default_chain в старой базе) — как вернул читатель.
pub fn suffix_in<E>(
    legacy: bool,
    alone: bool,
    own: impl FnOnce() -> Result<String, E>,
    default: impl FnOnce() -> Result<String, E>,
) -> Result<Option<String>, E> {
    if legacy {
        return suffix(alone, own, default);
    }
    Ok(Some(format!("@{}", own()?.trim())))
}

/// Что делает: суффикс ключа области «DEX» площадки по хранилищу настроек — те же чтения, что у окружения адаптера
/// (dex.chain площадки с подстановкой «площадка → система», dex.default_chain «вся система»).
/// Принимает: хранилище, id площадки DEX, одна ли площадка DEX в шлюзе. Возвращает: как suffix.
/// Ошибки: NotConfigured — при нескольких площадках не задана dex.chain или dex.default_chain; Internal — неверный вид.
pub fn venue_suffix(s: &Store, venue: &str, alone: bool) -> Result<Option<String>, GatewayError> {
    let at = At {
        venue: Some(venue),
        coin: None,
    };
    suffix_in(
        s.legacy_base(),
        alone,
        || s.text("dex.chain", at),
        || s.text("dex.default_chain", At::default()),
    )
}

/// Что делает: проверка нового ключа «id@сеть» области «DEX» перед записью (правило — шапка файла).
/// Принимает: хранилище, ключ (уже прошёл check_dex_id), id площадок DEX шлюза.
/// Возвращает: Ok(()) — ключ уже существует, ключ без «@» в старой базе, или есть площадка DEX этой сети не по умолчанию.
/// Ошибки: текст причины — новая база и ключ без «@» (решение 532); сеть по умолчанию (ключ без «@») или нет площадки
/// DEX этой сети (с причинами площадок, у которых суффикс не определить).
pub fn check_net(s: &Store, key: &str, dexes: &[String]) -> Result<(), String> {
    let scope = Scope::Dex(key.to_string());
    if s.all().iter().any(|(_, sc, _)| *sc == scope) {
        return Ok(());
    }
    let Some((_, net)) = key.split_once('@') else {
        // Решение 532: в новой базе ключ без сети никому не принадлежит — отказ с причиной, а не тихая запись.
        if s.legacy_base() {
            return Ok(());
        }
        return Err(format!(
            "Ключ «{key}»: новая база — сети по умолчанию нет, ключ области «DEX» с сетью: «{key}@<dex.chain площадки>» \
             (решение 532)"
        ));
    };
    let want = format!("@{net}");
    let alone = dexes.len() <= 1;
    let mut why: Vec<String> = Vec::new();
    for v in dexes {
        match venue_suffix(s, v, alone) {
            Ok(Some(sfx)) if sfx == want => return Ok(()),
            Ok(None) if chain_of(s, v).as_deref() == Some(net) => {
                return Err(format!(
                    "Ключ «{key}»: сеть «{net}» у площадки {v} — сеть по умолчанию, ключ области «DEX» без «@» \
                     (просто id DEX)"
                ));
            }
            Ok(_) => {}
            Err(e) => why.push(format!("{v}: {}", e.message)),
        }
    }
    let list = if dexes.is_empty() {
        "площадок DEX в шлюзе нет".to_string()
    } else {
        format!("площадки DEX: {}", dexes.join(", "))
    };
    let extra = if why.is_empty() {
        String::new()
    } else {
        format!("; сеть не определить — {}", why.join("; "))
    };
    Err(format!(
        "Ключ «{key}»: нет площадки DEX сети «{net}» ({list}){extra}"
    ))
}

/// Что делает: ключ области «DEX» принадлежит площадке с этим суффиксом (433-з): сети по умолчанию (None) — ключи без
/// «@» (id индексатора «@» не содержат), другой сети — оканчивающиеся на «@сеть». Принимает: ключ, суффикс. Ошибок нет.
pub fn owns(key: &str, suffix: Option<&str>) -> bool {
    match suffix {
        None => !key.contains('@'),
        Some(s) => key.len() > s.len() && key.ends_with(s),
    }
}

/// Что делает: отбор изменений по области для подписки площадки DEX (правило — шапка файла). Суффикс сети читается
/// на каждое изменение области «DEX» — смена dex.chain / dex.default_chain учитывается сразу.
/// Принимает: хранилище, id площадки DEX, одна ли площадка DEX в процессе. Возвращает: фильтр для Watch::scoped.
/// Ошибок нет.
pub fn place_filter(store: Store, venue: String, alone: bool) -> ScopeFilter {
    Arc::new(move |scope: &Scope| match scope {
        Scope::Venue(v) => *v == venue,
        Scope::Dex(key) => match venue_suffix(&store, &venue, alone) {
            Ok(sfx) => owns(key, sfx.as_deref()),
            Err(_) => true,
        },
        Scope::Global
        | Scope::Coin(_)
        | Scope::Event(_)
        | Scope::Channel(_)
        | Scope::VenueDir(_) => true,
    })
}

/// dex.chain площадки без пробелов по краям; None — не задана. Ошибок нет.
fn chain_of(s: &Store, venue: &str) -> Option<String> {
    let at = At {
        venue: Some(venue),
        coin: None,
    };
    s.text("dex.chain", at).ok().map(|c| c.trim().to_string())
}
