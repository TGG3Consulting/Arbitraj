//! Файл: venues/bsc_dex/exec/flash/mod.rs
//! Что делает: решение 566 (проект DEX↔DEX 4.4, 4.5, 4.9) — контракт-заёмщик FlashCycle кошелька: допущенный заёмщик
//! окружения (Ctx::borrower — запись кошелька, Б3, снимок без замка), кредиторы настройки dex_dex.lenders (виды и
//! номера вида Loan.kind — тот же порядок, что константы contracts/FlashCycle.sol).
//! Подмодули: abi (ABI заёмщика из артефакта), code (артефакты out/flash + SHA-256), onchain (сверка в сети, кэш-карта по
//! кошельку — Н24, прогрев — Н5), deploy / deploy_gate (развёртывание по кнопке, приёмка записью живой симуляции).
//! Кто вызывает: ctx_wallet.rs (exec_info), exec/{cycle_flash, cycle_gate, cycle_dry_flash, flash_fact}.rs,
//! quote/{flash_book, flash_pick}.rs, venue_flash.rs.
//! От чего зависит: settings/accounts/edit_flash.rs (flash_admitted), exec/executor/code.rs (Version), ctx.rs.
//! Настройки: dex_dex.lenders [площадка DEX сети] — строки «вид адрес».

pub mod abi;
pub mod code;
pub mod deploy;
pub mod deploy_gate;
pub mod onchain;

use alloy_primitives::Address;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::executor::code::Version;

/// Вид кредитора — номер Loan.kind контракта (FlashCycle.sol: AAVE_V3 = 0 … PANCAKE_INFINITY = 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    AaveV3 = 0,
    BalancerV2 = 1,
    BalancerV3 = 2,
    UniswapV4 = 3,
    MorphoBlue = 4,
    PancakeInfinity = 5,
}

/// Все виды по номеру — и их имена в настройке.
pub const KINDS: [(Kind, &str); 6] = [
    (Kind::AaveV3, "aave_v3"),
    (Kind::BalancerV2, "balancer_v2"),
    (Kind::BalancerV3, "balancer_v3"),
    (Kind::UniswapV4, "uniswap_v4"),
    (Kind::MorphoBlue, "morpho_blue"),
    (Kind::PancakeInfinity, "pancake_infinity"),
];

impl Kind {
    /// Что делает: имя вида в настройке dex_dex.lenders. Ошибок нет.
    pub fn id(self) -> &'static str {
        KINDS[self as usize].1
    }
}

/// Кредитор строки настройки.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Lender {
    pub kind: Kind,
    pub address: Address,
}

impl Lender {
    /// Что делает: подпись «вид адрес» (как в настройке; в итоге цикла — CycleTradeResult.lender, FlashInfo.lender).
    /// Ошибок нет.
    pub fn label(&self) -> String {
        format!("{} {:#x}", self.kind.id(), self.address)
    }

    /// Что делает: разбор строки «вид адрес». Ошибки (текст): неизвестный вид, не адрес.
    pub fn parse(line: &str) -> Result<Lender, String> {
        let mut it = line.split_whitespace();
        let (Some(k), Some(a), None) = (it.next(), it.next(), it.next()) else {
            return Err(format!("строка «{line}» — нужно «вид адрес»"));
        };
        let kind = KINDS
            .iter()
            .find(|(_, id)| *id == k)
            .map(|(x, _)| *x)
            .ok_or_else(|| format!("вид «{k}» неизвестен (виды: {})", KINDS.map(|(_, id)| id).join(", ")))?;
        let address = a.parse::<Address>().map_err(|_| format!("«{a}» — не адрес"))?;
        Ok(Lender { kind, address })
    }
}

/// Что делает: кредиторы настройки dex_dex.lenders по порядку строк. Ошибки: NotConfigured — не задана или строка не
/// разбирается (причина с номером строки).
pub fn lenders(ctx: &Ctx) -> GatewayResult<Vec<Lender>> {
    let lines = ctx.settings.list("dex_dex.lenders", ctx.at()).map_err(|e| ctx.tag(e))?;
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            Lender::parse(l).map_err(|w| ctx.err(ErrorCode::NotConfigured, format!("dex_dex.lenders, строка {}: {w}", i + 1)))
        })
        .collect()
}

/// Допущенный заёмщик кошелька окружения: (адрес заёмщика, его исполнитель, версия исполнителя).
pub type Borrower = (Address, Address, Option<Version>);

impl Ctx {
    /// Решение 566 (К9, Б3): допущенный заёмщик кошелька счёта окружения на этой площадке — заёмщик записан и сверен,
    /// кошелёк не привязан к строкам не DEX ↔ DEX (settings/accounts/edit_flash.rs flash_admitted; снимок без замка).
    /// Без счёта (строка «пробы») — None. Ошибок нет: адрес не разбирается — None.
    pub fn borrower(&self) -> Option<Borrower> {
        self.account.as_deref()?;
        let acc = self.settings.accounts();
        acc.flash_admitted(self.place.id, self.account.as_deref(), |f| {
            let f = f?;
            let b = f.borrower.parse::<Address>().ok()?;
            let x = f.executor.as_deref()?.parse::<Address>().ok()?;
            Some((b, x, f.version.as_deref().and_then(Version::parse)))
        })
    }
}
