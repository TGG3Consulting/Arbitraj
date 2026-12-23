//! Файл: venues/bsc_dex/quote/select.rs
//! Что делает: можно ли использовать пул в котировке и сделке прямо сейчас — с понятной причиной, если нельзя:
//! пул достоверен; DEX и вид пула включены; группа крючка допущена (hooks.allowed_groups), влияние B/C измерено
//! и в допуске (hooks.max_impact_b_pct / _c_pct); пул сверен с квотером без расхождения (любой пул, с крючком тоже); газ стороны измерен
//! пробным обменом; налог монеты нужной стороны ИМЕННО в этом пуле измерен пробой и не больше tax.max_buy_pct /
//! tax.max_sell_pct (решение 146); пул не спит. Глубина нужного направления в полосе цены (решение 73) — с решения 393
//! (t178) не допуск: мелкая сторона котируется, если она сверена с квотером и пул прошёл пробу (см. usable_with).
//! Ревью 273: задана плановая цена газа (Quoting.plan_gas) — пул Solidly с пределом цены газа фабрики ниже неё не
//! допущен (math/solidly_fee.rs blocked), как пул на паузе.
//! Решение 311 (А): usable_with / deep_side_with — с одной подготовкой глубины (Prep) на котировку графа: настройки
//! глубины и пулы «встречный — USDT» читаются один раз на котировку, а не на каждый хоп (quote/graph_legs.rs).
//! Решения 336, 363: usable внутри подбора объёма — один раз на пул (quote/usable_reuse.rs).
//! Кто вызывает: quote/direct.rs и все сборщики ног маршрута (graph_legs, via_pools, smart_ways, cycle*, verify_decide, exec/live*).
//! От чего зависит: math/solidly_fee.rs, check/state.rs, quote/pool_tax.rs (налог пула, решение 146), pools/registry.rs, pools/depth_book.rs, tokens.rs.
//! Настройки: dex.kind, dex.pool_enabled и адреса [DEX] (families::still), dex.stable_hooks [DEX Infinity Stable], hooks.allowed_groups, hooks.max_impact_b_pct, hooks.max_impact_c_pct,
//! tax.max_buy_pct, tax.max_sell_pct (не задан порог — пул не используется с причиной «не задана настройка», как у
//! порогов ядра core/blacklist.rs: монета на DEX не торгуется),
//! dex.min_pool_liquidity_usd, через depth_book.rs — dex.depth_band_pct, dex.depth_hysteresis_pct, dex.depth_log_min_s [bsc_dex].
//!
//! Динамическая комиссия V4 (fee = DYNAMIC_FEE_FLAG) — группа B: её влияние измеряется квотером
//! (check/hooks_probe.rs), так техлид подтвердил в Issue #7.
//! Решения 30–32: пока проверка не закончена — торговли нет; не допущенный крючок — пул исключается.
//! Глубина по направлениям — quote/depth_band.rs (та же математика, что котировка), вердикт с гистерезисом —
//! pools/depth_book.rs.

use rust_decimal::Decimal;

use crate::core::types::{CheckState, HookGroup, PoolState, Side};
use crate::settings::read::At;

use super::super::check::state::PoolFacts;
use super::super::ctx::Ctx;
use super::super::math::solidly_fee;
use super::super::pools::depth_key::Prep;
use super::super::pools::families::{self, Proto};
use super::super::pools::registry::{Entry, Registry};
use super::super::pools::verify_inf_stable;
use super::super::tokens::Tokens;
use super::Quoting;
use super::hook_curve::HookCurve;

/// Что известно о допущенном пуле для котировки.
#[derive(Debug, Clone)]
pub struct Usable {
    /// Ограничение налога объёмом отдельной пробы акции.
    pub one_share_only:bool,
    /// Газ обмена этой стороны (единиц).
    pub gas: u64,
    /// Влияние крючка на эту сторону, % (0 — крючка B/C нет). Решение «335 (лесенка влияния)»: у Usable из select —
    /// наибольшее по лесенке стороны (верхняя оценка там, где сумма неизвестна); у шага пути (quote/path.rs Hop) —
    /// влияние, применённое на его входе (quote/direct.rs, quote/route_calc.rs: hook.pct_at / hook.settle).
    pub hook_pct: Decimal,
    /// Налог монеты пула (Entry.coin) на эту сторону ИМЕННО в этом пуле, % (решение 146, PoolFacts.taxes): покупка —
    /// налог покупки, продажа — налог продажи. Котировка берёт его на шаге монеты (quote/route_calc.rs coin_keep,
    /// quote/steps.rs, quote/direct.rs calc).
    pub tax_pct: Decimal,
    /// Решение «335 (лесенка влияния)»: влияние крючка как функция входа в пул (quote/hook_curve.rs); пусто — одно
    /// число hook_pct на все суммы.
    pub hook: HookCurve,
}

