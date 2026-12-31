//! Файл: replay/ctx.rs
//! Что делает: этап 6 — контекст направления (core/dirctx.rs DirCtx) и параметры подбора объёма на момент решения без
//! живого ядра, так же, как core/uncapped_recompute_ctx.rs: σ, время в пути, вид возврата USDT — из записанного
//! расчёта; k (profit.price_move_k), h (profit.liquidity_share_h [B]), доля закрытия (profit.closure_share),
//! котируемые монеты (venue.quote_asset), пороги прибыли (money.min_profit_*), size.* — из настроек НА МОМЕНТ
//! (settings_at.rs); бюджет — Calc.size.budget записанного расчёта. Правил пары и данных сети на момент в записи нет —
//! pair_a/pair_b/usdt_b = None (проверки minQty/minNotional и минимумов вывода не идут; сказано в docs/notes/cycle-replay.md).
//! Шаг поиска — 10^-n, n — наибольшее число знаков у количества расчёта и уровней стакана покупки (как
//! uncapped_recompute_cfg.rs step_of). Мягкий срок подбора (решение 345) не ставится: он от часов — прогон без времени.
//! Кто вызывает: replay/run.rs.
//! От чего зависит: core (dirctx, reserve, venue_dir, size_params, size_extra, size_early, cash_chain, coin_key,
//! uncapped_recompute_cfg), settings (Store, evm_profiles), gateway/contract.rs (VenueKind).
//! Настройки: profit.price_move_k, profit.liquidity_share_h, profit.closure_share, venue.quote_asset,
//! money.min_profit_usd, money.min_profit_pct, size.*, dex.settlement_contract.

use rust_decimal::Decimal;

use crate::core::dirctx::DirCtx;
use crate::core::size::Params;
use crate::core::size_params::{cumulative, search_params};
use crate::core::types::{Asset, OrderBook};
use crate::core::uncapped_recompute_cfg::{presence, venue_at};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::calcs::CalcRec;

/// Готовый контекст момента.
pub struct Prepared {
    pub cx: DirCtx,
    pub params: Params,
    pub min_usd: Decimal,
    pub min_pct: Decimal,
}

/// Что делает: контекст и параметры (см. шапку). Принимает: настройки момента, расчёт, вид сторон (true — DEX),
/// стаканы бирж-сторон (None — сторона DEX), цену покупки для оценки объёма. Возвращает: Prepared.
/// Ошибки: текст «нет входа» — не задана настройка, нет бюджета, разные котируемые монеты.
pub fn prepare(
    s: &Store,
    c: &CalcRec,
    dex: (bool, bool),
    books: (Option<&OrderBook>, Option<&OrderBook>),
    price: Decimal,
) -> Result<Prepared, String> {
    let dir = &c.dir;
    let kind = |x: bool| if x { VenueKind::Dex } else { VenueKind::Cex };
    let vd = crate::core::venue_dir::rule(dir, Some(kind(dex.0)), Some(kind(dex.1)));
    let text =
        |n: &str, v: &crate::core::types::VenueId| s.text(n, venue_at(v)).map_err(|e| e.message);
    let (qa, qb) = (
        text("venue.quote_asset", &dir.buy_on)?,
        text("venue.quote_asset", &dir.sell_on)?,
    );
    if qa != qb {
        return Err(format!(
            "разные котируемые монеты ({qa} у {}, {qb} у {})",
            dir.buy_on.0, dir.sell_on.0
        ));
    }
    let dex_venue = if dex.1 {
        Some(&dir.sell_on)
    } else if dex.0 {
        Some(&dir.buy_on)
    } else {
        None
    };
    let contract = match dex_venue {
        Some(v) => crate::settings::evm_profiles::settlement_contract(s, &v.0, "", &qa)?,
        None => None,
    };
    let coin = crate::core::coin_key::scope_id(&dir.asset);
    let coin_at = At {
        venue: None,
        coin: Some(&coin),
    };
    let k = s
        .decimal_coin_dir("profit.price_move_k", vd, coin_at)
        .map_err(|e| e.message)?;
    let h = s
        .decimal("profit.liquidity_share_h", venue_at(&dir.sell_on))
        .map_err(|e| e.message)?;
    if h.is_zero() {
        return Err("profit.liquidity_share_h = 0: глубину B использовать нельзя".into());
    }
    let closure_share = crate::core::reserve::closure_share(s, dir, vd)?;
    let (min_usd, min_pct) = crate::core::venue_dir::thresholds(s, vd)?;
    let budget = c
        .budget
        .filter(|b| *b > Decimal::ZERO)
        .ok_or("бюджет подбора (Calc.size.budget) не записан")?;
    let p = &c.plan;
    let cx = DirCtx {
        dir: dir.clone(),
        units_b_per_a: p.units_b_per_a,
        a: presence(&dir.buy_on, &dir.asset),
        b: presence(&dir.sell_on, &dir.asset),
        net_a: String::new(),
        net_b: String::new(),
        quote: vec![qa.clone(), qb],
        usdt: Asset {
            // Решение 533: биржа ↔ биржа — сеть своего бота (старая база — по умолчанию, новая — сеть монеты).
            chain: crate::core::cash_chain::by_kinds(
                s.legacy_base(),
                dex.0 || dex.1,
                dir.asset.chain.as_ref(),
            ),
            ticker: qa,
            contract,
        },
        cex: vec![],
        sigma: p.sigma,
        transit_s: p.transit_s,
        k,
        h,
        closure_share,
        keep: crate::core::reserve::keep_of(k, p.sigma, p.transit_s),
        sigma_check: None,
        return_per_trade: p.returns(),
        pair_a: None,
        pair_b: None,
        usdt_b: None,
        transfer_tax: None,
        sell_max: None,
        band_a: None,
        band_b: None,
    };
    let asks = books.0.map(|b| b.asks.as_slice()).unwrap_or_default();
    let bids = books.1.map(|b| b.bids.as_slice()).unwrap_or_default();
    let mut params = search_params(
        s,
        step(p.qty, asks),
        budget,
        price,
        cumulative(asks),
        cumulative(bids),
    )?;
    params.early_floor = crate::core::size_early::floor(s, min_usd);
    crate::core::size_extra::apply(s, &mut params, (min_usd, min_pct), None);
    params.ext.by_rules = crate::core::size_rules::on(s);
    Ok(Prepared {
        cx,
        params,
        min_usd,
        min_pct,
    })
}

/// Шаг поиска 10^-n (см. шапку). Ошибок нет.
fn step(qty: Decimal, asks: &[crate::core::types::PriceLevel]) -> Decimal {
    let sc = |x: Decimal| x.normalize().scale();
    let n = asks
        .iter()
        .map(|l| sc(l.qty))
        .fold(sc(qty), u32::max)
        .min(18);
    Decimal::new(1, n)
}
