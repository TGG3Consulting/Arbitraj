//! Файл: venues/bsc_dex/check/probe_pools.rs
//! Что делает: пулы монеты для пробы налогов (решение 393, t178) — вынесено из check/taxes_util.rs без изменений логики
//! (решение 583, критика реализации В3: старые большие файлы — нетто не больше прежнего; пути прежние — taxes_util.rs
//! `pub use`). Решение 583 (D): probe_pools_with — пул с одной глубокой стороной, ребро графа, — в пробу кругом вне
//! предела пары; (G) — пулы выключенной DEX не пробуются (pools/dex_off.rs).
//! Кто вызывает: check/taxes.rs, check/tax_deep.rs (через taxes_util.rs); тесты.
//! От чего зависит: pools/registry.rs, quote/select.rs, quote/shallow_pick.rs, quote/side_fit.rs, quote/brokerbot_size.rs,
//! pools/depth_book.rs, pools/dex_off.rs.
//! Настройки: через quote/select.rs — dex.min_pool_liquidity_usd; dex.shallow_pools_per_pair (shallow_pick.rs);
//! check.probe_usdt, dex.quoter_max_diff_pct (side_fit.rs); dex.pool_enabled [DEX].

use alloy_primitives::Address;

use crate::core::types::{PoolKind, PoolRef};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::pools::registry::{Entry, Registry};
use super::super::quote::{select, shallow_pick, side_fit};
use super::super::tokens::Tokens;
use super::taxes_util::ProbePool;

/// Пулы монеты для пробы (решение 393, t178): достоверные и либо глубокие в ОБА направления (решение 73, quote/select.rs
/// deep_side — сумма пробы полная), либо мелкие, но пробный круг — покупка на сумму пробы и продажа остатка назад —
/// проходит по расчёту пула целиком с выходом не меньше наименьшего (quote/side_fit.rs round_trip; не проходит полная
/// сумма — наибольшая из ряда сумма/2, сумма/4, …). Налог — свойство токена в этом пуле, меряется отношением «квотер /
/// пришло» на одной сумме (кривая пула сокращается), поэтому порог глубины для торговли к пробе не относится.
/// Порядок: V2 впереди (решение 39), затем V3, затем V4. Возвращает: (пулы с суммой, причины ожидания по пулам, где
/// глубина не считается, причины по мелким и спящим пулам, где и круг не проходит — с цифрами глубины; они — в текст
/// ожидания, только когда пробовать нечем). Сумму мелкого пула не посчитать (не задана check.probe_usdt или
/// dex.quoter_max_diff_pct, нет USDT или курса) — пул как мелкий (прежнее поведение).
/// Ревью t178 (Б2): мелкий пул — только если он в пределе dex.shallow_pools_per_pair пары (quote/shallow_pick.rs); не
/// задана или 0 — мелкие пулы в пробу не идут (как до решения 393).
/// Ошибки: NotConfigured (не задана настройка глубины).
pub fn probe_pools(
    ctx: &Ctx,
    reg: &Registry,
    tokens: &Tokens,
    coin: &Address,
    usdt_dec: u8,
) -> GatewayResult<(Vec<ProbePool>, Vec<String>, Vec<String>)> {
    probe_pools_with(ctx, reg, tokens, coin, usdt_dec, &|_| false)
}

