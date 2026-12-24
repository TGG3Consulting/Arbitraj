//! Файл: venues/bsc_dex/check/source_uni.rs
//! Что делает: источник встречного токена для пробы (кошелёк с монетами, откуда симуляция берёт сумму):
//! - рынок и вселенная без курса с шагом — прежний поиск (taxes_util.rs quote_source): balanceOf у всех глубоких пулов реестра с этим
//!   встречным;
//! - решение 640-б, вселенная с курсом с шагом — пулы пар «токен — хаб» по индексу, свои и рынка, токен с любой стороны, от самых глубоких;
//!   баланс читается по одному, до первого, где хватает. Встречный теперь — хаб, у WETH таких пулов десятки тысяч: прежний поиск читал бы
//!   баланс у каждого.
//!
//! Прочитанные балансы — в Sources, на один проход, как раньше.
//! Кто вызывает: check/{taxes_one, pass_probe, service_tax}.rs.
//! От чего зависит: check/taxes_util.rs, pools/{universe_sides, depth_rate, registry}.rs, node/{call, abi}.rs.
//! Настройки: через universe_sides.rs hubs.

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::{abi::IERC20, call};
use super::super::pools::registry::{Entry, Registry};
use super::super::pools::{depth_rate, universe_sides};
use super::taxes_util::{Sources, quote_source};

/// Источник `need` единиц токена `token` (см. шапку). Принимает: окружение, реестр, балансы прохода, токен, проверяемый пул, сумму, «пул
/// глубокий». Возвращает: адрес; None — такого пула нет. Ошибки: узел.
pub async fn pick(
    ctx: &Ctx,
    reg: &Registry,
    sources: &Sources,
    token: Address,
    exclude: Option<Address>,
    need: U256,
    deep: impl Fn(&Entry) -> bool,
) -> GatewayResult<Option<Address>> {
    let Some(hubs) = universe_sides::hubs(ctx) else {
        return quote_source(ctx, reg, sources, token, exclude, need, deep).await;
    };
    let fits = |a: Address, b: U256| Some(a) != exclude && b >= need;
    let known = sources.of(token);
    if let Some((a, _)) = known.iter().find(|(a, b)| fits(*a, *b)) {
        return Ok(Some(*a));
    }
    for a in candidates(reg, &hubs, token, &deep) {
        if Some(a) == exclude || known.iter().any(|k| k.0 == a) {
            continue;
        }
        let ask = [IERC20::balanceOfCall { owner: a }];
        let Some(b) = call::view_many(ctx, token, &ask, "latest").await?.into_iter().next() else { continue };
        sources.note(token, (a, b));
        if fits(a, b) {
            return Ok(Some(a));
        }
    }
    Ok(None)
}

impl Sources {
    /// Прочитанные за проход балансы токена. Ошибок нет.
    fn of(&self, token: Address) -> Vec<(Address, U256)> {
        self.by_token.lock().unwrap_or_else(|p| p.into_inner()).get(&token).cloned().unwrap_or_default()
    }

    /// Запомнить баланс токена на пуле. Ошибок нет.
    fn note(&self, token: Address, x: (Address, U256)) {
        self.by_token.lock().unwrap_or_else(|p| p.into_inner()).entry(token).or_default().push(x);
    }
}

/// Контракты пулов «токен — хаб» от самых глубоких (см. шапку). Ошибок нет.
fn candidates(reg: &Registry, hubs: &[Address], token: Address, deep: impl Fn(&Entry) -> bool) -> Vec<Address> {
    let mut out: Vec<(Decimal, Address)> = Vec::new();
    for hub in hubs.iter().filter(|h| **h != token) {
        for e in depth_rate::both(reg, token, *hub) {
            // Пары многомонетного пула и общего контракта источником не берутся (решение 295).
            let PoolRef::Contract(a) = e.pool.reference else { continue };
            if e.valid && deep(&e) {
                let last = reg.owner_of(&e.pool.reference).depth().last(&e.pool.reference);
                out.push((last.map(|d| d.band.buy.max(d.band.sell)).unwrap_or_default(), a));
            }
        }
    }
    out.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));
    out.into_iter().map(|x| x.1).collect()
}
