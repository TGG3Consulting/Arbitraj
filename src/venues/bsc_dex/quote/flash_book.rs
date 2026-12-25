//! Файл: venues/bsc_dex/quote/flash_book.rs
//! Что делает: решение 566 (проект 4.4, И5, F9, F10) — книга займа: по каждому кредитору настройки dex_dex.lenders и
//! токену базы — сколько можно занять сейчас (доступно) и правило комиссии, прочитанные с контрактов кредиторов на
//! блоке (не из настройки — С8): Aave V3 — резерв active, не paused, flashloan enabled (биты 56 / 60 / 63 конфигурации),
//! доступно = balanceOf(aToken), комиссия FLASHLOAN_PREMIUM_TOTAL (в 1/10 000, округление вверх — percentMul не выше);
//! Balancer V2 — доступно balanceOf(Vault), комиссия getFlashLoanFeePercentage сборщика (1e18 = 100 %, mulUp);
//! Balancer V3 — доступно getReservesOf(token) у Vault, комиссии нет; Uniswap V4 / Morpho / Infinity — balanceOf(кредитор),
//! комиссии нет (геттеров нет — 0 по исходникам протоколов; реальная проверка — проба S6 и minProfit, И1, И5).
//! Два круга чтения одним Multicall3 (try_many): первый — по кредиторам, второй — aToken Aave и комиссия сборщика
//! Balancer V2. Одно чтение на (площадка, кредитор, токен, блок) — память на последний блок (повтор в том же блоке —
//! без узла). Сбой одного кредитора — его строка с причиной, остальные читаются (Err всей книги — только сбой узла).
//! Кто вызывает: quote/flash_pick.rs (выбор), quote/cycle_uni_calc.rs (warm — книги прохода одной пачкой), exec/cycle_flash.rs (перечтение на голове — S4), venue_flash.rs.
//! От чего зависит: exec/flash/{mod, abi}.rs, node/call.rs (try_many, decode).
//! Настройки: dex_dex.lenders (через exec/flash::lenders), dex.multicall3 (через call.rs).

use std::collections::BTreeMap;
use std::sync::Mutex;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::exec::flash::abi::ILenderViews as V;
use super::super::exec::flash::{Kind, Lender};
use super::super::node::call;

#[path = "flash_fee.rs"]
mod flash_fee;
pub use flash_fee::Fee;

/// Предложение кредитора: доступно (единицы токена) и правило комиссии.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    pub available: U256,
    pub fee: Fee,
}

/// Строка книги: кредитор и его предложение или причина.
pub type Row = (Lender, Result<Offer, String>);