/// Решение 583 (часть D, суд Н11): то же, что probe_pools, и пул с ОДНОЙ глубокой стороной (Need::Both нет, Need::Any
/// есть), который — ребро графа маршрутов (`edge`, check/probe_want.rs), идёт в пробу кругом на сумме trip без предела
/// dex.shallow_pools_per_pair: раньше такой пул (граф его берёт, котировка — нет: газа и налогов нет) не пробовался
/// никогда. Откат продажи даёт gas_sell и sell_pct None — сторона продажи в котировку не идёт (select.rs). Новые пробы —
/// новые входы вердикта монеты (Failed или меньший налог), как у нового пула. Принимает, возвращает, ошибки: как probe_pools.
pub fn probe_pools_with(
    ctx: &Ctx,
    reg: &Registry,
    tokens: &Tokens,
    coin: &Address,
    usdt_dec: u8,
    edge: &dyn Fn(&PoolRef) -> bool,
) -> GatewayResult<(Vec<ProbePool>, Vec<String>, Vec<String>)> {
    let (mut pools, mut env, mut shallow) = (Vec::new(), Vec::new(), Vec::new());
    // Решение 211: пулы монеты — по адресу контракта.
    // Решение 583 (G): пулы выключенной DEX (dex.pool_enabled = нет) не пробуются (pools/dex_off.rs).
    let on = |e: &Entry| e.valid && !super::super::pools::dex_off::off(ctx, e.family.id);
    for e in reg.by_coin(coin).into_iter().filter(on) {
        let label = super::super::pools::depth_book::label(&e.pool.reference);
        match select::deep_side(ctx, reg, tokens, &e, usdt_dec, select::Need::Both) {
            Ok(None) => pools.push((e, None)),
            // Решение 583 (D): одна сторона глубокая и пул — ребро графа: проба круга на сумме trip вне предела пары.
            Ok(Some(_)) if edge(&e.pool.reference) && one_deep(ctx, reg, tokens, &e, usdt_dec) => {
                match trip(ctx, reg, tokens, &e, usdt_dec) {
                    Ok(t) => pools.push((e, Some(t.amount))),
                    Err(no) => shallow.push(format!("{} {} {label}: {no}", e.family.title, e.ticker)),
                }
            }
            // Ревью t178 (Б2): мелкий пул — только в пределе dex.shallow_pools_per_pair на пару (quote/shallow_pick.rs).
            Ok(Some(why)) if !shallow_pick::admitted(ctx, reg, tokens, usdt_dec, &e) => {
                shallow.push(format!(
                    "{} {} {label}: {why}; мелкий пул вне предела {} = {} (или ни одна его сторона не пропускает сумму пробы)",
                    e.family.title,
                    e.ticker,
                    shallow_pick::NAME,
                    shallow_pick::limit(ctx)
                ))
            }
            Ok(Some(why)) => match trip(ctx, reg, tokens, &e, usdt_dec) {
                Ok(t) => pools.push((e, Some(t.amount))),
                Err(no) => shallow.push(format!(
                    "{} {} {label}: {why}; {no}",
                    e.family.title, e.ticker
                )),
            },
            // Не задана настройка глубины — ошибка с её именем (по нему ждущие перепроверяются при её задании).
            Err(why) => match super::super::pools::depth_book::missing_setting(ctx) {
                Some(name) => return Err(ctx.not_set(&name, why)),
                None => env.push(format!("{} {} {label}: {why}", e.family.title, e.ticker)),
            },
        }
    }
    // V2 впереди: только они поддерживают монеты с налогом (решение 39), затем V3, затем V4.
    pools.sort_by_key(|(e, _)| match e.pool.kind {
        PoolKind::V2 => 0,
        PoolKind::V3 => 1,
        _ => 2,
    });
    Ok((pools, env, shallow))
}

/// Решение 583 (D): глубока ровно одна сторона (Need::Any есть). Ошибок нет: глубину не посчитать — нет.
fn one_deep(ctx: &Ctx, reg: &Registry, tokens: &Tokens, e: &Entry, usdt_dec: u8) -> bool {
    matches!(select::deep_side(ctx, reg, tokens, e, usdt_dec, select::Need::Any), Ok(None))
}

/// Пробный круг мелкого пула (quote/side_fit.rs round_trip) на сумме check.probe_usdt во встречном токене. Спящий пул
/// (при ws слушается только добавление ликвидности) — по его последнему состоянию: проба идёт на узле, а откат на
/// крошечном выходе не вердикт (check/probe_tiny.rs). Возвращает: круг; Err — почему не проходит (текст). Ошибок иных нет.
fn trip(
    ctx: &Ctx,
    reg: &Registry,
    tokens: &Tokens,
    e: &Entry,
    usdt_dec: u8,
) -> Result<side_fit::Trip, String> {
    let usdt = tokens.usdt(ctx).map_err(|x| x.message)?;
    let cap = side_fit::cap(ctx, reg, usdt, usdt_dec, e).map_err(|x| x.message)?;
    let min = side_fit::min_units(ctx).map_err(|x| x.message)?;
    side_fit::round_trip(ctx, e, cap, min).or_else(||super::super::quote::brokerbot_size::trip(e,cap)).ok_or_else(|| {
        format!(
            "пробный круг на check.probe_usdt и меньших суммах (до выхода {min} единиц) по расчёту пула не проходит"
        )
    })
}
