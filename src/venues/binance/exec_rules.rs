//! Файл: venues/binance/exec_rules.rs
//! Что делает: решение 662 — правила исполнения Binance PRICE_RANGE в памяти: множители референсной цены по парам, отдельно
//! от справочника пар (сбой одного не роняет другой). Обновляет их фон (pairs_watch.rs); на пути ордера запроса нет.
//! Кто вызывает: pairs_watch.rs (due, refresh), sell_band.rs (get), symbols.rs (хранит).
//! От чего зависит: rest.rs (публичный GET), num.rs, errors.rs, ctx.rs, gateway/price_band.rs (PriceBandRule).
//! Настройки: venue.symbols_stale_s (старше — правилу не верим; не задана — правила нет). Период — у pairs_watch.rs.
//!
//! Официально (https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#query-execution-rules):
//! GET /api/v3/executionRules, без параметров — все пары, вес 40; symbolRules[]: symbol, rules[] — ruleType PRICE_RANGE,
//! bidLimitMultUp / bidLimitMultDown, askLimitMultUp / askLimitMultDown. Смысл
//! (https://github.com/binance/binance-spot-api-docs/blob/master/faqs/price_range_execution_rules.md): исполнение taker-ордера не выходит
//! за референсная цена × множитель; нет множителя — нет границы с этой стороны; референсной цены нет — правило не действует.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::PriceBandRule;

use super::ctx::Ctx;
use super::{num, rest};

/// Вид правила из документации.
const PRICE_RANGE: &str = "PRICE_RANGE";

/// Правила и начало запроса, которым они получены.
type Loaded = Option<(Instant, Arc<HashMap<String, PriceBandRule>>)>;

/// Правила исполнения по символу. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct ExecRules {
    loaded: Arc<RwLock<Loaded>>,
}

impl ExecRules {
    /// Правила пора обновить: их нет или они старше периода. Ошибок нет.
    pub fn due(&self, period: Duration) -> bool {
        self.read().is_none_or(|(at, _)| at.elapsed() >= period)
    }

    /// Что делает: читает правила всех пар. Возраст — от НАЧАЛА запроса: от конца правило каждый второй круг казалось бы
    /// ещё свежим, и обновление шло бы через раз. Ответ на все пары разбирается вне рабочих потоков.
    /// Возвращает: число пар с правилом. Ошибки: связь, коды Binance, BadResponse — прежние правила остаются.
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let at = Instant::now();
        let data = rest::public_heavy(ctx, "/api/v3/executionRules", vec![]).await?;
        let map = parse(&data)?;
        let n = map.len();
        self.load(map, at);
        Ok(n)
    }

    /// Ставит разобранные правила и начало их запроса. Ошибок нет.
    pub fn load(&self, map: HashMap<String, PriceBandRule>, at: Instant) {
        *self.loaded.write().unwrap_or_else(|p| p.into_inner()) = Some((at, Arc::new(map)));
    }

    /// Правило пары по символу. None — правила нет, правила старше venue.symbols_stale_s или срок не задан. Ошибок нет.
    pub fn get(&self, ctx: &Ctx, symbol: &str) -> Option<PriceBandRule> {
        let max = Duration::from_secs(ctx.int("venue.symbols_stale_s").ok()?);
        let (at, map) = self.read()?;
        (at.elapsed() < max).then(|| map.get(symbol).cloned())?
    }

    /// Копия указателей на текущие правила. Ошибок нет.
    fn read(&self) -> Loaded {
        self.loaded
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// Что делает: разбор ответа executionRules (раздел — в шапке). Пары без правила PRICE_RANGE или без единого числа-множителя
/// в список не попадают. Принимает: ответ. Возвращает: символ → правило. Ошибка BadResponse — нет symbolRules.
pub fn parse(data: &Value) -> GatewayResult<HashMap<String, PriceBandRule>> {
    let mut map = HashMap::new();
    for s in num::arr(data, "symbolRules")? {
        let rules = s.get("rules").and_then(Value::as_array);
        let Some(r) = rules
            .into_iter()
            .flatten()
            .find(|r| r.get("ruleType").and_then(Value::as_str) == Some(PRICE_RANGE))
        else {
            continue;
        };
        let mult = |f: &str| r.get(f).and_then(num::to_dec);
        let rule = PriceBandRule {
            buy_up: mult("bidLimitMultUp"),
            buy_down: mult("bidLimitMultDown"),
            sell_up: mult("askLimitMultUp"),
            sell_down: mult("askLimitMultDown"),
            reference: format!("{PRICE_RANGE}: референсная цена (GET /api/v3/referencePrice)"),
            ..PriceBandRule::default()
        };
        if !rule.is_empty() {
            map.insert(num::text(s, "symbol")?, rule);
        }
    }
    Ok(map)
}
