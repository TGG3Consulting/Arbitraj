//! Файл: core/transfer_tax.rs
//! Что делает: налог перевода монеты при выводе с биржи (решение 118, Я-3). Источник — проверка налогов любой
//! DEX-площадки по адресу контракта (market.coin_check, TokenTaxes.transfer_pct; несколько DEX — наибольший).
//! Неизвестен: получатель — DEX — ошибка (проверка там обязательна, монета без неё в чёрном списке); биржа ↔ биржа —
//! по настройке cex_cex.untaxed_ok («да» — 0, «нет» или не задана — направления нет). Нативная монета — 0.
//! Решение 277: налог перевода котируемой монеты (USDT) — тоже замер: проверка налогов служебной монеты DEX
//! (venues/bsc_dex/check/service_tax.rs) шлёт ядру CoinCheck USDT; is_quote — такая проверка (её нет в справочнике монет).
//! Замер USDT действует только для получателя-DEX (возврат биржа → кошелёк DEX): для получателя-биржи налог USDT —
//! как до решения 277 (cex_cex.untaxed_ok), т. к. события биржи приходят без хеша и сопоставляются только по сумме.
//! Кто вызывает: core/dirctx.rs (налог вывода с A в расчёте), credit_expect.rs (ожидаемый приход),
//! credit_shortfall.rs (недостача зачисления), relay_value.rs (оценка перегона застрявшей монеты), transfers.rs,
//! rebuild_blacklist.rs (направления биржа ↔ биржа, measured), tick.rs (is_quote).
//! Аудит 28.11.2026 (Base/Ethereum): котируемая монета — и расчётный токен площадки DEX (USDC на Base,
//! settlement_market::configured): правило решения 277 и быстрый путь tick.rs — как у USDT.
//! Решение 495 (29.11.2026): исключение решения 277 — только для перегона денег (Carry::Cash: возврат USDT, перевод
//! расчётной монеты денежного круга). Монета — предмет сделки (Carry::Deal: вывод с биржи A направления, перегон
//! застрявшей монеты) — налог по замеру, как у любой монеты, даже если это тот же адрес (USDC Base биржа ↔ биржа).
//! is_quote — только проверка служебной монеты, которой нет в справочнике монет (USDC Base в справочнике есть).
//! От чего зависит: market_state.rs (проверки налогов), native.rs, engine.rs, chain.rs, settlement_market.rs, settings.
//! Настройки: cex_cex.untaxed_ok (вся система, необязательная).

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{Asset, CheckState, CoinCheck, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::engine::{Core, rd};
use super::market_state::MarketState;

/// Текст причины «налог не измерен» для биржа ↔ биржа (виден на «Монетах» и в отказе расчёта).
pub const UNMEASURED: &str = "налог перевода не измерен (ни одна DEX не проверила монету) — биржа ↔ биржа \
                              не торгуется, пока cex_cex.untaxed_ok не «да»";

/// Что переводится (решение 495): Deal — монета сделки направления (вывод с биржи A, перегон застрявшей монеты —
/// transfers::send_trade); Cash — перегон денег (возврат USDT — transfers::send_as, перевод расчётной монеты денежного
/// круга — transfers::send_settlement). Решение 277 (получатель-биржа — без замера котируемой монеты) — только у Cash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carry {
    /// Монета — предмет сделки: налог перевода по замеру, как у любой монеты.
    Deal,
    /// Перегон денег (USDT/USDC возврата и денежного круга): правило решения 277.
    Cash,
}

/// Измеренный налог перевода токена, %: наибольший из проверок налогов всех DEX-площадок. None — не измерен.
/// Принимает: рынок, площадки с видом, адрес токена. Ошибок нет.
pub fn measured(
    market: &MarketState,
    kinds: &[(VenueId, VenueKind)],
    token: Address,
) -> Option<Decimal> {
    kinds
        .iter()
        .filter(|(_, k)| *k == VenueKind::Dex)
        .filter_map(
            |(v, _)| match market.coin_check(v, token).map(|c| &c.taxes) {
                Some(CheckState::Known(t)) => Some(t.transfer_pct),
                _ => None,
            },
        )
        .max()
}

