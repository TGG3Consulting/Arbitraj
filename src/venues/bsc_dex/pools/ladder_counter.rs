//! Файл: venues/bsc_dex/pools/ladder_counter.rs
//! Что делает: суммы «лесенки цен пула» (dex.pmm_ladder_usd; WooFi, Metric OMM, iZiSwap, Biswap V3) в единицах
//! встречного токена пары. Пара с USDT площадки — как раньше (решение 297): сумма ступени в USD = сумма в USDT.
//! Решение 306 (Тигран 15.11.2026: «все включать в такой расчёт»): при dex.pmm_ladder_counter = да пара со встречным
//! токеном X ≠ USDT (WBNB, USDC, FDUSD … — промежуточные монеты, решение 52) тоже получает лесенку: ступень в USDT
//! переводится в количество X тем же механизмом, что пересчёт сумм пробы и глубины (quote/rate.rs best_in: точный вход
//! USDT в лучший достоверный пул «X — USDT» реестра, локальная математика пула — данные своего узла). Пулы «X — USDT»,
//! которые спят (asleep — мельче dex.min_pool_liquidity_usd, обмены не слушаются, quote/select.rs их не котирует), в
//! курс не идут. Нет курса — лесенки нет, пара без котировки («не торгуем вслепую»); смена «курс есть / нет» — запись
//! в журнал (один раз на смену, по паре «DEX, X»). Ступень, на которую глубины пулов «X — USDT» не хватает, — край
//! лесенки (точек после неё нет, как откат квотера). Точки лесенки — ответы квотера САМОГО пула на этих количествах X;
//! котировка шага в X интерполируется по ним без пересчёта через USD. Курс влияет и на котировку (ревью 306): ниже
//! первой точки — средняя цена первой точки, между точками — линейно (quote/pmm_ladder.rs); best_in — максимум по
//! пулам «X — USDT», завышенный курс уводит первую точку вверх (малые объёмы — по худшей цене).
//! Аудит pools g–o, п. 6: нет курса — отметка «ждёт» в ladder_wake.rs (пул перечитается, когда пул курса станет
//! достоверным, а не только по своему событию).
//! Кто вызывает: pools/load_woo_ladder.rs (read), pools/load_metric_ladder.rs (read_with), pools/per_block.rs (on_head);
//! лесенки PMM (launch_ladder, integral_quotes, llamma_quotes, maverick_one_quotes, lunar, baibai, elfomo и др. — amounts).
//! От чего зависит: ctx.rs, tokens.rs, registry.rs, discover.rs, quote/rate.rs (best_in), ladder_wake.rs (note), load_woo_ladder.rs (usd,
//! usdt_quote).
//! Настройки: dex.pmm_ladder_usd, dex.pmm_ladder_counter [DEX] (не задана / «нет» — пары не с USDT без лесенки, 1 в 1
//! как до решения 306; встречный из dex.intermediate_tokens — запись «нужна dex.pmm_ladder_counter» на смену и
//! причина котировки пула — refused).

use std::collections::HashMap;
use std::sync::Mutex;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::quote::rate;
use super::super::tokens::Tokens;
use super::discover::Found;
use super::load_woo_ladder::{usd, usdt_quote};
use super::registry::{Entry, Registry};

/// Имя настройки решения 306.
pub const SETTING: &str = "dex.pmm_ladder_counter";

/// Итог лесенки пары со встречным X ≠ расчётной монеты: есть, нет курса, не включена dex.pmm_ladder_counter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Said {
    Have,
    NoRate,
    NeedsSetting,
}

