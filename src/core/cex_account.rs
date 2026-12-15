//! Файл: core/cex_account.rs
//! Что делает: решение 534 (шаг 9 плана сетей; решение 517 п. 7 «у каждой сети свои аккаунты бирж»; вопрос шага 8,
//! вариант «В») — аккаунт биржи, принадлежащий боту одной сети процесса: настройка биржи venue.account_chain = сеть
//! (dex.chain её площадки DEX). Только новая база (старая — не читается, всё как раньше).
//! (1) Изоляция: биржа с аккаунтом сети X работает только в сети X — записи её справочника сетей других сетей теряют
//! адрес (core/net_chain.rs others), значит у неё нет монет, направлений и денег других сетей (деньги сетей на одном
//! аккаунте не смешиваются). Решается при сборке справочника, не на пути сделки.
//! (2) Перевод без сделки (перегон «отдельно», ручной «Перевести»; core/cex_net.rs by_cash): обе биржи с аккаунтом одной
//! сети — сеть перевода она (валюта сети должна быть равна venue.quote_asset бирж), даже если валюта у нескольких сетей
//! процесса одна; аккаунты разных сетей или один общий — отказ с причиной (деньги не переходят между ботами сетей). Ни у
//! одной не задана — как раньше (по валюте; две сети одной валюты — отказ «сеть не выбрать»).
//! Ключи бирж здесь не читаются: настройка — только чья это учётная запись. Один процесс держит один адаптер биржи
//! (один набор ключей): второй аккаунт той же биржи для другой сети — другой процесс (решение 516 п. 2, схема «один
//! сервер = одна сеть»), см. docs/TASKS.md «Шаг 9».
//! (3) Решение 538: правило шлюза «стоп всё» от ошибки такой биржи (сетей в процессе несколько) — стоп только сети
//! аккаунта (core/rules_stop_net.rs).
//! Кто вызывает: core/net_chain.rs (others, affects), core/cex_net.rs (by_cash), core/net_off.rs (cex_gone),
//! core/rules_stop_net.rs (net_of).
//! От чего зависит: chain_rec.rs (метка базы), net_cash.rs (dex_of_tag), settings/net_currency.rs.
//! Настройки: venue.account_chain (по бирже, необязательная).

use crate::core::types::{ChainId, VenueId};
use crate::settings::net_currency;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::engine::Core;

/// Имя настройки «аккаунт биржи — сети».
pub const KEY: &str = "venue.account_chain";

/// Что делает: сеть аккаунта биржи. Принимает: хранилище, биржу. Возвращает: старая база или не задана (пуста) — None.
/// Ошибок нет.
pub fn of(s: &Store, v: &VenueId) -> Option<ChainId> {
    if super::chain_rec::legacy(s) {
        return None;
    }
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    s.text(KEY, at)
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .map(ChainId)
}

/// Что делает: берёт ли биржа записи сети `c` (справочник сетей биржи). Принимает: хранилище, биржу, сеть.
/// Возвращает: аккаунт не привязан — да; привязан — только своя сеть. Ошибок нет.
pub fn keeps(s: &Store, v: &VenueId, c: &ChainId) -> bool {
    of(s, v).is_none_or(|own| own == *c)
}

/// Что делает: сеть перевода без сделки по аккаунтам бирж. Принимает: ядро, биржи, валюту бирж (venue.quote_asset).
/// Возвращает: None — ни у одной биржи аккаунт не привязан (решает прежнее правило по валюте); Some(Ok(сеть)) — у всех
/// аккаунт одной сети и её валюта = `cash`. Ошибки (Some(Err)): аккаунты разных сетей или один общий; валюта сети
/// аккаунта не задана или не `cash`.
pub fn free(
    core: &Core,
    venues: &[&VenueId],
    cash: &str,
) -> Option<Result<Option<ChainId>, String>> {
    let s = &core.inner.deps.settings;
    let own: Vec<(&VenueId, Option<ChainId>)> = venues.iter().map(|v| (*v, of(s, v))).collect();
    if own.iter().all(|(_, c)| c.is_none()) {
        return None;
    }
    let first = own.iter().find_map(|(_, c)| c.clone())?;
    if let Some((v, c)) = own.iter().find(|(_, c)| c.as_ref() != Some(&first)) {
        let at = c.as_ref().map_or(
            "общий (venue.account_chain не задана)".into(),
            |c| format!("сети {c}"),
        );
        return Some(Err(format!(
            "перевод {cash} без сделки: аккаунт {} — {at}, а не сети {first} — деньги между ботами сетей не переходят \
             (решение 534)",
            v.0
        )));
    }
    let net =
        super::net_cash::dex_of_tag(core, Some(&first)).and_then(|d| net_currency::of(s, &d.0));
    Some(match net {
        Ok(n) if n == cash => Ok(Some(first)),
        Ok(n) => Err(format!(
            "перевод {cash} без сделки: аккаунты бирж — сети {first}, а её валюта {n} — конвертаций нет (решения 516, 534)"
        )),
        Err(e) => Err(format!(
            "перевод {cash} без сделки: сеть аккаунтов {first}: {e}"
        )),
    })
}