/// Проверка пула. Возвращает: Ok(Usable) или Err(причина, почему пул не используется).
/// Решения 336, 363: внутри подбора объёма — из короба подбора по поколению состояния пула и настроек
/// (quote/usable_reuse.rs); вне подбора — usable_with, как раньше.
pub fn usable(q: &Quoting, e: &Entry, side: Side, usdt_decimals: u8) -> Result<Usable, String> {
    super::usable_reuse::usable(q, e, side, usdt_decimals)
}

/// Решение 311 (А): то же, что usable, с готовой подготовкой глубины (pools/depth_key.rs Prep) — одной на котировку
/// графа для всех хопов всех путей (quote/graph_legs.rs legs_prep). None — подготовка на этот пул заново, как usable.
/// Принимает и возвращает: как usable. Ошибки: как usable.
pub fn usable_with(
    q: &Quoting,
    e: &Entry,
    side: Side,
    usdt_decimals: u8,
    prep: Option<&Prep>,
) -> Result<Usable, String> {
    let (ctx, checks) = (&q.ctx, &q.checks);
    if !e.valid {
        return Err("данные пула недостоверны (обрыв или перечитывание)".into());
    }
    // Пустой пул — по живому состоянию, не дожидаясь сверки с квотером (quote/emptiness.rs); раньше — своя причина
    if let Some(why) = super::super::pools::oracle_fresh::why(e).or_else(|| super::ladder_only::unset(ctx, e)).or_else(|| super::emptiness::empty(e).then(|| super::emptiness::EMPTY.into())) {
        return Err(why); // «цена оракула устарела» (решение 585 ч. 4, Р1)
    }
    // Ревью 273: предел цены газа фабрики пары Solidly (usdfi maxGasPrice) ниже плановой цены газа выбора маршрута —
    // обмен откатился бы; пул исключается при выборе, как пул на паузе (а не после выбора маршрута).
    if let (Some(price), PoolState::Solidly { gate, .. }) = (q.plan_gas, &e.pool.state)
        && let Some(why) = solidly_fee::blocked(gate, Some(price))
    {
        return Err(why);
    }
    // Решение 393 (t178): глубина стороны в полосе цены — НЕ допуск к котировке. Она мерит устойчивость цены в полосе
    // dex.depth_band_pct, а не заработок: подбор объёма считает по реальной кривой пула, проскальзывание и газ — в
    // затратах. Мелкая сторона идёт в котировку, если её сверка с квотером прошла (ниже; сверяется сторона, которую
    // пропускает сумма пробы — check/quoter_one.rs, quote/side_fit.rs) и газ и налог измерены пробой в этом пуле.
    // Спящий пул (при ws слушается только добавление ликвидности — состояние может быть старым) — не котируется;
    // глубину не посчитать (не задана настройка, нет курса) — как раньше, причина.
    if e.asleep {
        return Err(ASLEEP.into());
    }
    let shallow = deep_side_with(
        ctx,
        &q.reg,
        &q.tokens,
        e,
        usdt_decimals,
        Need::Side(side),
        prep,
    )?;
    // Ревью t178 (Б2): dex.shallow_pools_per_pair не задана или 0 — мелкая сторона не котируется, как до решения 393.
    // Задана — допуск мелкой стороны даёт её сверка с квотером (ниже): сверяются только пулы в пределе пары.
    // Решение 403: предел — из опубликованного снимка отбора (quote/shallow_memo.rs), настройка здесь не читается.
    // Аудит 28.11.2026, п. 8: мелкая сторона пула вне отбора своей пары с квотером не сверяется (check/quoter_side.rs
    // shallow_skip) — её причина мелкости, а не «ещё не сверена» навсегда (пул, глубокий в другую сторону, идёт в граф
    // pools/graph.rs и упирался здесь в сторону без итога сверки).
    if let Some(why) = shallow
        && !(super::shallow_pick::on_snap(q.reg.owner_of(&e.pool.reference))
            && super::shallow_pick::admitted_snap(q.reg.owner_of(&e.pool.reference), e))
    {
        return Err(why);
    }
    // DEX подключена и её вид не менялся на лету (pools/families.rs); пул не исключён проверкой «кто меняет».
    families::still(ctx, e.family)?;
    // Решение «122 (Infinity Stable, ответы)»: пул Infinity CL с крючком из dex.stable_hooks — это пул Infinity Stable
    // (одна математика на пул), видом CL в котировку не идёт (например, взят до того, как крючок внесли в список).
    if e.family.proto == Proto::InfinityCl
        && let Some(k) = e.key.as_ref()
        && verify_inf_stable::claimed(ctx, k.hooks())
    {
        return Err(verify_inf_stable::claimed_reason(k.hooks()));
    }
    if let Some(why) = ctx.index.banned(&e.pool.reference) {
        return Err(why.to_string());
    }
    // Решение 409 (t194, п. а): факты пула без замка и без копии (check/pool_facts_store.rs).
    let facts: std::sync::Arc<PoolFacts> = checks.pool_arc(&e.pool.reference);
    let (hook_pct, hook) = hook(ctx, e, &facts, side)?;
    // Сверка с квотером обязательна для всех пулов, с крючком тоже (check/quoter_cycle.rs), — своей стороны
    // (решение 73: стороны сверяются независимо).
    match facts.quoter.side(side) {
        Some(Ok(())) => {}
        Some(Err(why)) => return Err(why.clone()),
        // Аудит 28.11.2026, п. 8: без итога — с причиной из заметки стороны («не сверено (блок)», мелкая сторона без
        // сверки — check/quoter_one.rs), если она есть.
        None => {
            return Err(match facts.quoter.note(side) {
                Some(n) => format!("{NOT_YET}: {n}"),
                None => NOT_YET.into(),
            });
        }
    }
    let gas = match side {
        Side::Buy => facts.gas_buy,
        Side::Sell => facts.gas_sell,
    }
    .ok_or("газ обмена не измерен пробным обменом")?;
    let tax_pct = super::pool_tax::usable(ctx, &facts, side)?;
    Ok(Usable {
        one_share_only:facts.taxes.as_ref().is_some_and(|t|t.one_share_only),
        gas,
        hook_pct,
        tax_pct,
        hook,
    })
}