/// Решение 277: проверка налогов котируемой монеты (адрес USDT ядра, core/inner.rs usdt) — нужна только налогу
/// перевода (measured), не справочнику монет и не экрану «Монеты» (USDT там нет). Решение 495: служебная монета, которая
/// есть в справочнике монет своей сети (USDC Base — монета бирж, торгуется биржа ↔ биржа), — как любая монета: экрану
/// и пересборке справочника (иначе отметка «налог не измерен» держится до чужой пересборки). Принимает: ядро, проверку.
/// Возвращает: да — проверка служебной монеты вне справочника; адрес USDT ядру ещё не известен — нет. Ошибок нет.
pub fn is_quote(core: &Core, c: &CoinCheck) -> bool {
    c.asset
        .contract
        .is_some_and(|t| quote_token(core, t) && !registered(core, &c.asset, t))
}

/// Монета с этим адресом и сетью есть в справочнике монет (карта адрес → монеты, ticker_index.rs). Ошибок нет.
fn registered(core: &Core, asset: &Asset, token: Address) -> bool {
    rd(&core.inner.tickers)
        .by_tokens((token, token))
        .iter()
        .any(|a| a.chain == asset.chain)
}

/// Адрес — USDT ядра (core/inner.rs usdt) или расчётный токен площадки DEX (аудит 28.11.2026: USDC на Base —
/// venue.quote_asset + dex.settlement_contract, settlement_market::configured; его налоги меряет та же проверка
/// служебной монеты). Адрес ещё не известен — нет. Ошибок нет.
fn quote_token(core: &Core, token: Address) -> bool {
    // Решение 430: USDT любой сети (сеть по умолчанию — Inner.usdt, другие — Inner.usdt_other). Замки — по одному,
    // отпускаются до чтения настроек ниже.
    let usdt = rd(&core.inner.usdt).as_ref().is_ok_and(|u| *u == token);
    if usdt || rd(&core.inner.usdt_other).values().any(|u| *u == token) {
        return true;
    }
    // Решение 770: другие валюты бирж со списком (registry_chains.rs cash_other); списков нет — пусто.
    if rd(&core.inner.cash_addr).values().any(|u| *u == token) {
        return true;
    }
    super::chain::dexes(core).iter().any(|dex| {
        super::settlement_market::configured(core, dex)
            .is_ok_and(|a| a.is_some_and(|a| a.contract == Some(token)))
    })
}

/// Можно ли биржа ↔ биржа без измеренного налога (cex_cex.untaxed_ok = да). Не задана — нет. Ошибок нет.
pub fn untaxed_ok(s: &Store) -> bool {
    s.flag("cex_cex.untaxed_ok", At::default()).unwrap_or(false)
}

/// Налог перевода при выводе с биржи на площадку `to`, %. Принимает: ядро, получателя, монету, что переводится.
/// Возвращает: процент (0 — нативная монета или биржа ↔ биржа с cex_cex.untaxed_ok = да).
/// Ошибки: текст — нет адреса контракта; налог не измерен (получатель DEX — проверка не закончена; биржа ↔ биржа —
/// cex_cex.untaxed_ok не «да»). Решение 277: у перегона денег (Carry::Cash) замер котируемой монеты учитывается только
/// у получателя-DEX; у монеты сделки (Carry::Deal) — всегда (решение 495).
pub fn pct(core: &Core, to: &VenueId, asset: &Asset, carry: Carry) -> Result<Decimal, String> {
    // Решение 211 (ревью К1): нативная — по тикеру И адресу обёртки (native::is_native), не любой токен с этим тикером.
    if super::native::is_native(core, asset) {
        return Ok(Decimal::ZERO);
    }
    let token = asset.contract.ok_or_else(|| {
        format!(
            "{}: нет адреса контракта — налог перевода неизвестен",
            asset.ticker
        )
    })?;
    // Решение 430: налог перевода — по проверкам площадок DEX сети монеты (core/chain.rs kinds_in).
    let kinds = super::chain::kinds_in(core, asset.chain.as_ref());
    let to_dex = super::daily_venue::is_dex(core, &to.0);
    // Решение 277 (ревью): замер налога USDT при перегоне денег — только получателю-DEX; получателю-биржи — как до
    // решения 277 (зачисление биржи сопоставляется только по сумме). Решение 495: монета сделки — замер всегда.
    let use_measured = to_dex || carry == Carry::Deal || !quote_token(core, token);
    if use_measured && let Some(p) = measured(&*crate::market_rd!(core.inner.market), &kinds, token)
    {
        return Ok(p);
    }
    if to_dex {
        return Err(format!("{}: налог перевода не проверен", asset.ticker));
    }
    if untaxed_ok(&core.inner.deps.settings) {
        return Ok(Decimal::ZERO);
    }
    Err(format!("{}: {UNMEASURED}", asset.ticker))
}