type Key = (&'static str, Address, Address);
/// Запись книги: блок чтения и предложение или причина.
type Held = (u64, Result<Offer, String>);
static BOOK: Mutex<BTreeMap<Key, Held>> = Mutex::new(BTreeMap::new());
/// Разбор ответа второго круга.
type Finish = Box<dyn Fn(&Bytes) -> Result<Offer, String> + Send>;

/// Что делает: книга займа токена на блоке (см. шапку). Принимает: кредиторов, токен, блок. Возвращает: строки по
/// порядку кредиторов. Ошибки: узел (вся пачка не прочиталась).
pub async fn read(ctx: &Ctx, lenders: &[Lender], token: Address, block: u64) -> GatewayResult<Vec<Row>> {
    warm(ctx, lenders, &[token], block).await?;
    let one = |l: &Lender| known(ctx, &[*l], token, block).and_then(|mut rows| rows.pop());
    Ok(lenders.iter().map(|l| one(l).unwrap_or_else(|| (*l, Err("не прочитан".into())))).collect())
}

/// Решение 668: книги многих токенов — одной пачкой в память (проход кругов читал их по одной, два обращения к узлу на
/// токен). Прочитанное на этом блоке не повторяется. Принимает: кредиторов, токены, блок. Ошибки: узел.
pub async fn warm(ctx: &Ctx, lenders: &[Lender], tokens: &[Address], block: u64) -> GatewayResult<()> {
    let tag = format!("0x{block:x}");
    let all = tokens.iter().flat_map(|t| lenders.iter().map(move |l| (*l, *t)));
    let todo: Vec<(Lender, Address)> = all.filter(|(l, t)| known(ctx, &[*l], *t, block).is_none()).collect();
    let first: Vec<(Address, Bytes)> = todo.iter().flat_map(|(l, t)| first_calls(l, *t)).collect();
    let mut it = call::try_many(ctx, &first, &tag).await?.into_iter();
    let mut second: Vec<(Address, Bytes)> = Vec::new();
    let mut partial: Vec<(Lender, Address, Result<Partial, String>)> = Vec::new();
    for (l, t) in &todo {
        let r: Vec<Result<Bytes, String>> = it.by_ref().take(first_calls(l, *t).len()).collect();
        let p = first_parse(l, *t, &r);
        if let Ok(Partial::Need(to, data, _)) = &p {
            second.push((*to, data.clone()));
        }
        partial.push((*l, *t, p));
    }
    let mut more = call::try_many(ctx, &second, &tag).await?.into_iter();
    for (l, t, p) in partial {
        let r = match p {
            Ok(Partial::Done(o)) => Ok(o),
            Ok(Partial::Need(_, _, finish)) => more.next().unwrap_or(Err("нет ответа".into())).and_then(|b| finish(&b)),
            Err(e) => Err(e),
        };
        BOOK.lock().unwrap_or_else(|p| p.into_inner()).insert((ctx.place.id, l.address, t), (block, r));
    }
    Ok(())
}

/// Что делает: книга из памяти, если каждый кредитор прочитан на этом блоке; иначе None. Ошибок нет.
pub fn known(ctx: &Ctx, lenders: &[Lender], token: Address, block: u64) -> Option<Vec<Row>> {
    let m = BOOK.lock().unwrap_or_else(|p| p.into_inner());
    let row = |l: &Lender| m.get(&(ctx.place.id, l.address, token)).filter(|(b, _)| *b == block).map(|(_, r)| (*l, r.clone()));
    lenders.iter().map(row).collect()
}

/// Итог первого круга: готово или нужен второй вызов (адрес, данные, разбор).
enum Partial {
    Done(Offer),
    Need(Address, Bytes, Finish),
}

/// Что делает: вызовы первого круга по виду кредитора. Ошибок нет.
fn first_calls(l: &Lender, token: Address) -> Vec<(Address, Bytes)> {
    let enc = |c: Vec<u8>| Bytes::from(c);
    match l.kind {
        Kind::AaveV3 => vec![
            (l.address, enc(V::getReserveDataCall { asset: token }.abi_encode())),
            (l.address, enc(V::FLASHLOAN_PREMIUM_TOTALCall {}.abi_encode())),
        ],
        Kind::BalancerV2 => vec![
            (token, enc(V::balanceOfCall { account: l.address }.abi_encode())),
            (l.address, enc(V::getProtocolFeesCollectorCall {}.abi_encode())),
        ],
        Kind::BalancerV3 => vec![(l.address, enc(V::getReservesOfCall { token }.abi_encode()))],
        Kind::UniswapV4 | Kind::MorphoBlue | Kind::PancakeInfinity => {
            vec![(token, enc(V::balanceOfCall { account: l.address }.abi_encode()))]
        }
    }
}

/// Что делает: разбор первого круга. Ошибки (текст): откат, ответ не по ABI, резерв Aave не годен для займа.
fn first_parse(l: &Lender, token: Address, r: &[Result<Bytes, String>]) -> Result<Partial, String> {
    let get = |i: usize| r.get(i).cloned().unwrap_or(Err("нет ответа".into()));
    let dec = |e: crate::gateway::errors::GatewayError| e.message;
    match l.kind {
        Kind::AaveV3 => {
            let words = call::decode::<V::getReserveDataCall>(&get(0)?).map_err(dec)?;
            let premium = call::decode::<V::FLASHLOAN_PREMIUM_TOTALCall>(&get(1)?).map_err(dec)?;
            let cfg = words[0];
            let bit = |n: usize| cfg.bit(n);
            if !bit(56) || bit(60) || !bit(63) {
                return Err("резерв Aave не активен, на паузе или займ выключен (getReserveData.configuration)".into());
            }
            // Доступно = баланс токена базы на aToken (резерв держит aToken): второй вызов — token.balanceOf(aToken).
            let a_token = Address::from_word(alloy_primitives::B256::from(words[8]));
            let fee = Fee::Bps(premium);
            let data = Bytes::from(V::balanceOfCall { account: a_token }.abi_encode());
            let finish = move |b: &Bytes| {
                let available = call::decode::<V::balanceOfCall>(b).map_err(|e| e.message)?;
                Ok(Offer { available, fee })
            };
            Ok(Partial::Need(token, data, Box::new(finish)))
        }
        Kind::BalancerV2 => {
            let available = call::decode::<V::balanceOfCall>(&get(0)?).map_err(dec)?;
            let collector = call::decode::<V::getProtocolFeesCollectorCall>(&get(1)?).map_err(dec)?;
            let data = Bytes::from(V::getFlashLoanFeePercentageCall {}.abi_encode());
            let finish = move |b: &Bytes| {
                let p = call::decode::<V::getFlashLoanFeePercentageCall>(b).map_err(|e| e.message)?;
                Ok(Offer { available, fee: Fee::Wad(p) })
            };
            Ok(Partial::Need(collector, data, Box::new(finish)))
        }
        Kind::BalancerV3 => {
            let available = call::decode::<V::getReservesOfCall>(&get(0)?).map_err(dec)?;
            Ok(Partial::Done(Offer { available, fee: Fee::Zero }))
        }
        Kind::UniswapV4 | Kind::MorphoBlue | Kind::PancakeInfinity => {
            let available = call::decode::<V::balanceOfCall>(&get(0)?).map_err(dec)?;
            Ok(Partial::Done(Offer { available, fee: Fee::Zero }))
        }
    }
}

/// Т9 flash_lenders_<сеть> на записях живой симуляции (решение 579, этап 4).
#[cfg(test)]
#[path = "flash_book_rec.rs"]
mod rec;

/// v7-1: кредитор = хранилище шага — по записям tests/data/flash_busy_2026-12-23.
#[cfg(test)]
#[path = "flash_busy_rec.rs"]
mod busy_rec;

#[cfg(test)]
mod tests {
    use super::*;

    /// И5: комиссия округляется вверх (не меньше, чем возьмёт кредитор): Aave 5 / 10 000, Balancer V2 доля 1e18.
    #[test]
    fn fee_rounds_up() {
        assert_eq!(Fee::Zero.of(U256::from(1_000u64)), U256::ZERO);
        assert_eq!(Fee::Bps(5).of(U256::from(10_000u64)), U256::from(5u64));
        assert_eq!(Fee::Bps(5).of(U256::from(10_001u64)), U256::from(6u64));
        let half = U256::from(5u64) * U256::from(10u64).pow(U256::from(17u64));
        assert_eq!(Fee::Wad(half).of(U256::from(3u64)), U256::from(2u64));
    }
}
