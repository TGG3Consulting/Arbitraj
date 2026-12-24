//! Файл: venues/bsc_dex/pools/ladder_refine.rs
//! Что делает: уплотнение «лесенки цен пула» из ответов САМОГО пула (Metric OMM, iZiSwap, Biswap V3 — все сети;
//! pools/load_metric_ladder.rs). Между точками лесенки котировка — линейная интерполяция средней цены
//! (quote/pmm_ladder.rs out); у пула с крутой кривой (мелкий пул сосредоточенной ликвидности, точки iZiSwap,
//! лимитные заявки) интерполяция между редкими суммами dex.pmm_ladder_usd расходится с ответом пула на той же сумме
//! (живой случай 29.11.2026, iziswap-base ETH, блок 63793164: покупка 126.43 USDC между ступенями 100 и 200 — наш расчёт
//! 62635675423698190 против квотера 62436698361486244, 0.3187 %; продажа на 16.24 USDC между ступенями 10 и 50 —
//! 13472529 против 14052380, 4.13 %; квотер сверки — тот же quoteIzi на том же блоке, так что расхождение — только
//! интерполяция). Правило: после прохода спросить пул в середине каждого отрезка между соседними точками (одна пачка
//! eth_call на том же блоке); где интерполяция по текущим точкам расходится с ответом пула больше
//! dex.quoter_max_diff_pct (тот же допуск и та же формула, что у сверки с квотером — quote/quoter.rs diff_pct), —
//! вставить точку и проверить обе половины в следующем круге. Круги идут, пока есть расходящиеся отрезки и не
//! исчерпан предел dex.pmm_ladder_refine_points (сколько точек можно добавить на одну сторону пула за чтение).
//! Ниже первой точки ничего не добавляется; последнюю точку ставит край пула (ladder_edge.rs, решение 620): за последней
//! ступенью (tail) остаётся только проверенное — отрезок, на который предела не хватило, отбрасывается с концом лесенки.
//! Кто вызывает: pools/load_metric_ladder.rs (read_with — после каждого прохода).
//! От чего зависит: ctx.rs, load_metric_ladder.rs (ask, Quoter), quote/pmm_ladder.rs (out), quote/quoter.rs
//! (diff_pct), core/types (LadderPoint).
//! Настройки: dex.pmm_ladder_refine_points [DEX] (не задана — уплотнения нет, как раньше); dex.quoter_max_diff_pct
//! [площадка DEX] (допуск; при заданной dex.pmm_ladder_refine_points обязателен).

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::LadderPoint;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::quote::{pmm_ladder, quoter};
use super::load_metric_ladder::{Answer, Quoter, ask};

/// Имя настройки предела добавленных точек на сторону.
pub const SETTING: &str = "dex.pmm_ladder_refine_points";

/// Имя настройки допуска (общая со сверкой с квотером).
const LIMIT: &str = "dex.quoter_max_diff_pct";

/// Параметры уплотнения: предел добавленных точек на сторону и допуск, %.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub budget: u64,
    pub limit: Decimal,
}

