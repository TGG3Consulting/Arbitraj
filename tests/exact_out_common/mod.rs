//! Файл: tests/exact_out_common/mod.rs
//! Что делает: решение 620 (К9) — покупка (точный выход) через пул без обратной формулы на записанном состоянии пула.
//! Нужный выход — прямой расчёт бота на записанной сумме (что он равен ответу сети, доказывает тест, который зовёт);
//! проверка — тем же путём, что в маршруте (quote/exact_out_fit.rs swap_out): выход не меньше нужного, вход не дороже
//! записанного больше чем на цену одной единицы выхода или 1e-12 себя, число прямых расчётов в пределе.
//! Кто вызывает: tests/{base_ethereum_smardex, arb_curve_crypto_tweak_live, base_e3, arbitrum_basin_live, arbitrum_fluid_t1,
//! arbitrum_shell, ethereum_ekubo_v2}.rs.
//! От чего зависит: tests/route_common (окружение, запись реестра), arb::venues::bsc_dex::quote. Моков нет.

use std::cell::Cell;

use alloy_primitives::{Address, U256};
use serde_json::json;

use arb::core::types::PoolState;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::bins::BinMap;
use arb::venues::bsc_dex::quote::exact_out_fit::{NAME, fit, needs_fit, swap_out};
use arb::venues::bsc_dex::quote::pool_quote;

/// Предел прямых расчётов — совет dex.exact_out_fit_max_iters. Записи доходят до края пула, а покупка всего резерва берёт до 52.
const ITERS: usize = 64;

/// Проверка покупок одного вида и её счёт.
pub struct Buys {
    // Окружению нужны задачи журнала и сырого лога — среда выполнения живёт вместе с ним.
    _rt: tokio::runtime::Runtime,
    ctx: Ctx,
    bought: usize,
    refused: usize,
    most: usize,
    total: usize,
}

impl Buys {
    pub fn new() -> Buys {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = rt.block_on(async {
            let c = super::route_common::ctx().await;
            let own = Scope::Venue("bsc_dex".into());
            c.settings.set(NAME, own, Some(json!(ITERS)), "тест").await.unwrap();
            c
        });
        Buys { _rt: rt, ctx, bought: 0, refused: 0, most: 0, total: 0 }
    }

    /// Покупка выхода, который пул вида `kind` даёт на записанный вход `amount` токена 0 (`zero_in`) или 1. Прямой расчёт
    /// без выхода или на часть входа — счёт отказов. Паника — подбор не прошёл проверку (см. шапку).
    pub fn check(
        &mut self,
        kind: &str,
        (token0, token1): (Address, Address),
        (state, bins): (PoolState, Option<BinMap>),
        zero_in: bool,
        amount: U256,
    ) {
        let mut e = super::route_common::base(kind, None, Address::repeat_byte(0x62), token0, token1);
        (e.pool.token0, e.pool.token1) = (token0, token1);
        (e.pool.state, e.bins) = (state, bins);
        assert!(needs_fit(&e), "{kind}: подбор не включён");
        let token_in = if zero_in { token0 } else { token1 };
        let calls = Cell::new(0);
        let pay = |x: U256| {
            calls.set(calls.get() + 1);
            let s = pool_quote::swap(&self.ctx, &e, token_in, true, x).ok()?;
            s.complete.then_some(s.amount_out)
        };
        let Some(want) = pay(amount).filter(|o| !o.is_zero()) else {
            self.refused += 1;
            return;
        };
        calls.set(0);
        let label = format!("{kind} zero_in={zero_in} вход {amount} выход {want}");
        let (x, y) = fit(want, ITERS, pay).unwrap_or_else(|| panic!("{label}: вход не подобран"));
        let spent = calls.get();
        let s = swap_out(&self.ctx, &e, token_in, want).unwrap_or_else(|w| panic!("{label}: {}", w.message));
        assert_eq!((s.amount_in, s.amount_out, s.complete), (x, y, true), "{label}");
        assert!(y >= want, "{label}: выход {y}");
        let unit = (amount / want).max(U256::ONE);
        // Кривая Tricrypto не монотонна: Ньютон и кубический корень дают шум в последних знаках. Подбор кончается рядом с входом, где
        // выхода мало, — он бывает и правее записанного. Поэтому сверх цены единицы — 1e-12 входа.
        let noise = amount / U256::from(1_000_000_000_000u64);
        assert!(x <= amount + unit.max(noise), "{label}: вход {x} дороже записанного, расчётов {spent}");
        self.bought += 1;
        self.most = self.most.max(spent);
        self.total += spent;
    }

    /// Итог вида: покупок не меньше `least`, прямых расчётов не больше предела. Ошибок нет (паника — меньше).
    pub fn done(self, least: usize) {
        let mean = self.total / self.bought.max(1);
        println!("покупок {}, без выхода {}, расчётов: всего {}, в среднем {mean}, больше всего {}", self.bought, self.refused, self.total, self.most);
        assert!(self.bought >= least, "покупок {} < {least}", self.bought);
        assert!(self.most <= ITERS);
    }
}
