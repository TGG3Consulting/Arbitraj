//! Файл: venues/bsc_dex/quote/cycle_turns.rs
//! Что делает: решение 695 — в каком порядке пробовать повороты круга DEX ↔ DEX (с какой монеты начинать). Плагин пулов Nami и
//! Supernova после чужого обмена может сам обменять в других пулах (Reflex) и сдвинуть цену следующих шагов круга. Поэтому такой шаг
//! ставится последним: своих шагов после него нет. Раньше любой круг с таким пулом получал отказ — 27.12.2026 это 267 кругов бота
//! Ethereum, в том числе единственные выше порога прибыли.
//! Последним не поставить (таких пулов в круге два, у кредиторов нет нужной монеты) — берётся прочий поворот: проба
//! eth_simulateV1 исполняет настоящий плагин, а наименьший выход в транзакции не даёт сделке закрыться в минус.
//! Кто вызывает: quote/cycle_bases.rs (choose). От чего зависит: pools/family_variant.rs. Настроек нет.

use super::route_paths::RoutePath;

/// Повороты круга: номера первого шага по порядку и сколько первых из них предпочтительны (0 — предпочтения нет).
#[derive(Debug, PartialEq, Eq)]
pub struct Turns {
    pub order: Vec<usize>,
    pub first: usize,
}

/// Повороты круга `path` (см. шапку). Ошибок нет.
pub fn of(path: &RoutePath) -> Turns {
    order(&path.steps.iter().map(|s| s.edge.entry.family.variant.external_algebra_swap()).collect::<Vec<_>>())
}

/// Повороты по признаку шагов «плагин может обменять в других пулах». Ошибок нет.
fn order(outside: &[bool]) -> Turns {
    let n = outside.len();
    let mut at = outside.iter().enumerate().filter(|x| *x.1).map(|x| x.0);
    match (at.next(), at.next()) {
        (Some(k), None) if n > 1 => Turns { order: (1..=n).map(|i| (k + i) % n).collect(), first: 1 },
        _ => Turns { order: (0..n).collect(), first: 0 },
    }
}

#[cfg(test)]
mod tests {
    use super::{Turns, order};

    #[test]
    fn the_only_outside_step_goes_last_first() {
        assert_eq!(order(&[false, true, false]), Turns { order: vec![2, 0, 1], first: 1 });
        assert_eq!(order(&[false, true]), Turns { order: vec![0, 1], first: 1 });
    }

    #[test]
    fn no_preference_without_it_or_with_two() {
        assert_eq!(order(&[false, false]), Turns { order: vec![0, 1], first: 0 });
        assert_eq!(order(&[true, false, true]), Turns { order: vec![0, 1, 2], first: 0 });
    }
}
