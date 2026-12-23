//! Файл: core/types/book_levels.rs
//! Что делает: решение 585 ч. 4 (группа 1, design-newfam.md §4) — книга заявок ончейн по уровням (Clober V1, Lighter V1,
//! Mangrove) для PoolState::Levels. Только данные одного блока; расчёт — quote/levels_pricing.rs по правилам контракта
//! каждого вида (Rule). Почему не rubicon::Book: у Rubicon комиссия сверху на principal, у Mangrove — с выхода, у
//! Clober — лоты (raw) и комиссия с выхода, у Lighter — лоты sizeTick без комиссии; менять сериализуемый тип Rubicon —
//! риск его записей.
//! Кто вызывает: pools/{clober_v1, lighter_v1, mangrove}.rs (чтение), quote/levels_pricing.rs (расчёт).
//! Все суммы — сырые единицы ERC-20.
use alloy_primitives::{Address, U256};
use serde::{Deserialize, Serialize};

/// Один уровень стороны книги (в порядке исполнения — лучший первым).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level {
    /// Сколько уровень отдаёт целиком (монета выхода стороны).
    pub out_avail: U256,
    /// Сколько уровень берёт за всё (монета входа стороны).
    pub in_full: U256,
    /// Mangrove: gasreq оффера + offer_gasbase рынка (газ исполнения оффера); Clober / Lighter — 0.
    pub gas: u64,
    /// Mangrove: тик оффера (цена 1.0001^tick входа за выход); прочие — 0.
    pub tick: i32,
    /// Clober: глубина уровня в raw (getDepth); прочие — 0.
    pub raw: u64,
    /// Clober: indexToPrice(priceIndex) уровня (1e18 — PriceBook); прочие — 0.
    pub price: U256,
}

/// Правило исполнения вида (исходник контракта — в шапке quote/levels_pricing.rs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rule {
    /// Clober V1 OrderBook: quoteUnit, дополнения точности 10^(18 − decimals) по индексам tokens, takerFee (1e6).
    Clober { quote: usize, quote_unit: U256, comp: [U256; 2], taker_fee: u32 },
    /// Lighter V1 OrderBook: base — индекс базовой монеты (token0 книги); sizeTick, priceMultiplier; комиссии нет.
    Lighter { base: usize, size_tick: U256, price_mult: U256, book_id: u8 },
    /// Mangrove v2: tickSpacing рынка, предел офферов одного ордера (maxRecursionDepth), комиссия стороны (fee / 10000).
    Mangrove { tick_spacing: U256, max_offers: u32, fee_bps: [u32; 2] },
}

/// Книга рынка на блоке. sides[i] — уровни, принимающие на вход tokens[i] (выход — tokens[1 − i]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelBook {
    /// Рынок: OrderBook Clober / Lighter, ядро Mangrove.
    pub market: Address,
    /// Монеты пары по возрастанию адреса.
    pub tokens: [Address; 2],
    pub sides: [Vec<Level>; 2],
    pub rule: Rule,
}

impl LevelBook {
    /// Индекс стороны по монете входа. None — монета не из пары.
    pub fn side(&self, token_in: Address) -> Option<usize> {
        self.tokens.iter().position(|t| *t == token_in)
    }
    /// Обе стороны пусты (нет уровней). Ошибок нет.
    pub fn empty(&self) -> bool {
        self.sides.iter().all(|s| s.iter().all(|l| l.out_avail.is_zero()))
    }
}
