//! Файл: venues/bsc_dex/pools/quoter_marks.rs
//! Что делает: какие стороны пула (покупка, продажа) прошли сверку с квотером — для отбора рёбер графа маршрутов
//! (задача settle-base-quoter2, 29.11.2026). Граф оставляет на пару токенов не больше dex.route_max_pools_per_edge рёбер
//! (pools/graph.rs build, pools/graph_work.rs refresh); раньше — самые глубокие без учёта допуска, и пока они не были
//! сверены, пара в графе оставалась без допущенного пути, хотя сверенный пул пары был (живой бот Base 29.11.2026:
//! «нет допущенного пути … сторона пула ещё не сверена с квотером», классика при этом исполнима).
//! Порядок топа (задача settle-bsc-regress, 29.11.2026): ранг пула — ДОПУЩЕННАЯ глубина (`usable`): наибольшая глубина
//! в полосе среди его сверенных сторон (несверенная сторона в котировку не идёт — quote/select.rs, её глубина не
//! в счёт), затем полная глубина, затем ссылка пула. Раньше (d66450955) первым ключом было ЧИСЛО сверенных сторон: мелкий
//! пул со сверенными обеими сторонами (мелкая сторона тоже сверяется — решение 393) вытеснял из топа глубокий пул с
//! одной сверенной стороной; маршрут шёл через мелкий пул и не брал даже первую долю объёма (живой бот BSC 29.11.2026,
//! сборка e8fe375c5: 37 893 отказа «ни один путь не взял первую долю объёма (pancakeswap_v2 …: расчёт обмена невозможен
//! (как откат контракта); sphynx_swap …)» за 10 минут, у f9c83908 — ни одного). Сверенный пул по-прежнему раньше
//! несверенного (у несверенного допущенная глубина 0). Число и смысл dex.route_max_pools_per_edge те же; допуск к
//! котировке не меняется — его по-прежнему проверяет quote/select.rs на каждом хопе.
//! «Сверена» = итог стороны «прошла» и сторона не на паузе (check/quoter_sides.rs) — та же часть допуска select.rs
//! usable_with, что меняется сверкой. Прочие части допуска (газ, налог, крючок) ранг не трогают.
//! Смена отметки (check/quoter_one.rs → Registry::set_verified) отмечает пул изменённым через Registry::update — версия
//! реестра растёт (кэш графа, graph_cache.rs) и пул попадает в набор фонового владельца графа (graph_changes.rs), пара
//! пересобирается.
//! Решение 583 (F): в той же отметке — бит fail стороны (Some(Err) или пауза, fail): граф не берёт отказанную сторону
//! (graph_top.rs); переход None → fail будит пересборку пары один раз (всплеск после старта — в сводке dex.check_progress).
//! Кто вызывает: pools/registry.rs (поле и доступ), check/quoter_one.rs (запись), pools/graph.rs, pools/graph_eval.rs
//! (чтение), pools/registry_frozen.rs (копия на момент снимка).
//! От чего зависит: core/types (PoolRef, Side), rust_decimal.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use rust_decimal::Decimal;

use crate::core::types::{PoolRef, Side};

/// Бит стороны в отметке: покупка — 1, продажа — 2. Ошибок нет.
pub fn bit(side: Side) -> u8 {
    match side {
        Side::Buy => 1,
        Side::Sell => 2,
    }
}

/// Решение 583 (F): бит «сторона отказана» — итог сверки Some(Err) или пауза (check/quoter_one.rs пишет рядом с
/// verified). select такую сторону отвергает; граф её не берёт (graph_top.rs). Покупка — 4, продажа — 8. Ошибок нет.
pub fn fail(side: Side) -> u8 {
    bit(side) << 2
}

/// Допущенная глубина пула для ранга топа пары (см. шапку): наибольшая глубина в полосе среди сверенных сторон
/// (`mask` — биты bit), нет сверенных — 0. Принимает: отметку, глубину покупки и продажи в полосе. Ошибок нет.
pub fn usable(mask: u8, buy: Decimal, sell: Decimal) -> Decimal {
    let b = if mask & bit(Side::Buy) != 0 {
        buy
    } else {
        Decimal::ZERO
    };
    let s = if mask & bit(Side::Sell) != 0 {
        sell
    } else {
        Decimal::ZERO
    };
    b.max(s)
}

/// Пул → отметка сверенных сторон (биты bit). Нет записи — 0. Дешёво клонируется (общая карта).
#[derive(Clone, Default)]
pub struct Marks(Arc<RwLock<HashMap<PoolRef, u8>>>);

impl Marks {
    /// Отметка сверенных сторон пула (биты bit; нет записи — 0). Ошибок нет.
    pub fn get(&self, r: &PoolRef) -> u8 {
        let m = self.0.read().unwrap_or_else(|p| p.into_inner());
        m.get(r).copied().unwrap_or(0)
    }

    /// Записывает отметку. Возвращает: сменилась ли. Ошибок нет.
    pub fn set(&self, r: &PoolRef, n: u8) -> bool {
        let mut m = self.0.write().unwrap_or_else(|p| p.into_inner());
        let was = if n == 0 {
            m.remove(r)
        } else {
            m.insert(r.clone(), n)
        };
        was.unwrap_or(0) != n
    }

    /// Копия отметок для набора пулов (замороженный реестр — значения на момент снимка, без общей карты). Ошибок нет.
    pub fn subset<'a>(&self, refs: impl Iterator<Item = &'a PoolRef>) -> Marks {
        let m = self.0.read().unwrap_or_else(|p| p.into_inner());
        let out: HashMap<PoolRef, u8> = refs
            .filter_map(|r| m.get(r).map(|n| (r.clone(), *n)))
            .collect();
        Marks(Arc::new(RwLock::new(out)))
    }
}

impl super::registry::Registry {
    /// Сверенные стороны пулов (см. шапку). Ошибок нет.
    pub fn verified(&self) -> &Marks {
        &self.verified
    }

    /// Записывает отметку сверенных сторон пула (биты bit); сменилась — пул отмечается изменённым (Registry::update без изменения
    /// записи: версия реестра растёт, фоновый граф получает пул в набор изменённых — пара пересобирается). Поколение
    /// состояния пула не меняется (state_gen — только при смене состояния). Принимает: пул, отметку. Ошибок нет.
    pub fn set_verified(&self, r: &PoolRef, n: u8) {
        if self.verified.set(r, n) {
            self.update(r, |_| ());
        }
    }
}
