//! Файл: replay/dex_side.rs
//! Что делает: этап 6, сторона DEX. Порядок по заданию владельца: (1) V2 по резервам пула математикой адаптера,
//! (2) V3/CL в пределах текущего тика, (3) иначе «нет входа». По коду (1) и (2) на записанных данных НЕВОЗМОЖНЫ:
//! математика пулов работает в сырых единицах токена (venues/bsc_dex/math/v2.rs amount_out(U256…), swap_cl.rs), а
//! перевод количества монеты в сырые единицы требует decimals токенов — они живут только в памяти адаптера
//! (venues/bsc_dex/tokens.rs, поле decimals) и не пишутся ни в эпизод (core/episode_snap.rs record: books, pools,
//! card), ни в окно (core/window_dex.rs DexPoint), ни в Pool (core/types/pool.rs). Налог токена тоже не пишется.
//! Поэтому точного входа DEX нет (exact_missing — текст причины), а расчёт DEX-стороны делается ТОЛЬКО как
//! «приблизительно» (approx): постоянная цена записанной котировки момента (средняя цена записи эпизода или точки окна
//! на её объём) + затраты котировки той же стороны из записанного расчёта (газ — как есть, прочие пропорционально,
//! uncapped_replay_plan.rs dex_quote). Такие строки отчёта — отдельная категория, с точными не смешиваются.
//! Кто вызывает: replay/run.rs.
//! От чего зависит: core/types (Quote), serde_json.
//! Настройки: нет.

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Quote;

/// Что делает: текст «почему точного входа DEX нет» с видами пулов записи. Принимает: пулы записи эпизода (Pool в
/// JSON; пусто — у точки окна или эпизода без пулов). Возвращает: текст. Ошибок нет.
pub fn exact_missing(pools: &[Value]) -> String {
    let mut kinds: Vec<String> = pools
        .iter()
        .filter_map(|p| p.get("family").and_then(Value::as_str).map(str::to_string))
        .collect();
    kinds.sort();
    kinds.dedup();
    let list = if kinds.is_empty() {
        "пулы маршрута не записаны".to_string()
    } else {
        format!("пулы: {}", kinds.join(", "))
    };
    format!(
        "точного входа DEX нет: decimals токенов и налог токена не записаны (только память адаптера), карты тиков \
         не записаны; {list}"
    )
}

/// Что делает: приблизительная котировка DEX — записанная котировка стороны расчёта с постоянной ценой момента.
/// Принимает: котировку той же стороны в записанном расчёте (с маршрутом DEX), цену момента (> 0).
/// Возвращает: котировку. Ошибки: текст — у котировки расчёта нет маршрута DEX или цена не больше нуля.
pub fn approx(calc_side: &Quote, price: Decimal) -> Result<Quote, String> {
    if calc_side.route.is_none() {
        return Err("в записанном расчёте у этой стороны нет маршрута DEX".into());
    }
    if price <= Decimal::ZERO {
        return Err(format!("цена DEX момента {price} не больше нуля"));
    }
    Ok(Quote {
        avg_price: price,
        ..calc_side.clone()
    })
}
