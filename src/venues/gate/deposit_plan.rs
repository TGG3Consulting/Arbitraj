//! Файл: venues/gate/deposit_plan.rs
//! Что делает: решение 387 — чистая логика фонового круга сведений депозита Gate (deposit_info.rs), без сети:
//! - plan_by: какие монеты подписки спрашивать и в каком порядке. Решение 535: у каждой монеты — СВОЯ сеть Gate
//!   (имя сети монеты, gateway/own_nets.rs; монета BSC старой базы — venue.bsc_network, как раньше). Монета, у которой
//!   по последнему справочнику сетей Gate (GET /spot/currencies, флаг deposit_disabled сети) ввод в её сети закрыт, не
//!   спрашивается: Gate на адрес депозита такой монеты отвечает отказом (живой факт 17.11: «HTTP 400,
//!   INVALID_PARAM_VALUE: deposit disabled» у 728 из 1070 монет; на записи справочника 04.11 ввод в BSC закрыт у 724 из
//!   1075 монет с сетью BSC — tests/gate_real_data.rs), а ядро на такую биржу и так не переводит (Presence::can_receive).
//!   Откроется ввод — монета попадёт в следующий круг сама. Монеты без своей сети в справочнике и без имени сети не
//!   спрашиваются. Справочника ещё нет — спрашиваются все. Порядок: сначала неизвестный минимум, затем — известные
//!   (перепроверка). Монеты, нужные расчёту сейчас, запрашивает ядро (core/deposit_min_ask.rs → deposit_min.rs).
//!   plan — прежний вид (одна сеть на все монеты), для проверок.
//! - pick_net (решение 535): сеть адреса депозита по запросу ядра — первая своя сеть (BSC первой), где он нужен.
//! - transient: сбой «временной» причины (секреты закрыты, связь, срок, лимит) — монета повторяется, как только причина
//!   устранена; иные сбои (ввод закрыт, адреса нет, memo) — до следующего полного круга.
//! - stops_round: секреты закрыты — остальные запросы круга упадут так же; круг прекращается, монеты — в повтор.
//!
//! Минимум Gate — на валюту, не на сеть (min_deposit_amount верхнего уровня DepositAddress; у MultiChainAddressItem
//! только min_confirms — SDK gateapi-python docs/DepositAddress.md, MultiChainAddressItem.md; живая запись
//! tests/data/base_circle_2026-11-29/gate_deposit_address_baseevm.json): один запрос даёт минимум всем сетям монеты.
//!
//! Кто вызывает: deposit_info.rs, deposit_min.rs, tests/gate_deposit_plan.rs, tests/gate_deposit_min_nets.rs.
//! От чего зависит: core/types, gateway/errors.
//! Настройки: нет (имена сетей передаёт вызывающий — gateway/own_nets.rs).

use std::collections::{HashMap, HashSet};

use crate::core::types::{Asset, CoinNetworkInfo};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

/// Что спросить в круге.
#[derive(Debug, Default)]
pub struct Plan {
    /// Монеты к запросу — в порядке запросов.
    pub ask: Vec<Asset>,
    /// Сеть Gate каждой монеты `ask` (тот же порядок) — по ней ищется адрес и подтверждения в ответе.
    pub nets: Vec<String>,
    /// Не спрашиваются: ввод в сети монеты закрыт по справочнику сетей.
    pub closed: usize,
    /// Не спрашиваются: сети монеты в справочнике нет (имя поля — с решения 387, когда сеть была только BSC).
    pub no_bsc: usize,
    /// Не спрашиваются: имя сети монеты у Gate не задано (venue.<сеть>_network, решение 535).
    pub no_name: usize,
}

/// Что делает: план круга с одной сетью `bsc` на все монеты (как до решения 535). Принимает и возвращает — как plan_by.
pub fn plan(
    assets: &[Asset],
    dir: Option<&[CoinNetworkInfo]>,
    bsc: &str,
    known: &dyn Fn(&str) -> bool,
    only: Option<&HashSet<String>>,
) -> Plan {
    plan_by(assets, dir, &|_| Some(bsc.to_string()), known, only)
}