/// Параметры уплотнения DEX. Принимает: окружение, id DEX. Возвращает: None — dex.pmm_ladder_refine_points не задана
/// (как раньше). Ошибки: NotConfigured — предел задан, а dex.quoter_max_diff_pct нет (с именем настройки); иные
/// ошибки чтения настроек.
pub fn plan(ctx: &Ctx, id: &str) -> GatewayResult<Option<Plan>> {
    let budget = match ctx.dex_int(SETTING, id) {
        Ok(v) => v,
        Err(e) if e.code == ErrorCode::NotConfigured => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let limit = ctx.dec(LIMIT)?;
    Ok(Some(Plan { budget, limit }))
}

/// Уплотнение одной стороны (см. шапку). Принимает: окружение, пул, zeroForOne пула, тег блока прохода, квотер, точки
/// прохода (по возрастанию входа), (вход последней ступени перед краем; None — точки края нет, параметры; None — вернуть
/// точки как есть). Возвращает: точки по возрастанию входа.
/// Ошибки: как у load_metric_ladder.rs ask (узел, ответ не по ABI, код квотера) — лесенка недостоверна.
pub async fn refine(
    ctx: &Ctx,
    pool: alloy_primitives::Address,
    zero_for_one: bool,
    tag: &Value,
    q: Quoter,
    mut pts: Vec<LadderPoint>,
    (tail, plan): (Option<U256>, Option<&Plan>),
) -> GatewayResult<Vec<LadderPoint>> {
    let Some(plan) = plan else {
        return Ok(pts);
    };
    let mut left = plan.budget;
    let mut segs: Vec<(U256, U256)> = pts
        .windows(2)
        .map(|w| (w[0].amount_in, w[1].amount_in))
        .collect();
    // Начало первого непроверенного отрезка за последней ступенью.
    let mut cut: Option<U256> = None;
    let mut unproven = |a: U256| {
        if tail.is_some_and(|t| a >= t) && cut.is_none_or(|c| a < c) {
            cut = Some(a);
        }
    };
    while left > 0 && !segs.is_empty() {
        let limit = usize::try_from(left).unwrap_or(usize::MAX);
        let mids: Vec<U256> = segs
            .iter()
            .filter_map(|&(a, b)| mid(a, b))
            .take(limit)
            .collect();
        if mids.is_empty() {
            break;
        }
        let got = ask(ctx, pool, zero_for_one, &mids, tag, q, false).await?;
        segs.iter().filter(|s| mid(s.0, s.1).is_some_and(|m| !mids.contains(&m))).for_each(|s| unproven(s.0));
        let mut next = Vec::new();
        for (m, ans) in mids.iter().zip(got) {
            // Край в середине отрезка (пул взял конец отрезка целиком, а середину — нет) — не точка лесенки.
            let Answer::Full(o) = ans else {
                unproven(pts[pts.partition_point(|p| p.amount_in < *m).saturating_sub(1)].amount_in);
                continue;
            };
            if let Some((lo, hi)) = insert(&mut pts, *m, o, plan.limit) {
                left -= 1;
                next.extend([(lo, *m), (*m, hi)]);
            }
        }
        segs = next;
    }
    segs.iter().for_each(|s| unproven(s.0));
    pts.retain(|p| cut.is_none_or(|a| p.amount_in <= a));
    Ok(pts)
}

/// Середина отрезка (a, b) строго внутри. None — отрезок короче 2 единиц. Ошибок нет.
pub fn mid(a: U256, b: U256) -> Option<U256> {
    let m = a.checked_add(b.checked_sub(a)? / U256::from(2u8))?;
    (m > a && m < b).then_some(m)
}

/// Вставка точки, если интерполяция по текущим точкам на входе `x` расходится с ответом пула `out` больше допуска
/// (или не считается). Принимает: точки по возрастанию входа, вход, ответ пула, допуск %. Возвращает: соседей вставленной
/// точки по входу (меньший, больший); None — точка не нужна (в допуске) или `x` вне лесенки / совпал с точкой. Ошибок нет.
pub fn insert(
    pts: &mut Vec<LadderPoint>,
    x: U256,
    out: U256,
    limit: Decimal,
) -> Option<(U256, U256)> {
    let i = pts.partition_point(|p| p.amount_in < x);
    if i == 0 || i >= pts.len() || pts[i].amount_in == x {
        return None;
    }
    let within = pmm_ladder::out(pts, x)
        .and_then(|v| quoter::diff_pct(v, out))
        .is_some_and(|d| d <= limit);
    if within {
        return None;
    }
    let near = (pts[i - 1].amount_in, pts[i].amount_in);
    pts.insert(
        i,
        LadderPoint {
            amount_in: x,
            amount_out: out,
        },
    );
    Some(near)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: u64, b: u64) -> LadderPoint {
        LadderPoint {
            amount_in: U256::from(a),
            amount_out: U256::from(b),
        }
    }

    #[test]
    fn inserts_only_where_interpolation_misses_the_pool_answer() {
        let lim = Decimal::new(11, 2); // 0.11 % — допуск живого бота Base
        let mut pts = vec![p(100, 100), p(200, 160)];
        // Интерполяция средней цены на 150: (1.0 + 0.8) / 2 = 0.9 → 135; ответ пула 135 — в допуске.
        assert_eq!(
            insert(&mut pts, U256::from(150u8), U256::from(135u8), lim),
            None
        );
        assert_eq!(pts.len(), 2);
        // Ответ пула 141 — 4.3 % от интерполяции: точка вставляется, соседи — 100 и 200.
        assert_eq!(
            insert(&mut pts, U256::from(150u8), U256::from(141u8), lim),
            Some((U256::from(100u8), U256::from(200u8)))
        );
        assert_eq!(pts, vec![p(100, 100), p(150, 141), p(200, 160)]);
        // Вне лесенки и в точке — ничего.
        assert_eq!(
            insert(&mut pts, U256::from(50u8), U256::from(1u8), lim),
            None
        );
        assert_eq!(
            insert(&mut pts, U256::from(150u8), U256::from(1u8), lim),
            None
        );
        assert_eq!(mid(U256::from(1u8), U256::from(2u8)), None);
        assert_eq!(
            mid(U256::from(100u8), U256::from(200u8)),
            Some(U256::from(150u8))
        );
    }
}