/// Допуск крючка и его влияние на сторону: (наибольшее по лесенке, %, и лесенка с лимитом — решение «335 (лесенка
/// влияния)»). Err — пул не допущен (причина).
fn hook(
    ctx: &Ctx,
    e: &Entry,
    facts: &PoolFacts,
    side: Side,
) -> Result<(Decimal, HookCurve), String> {
    // Решение 585 ч. 4 (§3): группа для допуска — pools/hooks.rs effective_group (Alphix с лесенкой квотера — A).
    let Some(group) = super::super::pools::hooks::effective_group(e) else {
        return Ok((Decimal::ZERO, HookCurve::default()));
    };
    if group == HookGroup::A {
        return Ok((Decimal::ZERO, HookCurve::default()));
    }
    let allowed = ctx
        .settings
        .text("hooks.allowed_groups", At::default())
        .map_err(|e| e.message)?;
    let ok = match group {
        HookGroup::A => true,
        HookGroup::B => allowed == "A+B" || allowed == "A+B+C",
        HookGroup::C => allowed == "A+B+C",
    };
    if !ok {
        return Err(format!(
            "крючок группы {group:?} не допущен (hooks.allowed_groups = {allowed})"
        ));
    }
    let limit_name = if group == HookGroup::B {
        "hooks.max_impact_b_pct"
    } else {
        "hooks.max_impact_c_pct"
    };
    // Решение 247, п. В: продажа выхода — порог входа hooks.max_impact_* не применяется (влияние — в модель).
    let exit = side == Side::Sell && crate::gateway::exit_scope::is_exit();
    let limit = if exit {
        None
    } else {
        Some(
            ctx.settings
                .decimal(limit_name, At::default())
                .map_err(|e| e.message)?,
        )
    };
    let (impact, steps) = match facts.hook.as_ref().map(|c| &c.impact) {
        // Ревью 3 (Б4, Н-в): сторона «не прошла» (квотер отказал на её наименьшей сумме) — только эта сторона.
        Some(CheckState::Known(i)) => match (side, &i.buy_fail, &i.sell_fail) {
            (Side::Buy, Some(why), _) | (Side::Sell, _, Some(why)) => {
                return Err(format!("проверка крючка на эту сторону не прошла: {why}"));
            }
            (Side::Buy, ..) => (i.buy_pct, &i.buy),
            (Side::Sell, ..) => (i.sell_pct, &i.sell),
        },
        // Не хватает ликвидности на пробу крючка — свойство пула, причина как есть (check/hooks_probe.rs SHORT).
        Some(CheckState::Failed { reason })
            if reason.starts_with(super::super::check::hooks_probe::SHORT) =>
        {
            return Err(reason.clone());
        }
        Some(CheckState::Failed { reason }) => {
            return Err(format!("проверка крючка не прошла: {reason}"));
        }
        _ => return Err("влияние крючка ещё не измерено".into()),
    };
    // Решение «335 (лесенка влияния)»: лимит — к влиянию на сумме сделки (HookCurve::pct_at); здесь пул отсекается,
    // только если лимит превышен уже на наименьшей сумме (без лесенки — на единственной).
    let least = steps.iter().map(|s| s.pct).min().unwrap_or(impact);
    if let Some(limit) = limit.filter(|l| least > *l) {
        return Err(format!(
            "влияние крючка {least}% больше {limit_name} ({limit}%)"
        ));
    }
    // Ревью Б1 (в): продажа выхода — оценка вне измеренного (open); факт на её сумме — проба перед сделкой
    // (exec/hook_trade.rs), пул для продажи держимых монет не выпадает до следующего цикла крючков.
    // Ревью 4 лесенки (Н1): лесенка — общая (Arc): допуск берёт ссылку, точки не копируются.
    let curve = HookCurve {
        steps: (!steps.is_empty()).then(|| std::sync::Arc::clone(steps)),
        limit: limit.map(|l| (limit_name, l)),
        open: exit,
    };
    Ok((impact.max(Decimal::ZERO), curve))
}

