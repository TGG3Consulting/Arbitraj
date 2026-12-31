//! Файл: core/cash_return_split.rs
//! Что делает: решение 227 — части возврата выручки USDT закрытой сделки, продававшей на НЕСКОЛЬКИХ площадках (живой
//! случай 20261108104958308JCT: часть на Bitget, остаток перегнан на DEX и продан там). Часть = площадка выручки
//! (кроме площадки покупки), сумма = выручка продаж там минус их комиссия в котируемой монете этой площадки
//! (cash_return_parts::split); решение 587 — и ввод человека «Продано вручную» на своей площадке. Ветка usdt_return_skip —
//! только старые записи (решения 100, 224): выручку человека бот не перегоняет. Частей нет («Продать и перегнать», всё продано на
//! площадке покупки) — журнал «перегон не нужен».
//! Решение 770: у сделки со снимком валют части считает by_currency — по площадке и валюте.
//! Кто вызывает: core/cash_return_deal.rs (prepare).
//! От чего зависит: cash_return_parts.rs, cash_return_deal.rs (not_returned, no_need, quote_of), deal.rs.
//! Настройки: venue.quote_asset (по площадке части, через cash_return_deal::quote_of).

use rust_decimal::Decimal;

use crate::core::types::VenueId;

use super::cash_return_parts::{self as parts, Spot};
use super::deal::Deal;
use super::engine::Core;

/// Часть возврата к отправке: место, сумма, валюта выручки (None — в записи не названа: её узнаёт cash_return_drift.rs sign).
#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    pub from: Spot,
    pub amount: Decimal,
    pub cur: Option<String>,
}

impl From<(VenueId, Decimal)> for Share {
    fn from((from, amount): (VenueId, Decimal)) -> Self {
        Self { from: Spot { at: from, no: None }, amount, cur: None }
    }
}

/// Решение 770: части сделки со снимком валют — по площадке и валюте, подписанные: каждая валюта едет, ждёт и держит деньги сама. Вторая валюта той же площадки — часть с
/// номером. Деньги на площадке покупки в валюте покупки уже дома, в другой — обмен на месте. Принимает: ядро, сделку, её выручку (cash_return_parts.rs money). Ошибок нет.
pub(super) async fn by_currency(core: &Core, deal: &Deal, all: Vec<parts::Money>) -> Vec<Share> {
    let mut out: Vec<Share> = vec![];
    for m in all.into_iter().filter(|m| !super::cash_return_way::home(deal, &m.at, &m.cur)) {
        let before = out.iter().filter(|x| x.from.at == m.at).count();
        let no = u32::try_from(before + 1).ok().filter(|n| *n > 1);
        out.push(Share { from: Spot { at: m.at, no }, amount: m.amount, cur: Some(m.cur) });
    }
    if out.is_empty() && deal.return_usdt {
        super::cash_return_deal::no_need(core, deal).await;
    }
    out
}

/// Части возврата сделки с продажами на нескольких площадках. Принимает: ядро, сделку (страховка и записи хронологии
/// пишутся в неё). Возвращает: [(откуда, сумма)] — пусто, если возврата нет. Ошибок нет.
pub async fn parts(core: &Core, deal: &mut Deal) -> Vec<(VenueId, Decimal)> {
    let out = parts::split(deal, |v| super::cash_return_deal::quote_of(core, v));
    if let Some(why) = deal.usdt_return_skip.clone() {
        // В sells — только продажи бота; всё сверх их выручки в deal.proceeds — ввод человека («Продано вручную»).
        let bot: Decimal = parts::sell_venues(deal)
            .iter()
            .map(|v| parts::sold_at(deal, v))
            .sum();
        // Сырая выручка в монетах площадок (решение арбитра 29.11.2026, proceeds_ledger.rs): bot — тоже сырая.
        let human = match super::proceeds_ledger::cash(deal) {
            Ok(all) => all - bot,
            Err(why) => {
                super::cash_return_deal::unsummed(core, deal, &why).await;
                return vec![];
            }
        };
        if out.is_empty() {
            if human > Decimal::ZERO {
                let at = deal.at.clone();
                super::cash_return_deal::not_returned(core, deal, human, &at, super::cash_return_state::Why::unsent(&why)).await;
            }
            return out;
        }
        if human > Decimal::ZERO {
            let sum: Decimal = out.iter().map(|p| p.1).sum();
            // Аудит Base/Ethereum: монета площадки, где выручка человека (quote_unit.rs).
            let unit = super::quote_unit::of(core, &deal.at);
            deal.note(format!(
                "Сделка {}: выручку человека {human} {unit} бот не перегоняет ({why}); перегоняется выручка продаж бота {sum} по частям (решения 224, 227)",
                deal.id
            ));
        }
        return out;
    }
    if out.is_empty() && deal.return_usdt {
        super::cash_return_deal::no_need(core, deal).await;
    }
    out
}
