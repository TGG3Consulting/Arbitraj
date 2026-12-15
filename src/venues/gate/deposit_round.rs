//! Файл: venues/gate/deposit_round.rs
//! Что делает: один круг фонового обновления сведений депозита Gate (deposit_info.rs, решение 143): запросы адреса
//! депозита по плану (deposit_plan.rs plan_by) — каждая монета в СВОЕЙ сети (решение 535), с паузой между запросами;
//! имя сети Gate монеты подписки (net_of); текст итога круга для журнала (summary).
//! Вынесено из deposit_info.rs (решение 535, ориентир 200 строк на файл).
//! Кто вызывает: deposit_info.rs.
//! От чего зависит: deposit_addr.rs, deposit_plan.rs, wallet.rs (Networks), ctx.rs, gateway/own_nets.rs.
//! Настройки: имена своих сетей [gate] (gateway/own_nets.rs name_of: venue.<сеть>_network).
//!
//! Официальная документация https://www.gate.com/docs/developers/apiv4/en/ : «Generate currency deposit address»
//! GET /wallet/deposit_address?currency= (min_deposit_amount, multichain_addresses[].chain, min_confirms).

use std::collections::HashSet;
use std::time::Duration;

use crate::core::types::Asset;
use crate::gateway::own_nets::{self, OwnNets};

use super::ctx::Ctx;
use super::deposit_addr::{self, DepositAddrs};
use super::deposit_plan::{Plan, stops_round, transient};
use super::wallet::Networks;

/// Сколько монет со сбоем показывать в записи журнала (остальные — числом). Не настройка: формат текста записи.
const SHOW_FAILED: usize = 10;

/// Итог одного круга.
#[derive(Default)]
pub(super) struct Round {
    pub ok: usize,
    pub failed: Vec<String>,
    /// Монеты со сбоем временной причины (и не спрошенные после «секреты закрыты») — в повтор.
    pub retry: HashSet<String>,
    /// Не спрошены: круг прекращён (секреты закрыты).
    pub skipped: usize,
}

/// Что делает (решение 535): имя сети Gate монеты подписки — как core/transfers.rs own_name: монета без сети в старой
/// базе — сеть BSC (venue.bsc_network, как раньше), в новой — нет; монета с сетью — venue.<сеть>_network
/// (own_nets::name_of). Принимает: окружение, свои сети, монету. Возвращает: имя или None (не задано). Ошибок нет.
pub(super) fn net_of(ctx: &Ctx, own: &OwnNets, a: &Asset) -> Option<String> {
    match &a.chain {
        None if ctx.settings.legacy_base() => Some(own.bsc().to_string()),
        None => None,
        Some(c) => own_nets::name_of(&ctx.settings, ctx.at(), Some(c)).ok(),
    }
}

/// Что делает: запросы адреса депозита по плану (монета — в своей сети) с паузой `gap` между ними. Принимает:
/// окружение, справочник сетей, кэш адресов, план, паузу. Возвращает: итог круга. Ошибок нет (сбои — в итог).
pub(super) async fn round(
    ctx: &Ctx,
    nets: &Networks,
    addrs: &DepositAddrs,
    p: &Plan,
    gap: Duration,
) -> Round {
    let ask = &p.ask;
    let mut r = Round::default();
    for (i, (a, net)) in ask.iter().zip(&p.nets).enumerate() {
        match deposit_addr::fetch(ctx, addrs, nets, a, net).await {
            Ok(_) => r.ok += 1,
            Err(e) => {
                if transient(e.code) {
                    r.retry.insert(a.ticker.clone());
                }
                r.failed.push(format!("{} ({})", a.ticker, e.message));
                if stops_round(e.code) {
                    let rest = &ask[i + 1..];
                    r.retry.extend(rest.iter().map(|b| b.ticker.clone()));
                    r.skipped = rest.len();
                    break;
                }
            }
        }
        tokio::time::sleep(gap).await;
    }
    r
}

/// Текст итога круга. Принимает: полный ли круг, план, итог, старая ли база (текст «сети BSC» — как раньше).
/// Возвращает: строку. Ошибок нет.
pub(super) fn summary(full: bool, p: &Plan, r: &Round, legacy: bool) -> String {
    let what = if full {
        ""
    } else {
        " (повтор после сбоя)"
    };
    let mut m = format!("Сведения депозита Gate{what}: получены по {} монетам", r.ok);
    if !r.failed.is_empty() {
        let shown: Vec<&str> = r
            .failed
            .iter()
            .take(SHOW_FAILED)
            .map(String::as_str)
            .collect();
        m.push_str(&format!(
            ", сбой у {}: {}",
            r.failed.len(),
            shown.join("; ")
        ));
        if r.failed.len() > SHOW_FAILED {
            m.push_str(&format!(" и ещё {}", r.failed.len() - SHOW_FAILED));
        }
    }
    if r.skipped > 0 {
        m.push_str(&format!("; круг прекращён, не спрошены ещё {}", r.skipped));
    }
    if p.closed > 0 || p.no_bsc > 0 {
        let w = if legacy { "BSC" } else { "монеты" };
        m.push_str(&format!(
            "; не спрашивались: ввод в сети {w} закрыт — {}, сети {w} нет — {}",
            p.closed, p.no_bsc
        ));
    }
    if p.no_name > 0 {
        m.push_str(&format!(
            "; не спрашивались: имя сети монеты у Gate не задано (venue.<сеть>_network) — {}",
            p.no_name
        ));
    }
    if !r.retry.is_empty() {
        m.push_str(&format!(
            "; повтор {} монет — как только справочник Gate снова получен (разблокировка секретов, связь)",
            r.retry.len()
        ));
    }
    m
}