/// Какое направление пула нужно (решение 73).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Одна сторона сделки: покупка монеты (USDT → монета) или продажа (монета → USDT).
    Side(Side),
    /// Оба: проба налогов покупает и продаёт тем же пулом.
    Both,
    /// Любое: источник USDT пробы, решение «слушать ли пул целиком».
    Any,
}

/// Причина «сторона пула ещё не сверена с квотером» (начало; дальше — заметка стороны, если она есть).
pub const NOT_YET: &str = "сторона пула ещё не сверена с квотером";

/// Причина «пул спит»: мелкий пул слушается только по добавлению ликвидности (pools/depth.rs).
pub const ASLEEP: &str = "пул пуст или ни одна его сторона не пропускает сумму пробы (решение 393) — слушается только добавление ликвидности";

/// Достаточно ли пул глубок по нужному направлению (решение 73: глубина в полосе dex.depth_band_pct не ниже
/// dex.min_pool_liquidity_usd, с гистерезисом — pools/depth_book.rs). Решение 393 (t178): мелкая сторона больше не
/// исключается этим фильтром — котировка, сверка с квотером, проба налогов, граф и «слушать ли пул целиком» берут и
/// мелкую сторону, которую пропускает сумма пробы (quote/side_fit.rs); глубина — для ранжирования и журнала. Спящий
/// пул (`asleep`) — мелкий без расчёта. Возвращает: Ok(None) — глубок; Ok(Some(причина с цифрами)) — мелок; Err(причина) — глубину не посчитать (настройка, расчёт).
pub fn deep_side(
    ctx: &Ctx,
    reg: &Registry,
    tokens: &Tokens,
    e: &Entry,
    usdt_decimals: u8,
    need: Need,
) -> Result<Option<String>, String> {
    deep_side_with(ctx, reg, tokens, e, usdt_decimals, need, None)
}

/// Решение 311 (А): то же, что deep_side, с готовой подготовкой глубины (`prep`; Book::depth = Book::prep +
/// depth_prep — тот же расчёт). None — подготовка заново, как deep_side. Принимает, возвращает, ошибки: как deep_side.
pub fn deep_side_with(
    ctx: &Ctx,
    reg: &Registry,
    tokens: &Tokens,
    e: &Entry,
    usdt_decimals: u8,
    need: Need,
    prep: Option<&Prep>,
) -> Result<Option<String>, String> {
    if e.asleep {
        return Ok(Some(ASLEEP.into()));
    }
    // Решение 572 (И1): Book::depth = Book::prep + depth_prep (тот же расчёт); пул рынка у вселенной — peek книги
    // рынка (pools/registry_peer.rs depth_r), у рынка — прежний расчёт своей книгой.
    let own;
    let p = match prep {
        Some(p) => p,
        None => {
            own = super::super::pools::depth_book::Book::prep(ctx, tokens)?;
            &own
        }
    };
    let d = super::super::pools::registry_peer::depth_r(reg, ctx, tokens, e, usdt_decimals, p, &mut false)?;
    let buy = (d.deep_buy, "покупки", d.band.buy);
    let sell = (d.deep_sell, "продажи", d.band.sell);
    let short: Vec<_> = match need {
        Need::Side(Side::Buy) => vec![buy],
        Need::Side(Side::Sell) => vec![sell],
        Need::Both => vec![buy, sell],
        Need::Any if d.deep_buy || d.deep_sell => vec![],
        Need::Any => vec![buy, sell],
    }
    .into_iter()
    .filter(|x| !x.0)
    .collect();
    if short.is_empty() {
        return Ok(None);
    }
    let cash = super::super::place_label::quote(ctx);
    let parts: Vec<String> = short
        .iter()
        .map(|(_, what, v)| format!("глубина {what} {} {cash}", v.round_dp(2)))
        .collect();
    Ok(Some(format!(
        "{} в полосе ±{}% ниже dex.min_pool_liquidity_usd ({}){}",
        parts.join(", "),
        d.band_pct,
        d.min,
        if d.band.full {
            ""
        } else {
            " (полоса прочитана не целиком)"
        }
    )))
}