/// Ключ записей: площадка (ctx.place.id — у каждой площадки свои настройки и реестр), id DEX, встречный токен.
type Key = (&'static str, String, Address);

/// Последний записанный в журнал итог по ключу (за время работы процесса).
static TOLD: Mutex<Option<HashMap<Key, Said>>> = Mutex::new(None);

/// Причина пустой лесенки по ключу — для причины котировки пула (quote/pool_quote.rs через refused). Есть лесенка —
/// записи нет.
static REFUSED: Mutex<Option<HashMap<Key, String>>> = Mutex::new(None);

/// Включена ли лесенка пар не с USDT у DEX. Принимает: окружение, id DEX. Возвращает: true — dex.pmm_ladder_counter =
/// да; не задана, «нет», ошибка чтения — false. Ошибок нет.
pub fn enabled(ctx: &Ctx, id: &str) -> bool {
    matches!(ctx.dex_flag(SETTING, id), Ok(true))
}

/// Суммы ступеней лесенки в единицах встречного токена пары. Принимает: окружение, токены, реестр (курс X → USDT),
/// id DEX, встречный токен пары. Возвращает: суммы по возрастанию; пусто — лесенки нет (dex.pmm_ladder_usd не задана;
/// USDT площадки не задан; встречный не USDT и dex.pmm_ladder_counter не «да»; нет курса). Ошибки: неверная
/// dex.pmm_ladder_usd (NotConfigured), decimals с узла.
pub async fn amounts(
    ctx: &Ctx,
    tokens: &Tokens,
    reg: &Registry,
    id: &str,
    quote: Address,
) -> GatewayResult<Vec<U256>> {
    let ladder = usd(ctx, id)?;
    if ladder.is_empty() {
        return Ok(Vec::new());
    }
    let usdt = tokens.usdt(ctx).ok();
    if usdt_quote(usdt, quote) {
        // Решение 297: пара с USDT — 1 в 1 как раньше.
        let dec = tokens.decimals(ctx, quote).await?;
        return Ok(scaled(&ladder, dec));
    }
    let Some(usdt) = usdt else {
        return Ok(Vec::new());
    };
    if !enabled(ctx, id) {
        // Встречный — промежуточная монета (решение 52, например WETH у Doppler на Base): без настройки лесенки нет —
        // причина в журнал на смену и в причину котировки пула. Сторона монеты пула (суммы продажи в монете) — молча,
        // как раньше: её дополняют выходы покупки.
        if intermediate(ctx, quote) {
            tell(ctx, tokens, id, quote, Said::NeedsSetting).await;
        }
        return Ok(Vec::new());
    }
    let dec = tokens.decimals(ctx, usdt).await?;
    let pools: Vec<Entry> = reg
        .by_pair(quote, usdt)
        .into_iter()
        .filter(|e| !e.asleep)
        .collect();
    let got = convert(ctx, &pools, quote, usdt, &scaled(&ladder, dec));
    // Аудит pools g–o, п. 6: нет курса — лесенка ждёт пула курса (ladder_wake.rs перечитает пул, когда тот готов).
    super::ladder_wake::note(ctx.place.id, id, quote, !got.is_empty());
    let said = if got.is_empty() {
        Said::NoRate
    } else {
        Said::Have
    };
    tell(ctx, tokens, id, quote, said).await;
    Ok(got)
}

/// Суммы USDT → количества встречного токена (без сети; её же зовут тесты). Принимает: окружение (комиссия V2 у
/// pool_quote), пулы «X — USDT», X, USDT, суммы USDT по возрастанию. Возвращает: количества X по возрастанию — до
/// первой ступени, которую не посчитать (нет достоверного пула, глубины не хватает, ноль или не больше предыдущей).
/// Ошибок нет.
pub fn convert(
    ctx: &Ctx,
    pools: &[Entry],
    quote: Address,
    usdt: Address,
    usdt_amounts: &[U256],
) -> Vec<U256> {
    let mut out: Vec<U256> = Vec::new();
    for a in usdt_amounts {
        match rate::best_in(ctx, pools, quote, usdt, *a) {
            Ok(x) if !x.is_zero() && out.last().is_none_or(|l| *l < x) => out.push(x),
            _ => break,
        }
    }
    out
}

/// Суммы в единицах токена с `dec` знаками (усечение). Принимает: суммы, decimals. Возвращает: список (не влезло в
/// u128 — сумма пропущена, как раньше в load_woo_ladder.rs read). Ошибок нет.
pub fn scaled(ladder: &[Decimal], dec: u8) -> Vec<U256> {
    let Some(pow) = 10u64.checked_pow(u32::from(dec)) else {
        return Vec::new();
    };
    let unit = Decimal::from(pow);
    ladder
        .iter()
        .filter_map(|v| v.checked_mul(unit))
        .filter_map(|v| v.trunc().to_u128().map(U256::from))
        .collect()
}

/// Перечитывать ли пул iZiSwap / Biswap V3 БЕЗ USDT в паре на каждом блоке (решение 306). Ревью t118 их исключил,
/// потому что лесенки у них не было; при dex.pmm_ladder_counter = да (и заданной dex.pmm_ladder_usd) она есть — у
/// Biswap V3 комиссия голосуемая без события пула, поэтому такие пулы перечитываются каждым блоком, как пулы с USDT.
/// Metric и WooFi перечитываются каждым блоком и без этого (per_block.rs needs). Принимает: окружение, пул, USDT
/// площадки. Ошибок нет.
pub fn each_block(ctx: &Ctx, f: &Found, usdt: Option<Address>) -> bool {
    let id = f.family.id;
    f.family.proto.is_izi()
        && usdt.is_some_and(|u| f.token0 != u && f.token1 != u)
        && enabled(ctx, id)
        && usd(ctx, id).is_ok_and(|l| !l.is_empty())
}

/// Встречный ли это промежуточный токен: обёртка нативной монеты (dex.native_wrapped — встречный нативных пулов,
/// launch_ladder.rs) или промежуточная монета площадки (dex.intermediate_tokens, решение 52). Не заданы — нет. Ошибок нет.
fn intermediate(ctx: &Ctx, token: Address) -> bool {
    ctx.addr("dex.native_wrapped").is_ok_and(|w| w == token)
        || ctx
            .settings
            .addresses("dex.intermediate_tokens", ctx.at())
            .is_ok_and(|l| l.contains(&token))
}

/// Причина пустой лесенки пула пары (a, b) у DEX: записанная amounts (нужна настройка или нет курса). Принимает:
/// окружение, id DEX, токены пары. Возвращает: текст или None (лесенка есть или причина не из встречного). Ошибок нет.
pub fn refused(ctx: &Ctx, id: &str, a: Address, b: Address) -> Option<String> {
    let m = REFUSED.lock().unwrap_or_else(|p| p.into_inner());
    let m = m.as_ref()?;
    [a, b]
        .iter()
        .find_map(|t| m.get(&(ctx.place.id, id.to_string(), *t)).cloned())
}

/// Запись в журнал при смене итога (первый итог «есть» — без записи) и причина пустой лесенки для котировки.
/// Ошибок нет.
async fn tell(ctx: &Ctx, tokens: &Tokens, id: &str, quote: Address, said: Said) {
    let key: Key = (ctx.place.id, id.to_string(), quote);
    let before = TOLD
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(key.clone(), said);
    // Тикеры: встречный X и расчётная монета площадки (не зашитое «USDT»).
    let x = tokens
        .ticker_of(quote)
        .map(|t| format!("{t} ({quote:#x})"))
        .unwrap_or_else(|| format!("{quote:#x}"));
    let cash = tokens
        .usdt(ctx)
        .ok()
        .and_then(|u| tokens.ticker_of(u))
        .or_else(|| ctx.text("venue.quote_asset").ok())
        .unwrap_or_else(|| "расчётная монета".into());
    let why = match said {
        Said::Have => None,
        Said::NoRate => Some(format!(
            "нет курса {x} → {cash} (в реестре нет достоверного неспящего пула «{x} — {cash}» или его глубины не \
             хватает на первую ступень dex.pmm_ladder_usd) — лесенка пары не строится ({SETTING}, решение 306)"
        )),
        Said::NeedsSetting => Some(format!(
            "суммы лесенки в {x} (встречный промежуточный токен): нужна {SETTING} = да — без неё лесенка пары не с {cash} не \
             строится (решение 306)"
        )),
    };
    {
        let mut m = REFUSED.lock().unwrap_or_else(|p| p.into_inner());
        let m = m.get_or_insert_with(HashMap::new);
        match &why {
            Some(w) => m.insert(key, w.clone()),
            None => m.remove(&key),
        };
    }
    if before == Some(said) || (before.is_none() && said == Said::Have) {
        return;
    }
    let (level, text) = match why {
        None => (
            Level::Info,
            format!(
                "Лесенка цен пула {id}: курс {x} → {cash} снова есть — пары с этим встречным токеном получают \
                 лесенку в его количестве ({SETTING}, решение 306)"
            ),
        ),
        Some(w) => (Level::Warn, format!("Лесенка цен пула {id}: {w}")),
    };
    ctx.log(level, "dex.pool", text, None).await;
}