/// Что делает: план круга (см. шапку). Принимает: монеты подписки, последний справочник сетей Gate (None — ещё нет),
/// имя сети Gate монеты (None — не задано), «минимум монеты уже известен», только эти тикеры (повтор после сбоя;
/// None — все). Возвращает: план. Ошибок нет.
pub fn plan_by(
    assets: &[Asset],
    dir: Option<&[CoinNetworkInfo]>,
    net_of: &dyn Fn(&Asset) -> Option<String>,
    known: &dyn Fn(&str) -> bool,
    only: Option<&HashSet<String>>,
) -> Plan {
    // (тикер, сеть) → ввод открыт.
    let open: Option<HashMap<(&str, &str), bool>> = dir.map(|l| {
        l.iter()
            .map(|n| {
                (
                    (n.asset.ticker.as_str(), n.network.as_str()),
                    n.deposit_enabled,
                )
            })
            .collect()
    });
    let mut p = Plan::default();
    let mut later = Vec::new();
    for a in assets {
        if only.is_some_and(|o| !o.contains(&a.ticker)) {
            continue;
        }
        let Some(net) = net_of(a) else {
            p.no_name += 1;
            continue;
        };
        match open
            .as_ref()
            .map(|m| m.get(&(a.ticker.as_str(), net.as_str())).copied())
        {
            Some(None) => {
                p.no_bsc += 1;
                continue;
            }
            Some(Some(false)) => {
                p.closed += 1;
                continue;
            }
            _ => {}
        }
        if known(&a.ticker) {
            later.push((a.clone(), net));
        } else {
            p.ask.push(a.clone());
            p.nets.push(net);
        }
    }
    for (a, n) in later {
        p.ask.push(a);
        p.nets.push(n);
    }
    p
}

/// Сбой временной причины — повторить, как только она устранена. Принимает: код ошибки шлюза. Ошибок нет.
pub fn transient(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::SecretsLocked
            | ErrorCode::Unreachable
            | ErrorCode::Timeout
            | ErrorCode::RateLimited
            | ErrorCode::VenueNotConnected
    )
}

/// Сбой, после которого остальные запросы круга упадут так же (секреты закрыты). Принимает: код. Ошибок нет.
pub fn stops_round(code: ErrorCode) -> bool {
    code == ErrorCode::SecretsLocked
}

/// Что делает (решение 387, ревью Б1): нужен ли запрос адреса депозита по запросу ядра. Не нужен: минимум уже
/// получен; сеть BSC не задана или пуста (подсказка имён сети, ревью Н1); по справочнику ввод в BSC закрыт или сети
/// BSC у монеты нет (`open` = Some(false)); Gate уже отказал в адресе не по временной причине при этом же справочнике.
/// Принимает: известен ли минимум, сеть BSC, ввод в BSC по справочнику (None — справочника нет), был ли отказ.
/// Возвращает: да — запрашивать. Ошибок нет.
pub fn need_fetch(min_known: bool, bsc: &str, open: Option<bool>, refused: bool) -> bool {
    !min_known && !bsc.trim().is_empty() && open != Some(false) && !refused
}

/// Что делает (решение 535): сеть, по которой спросить адрес депозита монеты по запросу ядра, — первая из своих сетей
/// биржи (`names`, BSC первой — gateway/own_nets.rs), для которой need_fetch. Пустое первое имя (старая база, подсказка
/// имён решения 200) — не спрашивать, как раньше (ревью Н1). Монета BSC с открытым вводом — сеть BSC, как раньше.
/// Принимает: известен ли минимум, имена своих сетей, ввод монеты в сети по справочнику, был ли отказ.
/// Возвращает: имя сети или None — запрос не нужен. Ошибок нет.
pub fn pick_net<'a>(
    min_known: bool,
    names: &'a [String],
    open: &dyn Fn(&str) -> Option<bool>,
    refused: bool,
) -> Option<&'a str> {
    if names.first().is_some_and(|n| n.trim().is_empty()) {
        return None;
    }
    names
        .iter()
        .map(String::as_str)
        .find(|&n| need_fetch(min_known, n, open(n), refused))
}

/// Что делает (ревью Б1): итог сетей монеты для приёма — сбой адреса депозита справочник монеты НЕ роняет: сети
/// возвращаются, минимум остаётся неизвестным, сбой отдаётся отдельно (в журнал). Принимает: итог запроса адреса,
/// итог сетей монеты. Возвращает: (сети монеты, сбой адреса). Ошибок нет (ошибка сетей — в первом элементе).
pub fn combine(
    dep: GatewayResult<()>,
    list: GatewayResult<Vec<CoinNetworkInfo>>,
) -> (GatewayResult<Vec<CoinNetworkInfo>>, Option<GatewayError>) {
    (list, dep.err())
}
