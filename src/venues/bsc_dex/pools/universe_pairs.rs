//! Файл: venues/bsc_dex/pools/universe_pairs.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX, 4.1.1 проекта) — пулы вселенной из токенов одного пула: у пула двух
//! токенов — одна запись, у многотокенного (Balancer V1/V2/V3, Curve, Saddle, Wombat и др., 3+ токена) — запись на
//! каждую пару (UniPool.multi, ключ с парой): рёбра графа — пары, как у рынка в режиме dex.multi_pair (решение 295,
//! multi_pair.rs). Свой токен пула (BPT Balancer ComposableStable, LP Curve в метапуле с ним) и нулевой адрес из пар
//! исключаются; повтор токена — один раз. Ссылка проверки и подключения — universe_attach.rs reference (Multi при
//! dex.multi_pair = да у DEX, иначе Contract — одна пара на пул, как у рынка вне режима).
//! Кто вызывает: pools/universe_balancer.rs, universe_special.rs, universe_registry.rs.
//! От чего зависит: pools/{discover (sorted), universe_store (UniPool)}.rs.
//! Настройки: нет.

use alloy_primitives::Address;

use super::discover::sorted;
use super::universe_store::UniPool;

/// Записи вселенной пула `pool` с токенами `tokens` (см. шапку). Принимает: id DEX, адрес пула, токены пула, источник,
/// блок находки. Возвращает: пары (меньше двух токенов — пусто). Ошибок нет.
pub fn of(family: &str, pool: Address, tokens: &[Address], source: &str, block: u64) -> Vec<UniPool> {
    let mut t: Vec<Address> = tokens.iter().copied().filter(|a| *a != pool && !a.is_zero()).collect();
    t.sort();
    t.dedup();
    let multi = t.len() > 2;
    let mut out = Vec::new();
    for (i, a) in t.iter().enumerate() {
        for b in &t[i + 1..] {
            let (t0, t1) = sorted(*a, *b);
            out.push(UniPool {
                family: family.to_string(),
                address: pool,
                token0: t0,
                token1: t1,
                source: source.to_string(),
                block,
                live: true,
                id: None,
                multi,
                cand: None,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(n: u8) -> Address {
        Address::repeat_byte(n)
    }

    /// Пул двух токенов — одна запись без пары в ключе; трёх (и свой токен пула) — три пары с парой в ключе.
    #[test]
    fn pairs_of_pool() {
        let two = of("x", a(9), &[a(2), a(1)], "tail", 5);
        assert_eq!(two.len(), 1);
        assert_eq!((two[0].token0, two[0].token1, two[0].multi), (a(1), a(2), false));
        assert_eq!(two[0].key(), format!("x:{:#x}", a(9)));
        let three = of("x", a(9), &[a(3), a(9), a(1), a(2), a(1), Address::ZERO], "tail", 5);
        assert_eq!(three.len(), 3);
        assert!(three.iter().all(|p| p.multi && p.token0 < p.token1));
        let keys: std::collections::HashSet<String> = three.iter().map(UniPool::key).collect();
        assert_eq!(keys.len(), 3);
        assert!(of("x", a(9), &[a(1), a(9)], "tail", 5).is_empty());
    }
}
