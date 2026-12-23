//! Файл: core/types/cost.rs
//! Что делает: затраты сделки (вид, сумма, в чём, шаг маршрута) и маршрут обмена на DEX (прямой пул или умный).
//! Кто вызывает: адаптеры (котировка, стоимость вывода), ядро (полный список затрат, решение 35),
//! интерфейс (расчёт кандидата).
//! От чего зависит: core/types/pool.rs, rust_decimal.
//! Настройки: нет.
//!
//! Правило: адаптер кладёт в котировку всё, что знает о своей стороне сделки; ядро добавляет своё
//! (вывод, возврат USDT, запас на движение цены) и переводит всё в USDT по живым ценам.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::pool::{PoolKind, PoolRef};

/// Вид затраты. Список — решение 35 и CLAUDE.md («все затраты»).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CostKind {
    /// Торговая комиссия биржи (в той валюте, что списывает биржа).
    TradeFee,
    /// Отдельный фиксированный платёж протоколу из нативного остатка кошелька.
    ProtocolFee,
    /// Комиссия пула (V2 — из настройки; V3 — fee(); V4 — текущая lp+protocol).
    PoolFee,
    /// Остаток от округления количества по шагу биржи.
    StepRemainder,
    /// Газ обмена (нативная монета сети, dex.gas_ticker; BNB на BSC).
    Gas,
    /// Газ разрешения approve/Permit2 — только в первый раз на монету (нативная монета сети).
    ApproveGas,
    /// Газ перевода монеты из кошелька на биржу (нативная монета сети).
    TransferGas,
    /// Газ обёртки нативной монеты в транзакции обмена (решение 62): WRAP_ETH при продаже BNB на DEX, UNWRAP_WETH
    /// при покупке (BNB) — сверх газа того же обмена токеном WBNB, измерено пробным обменом.
    WrapGas,
    /// Налог токена при покупке.
    BuyTax,
    /// Налог токена при продаже.
    SellTax,
    /// Налог токена при переводе.
    TransferTax,
    /// Решение 253, дополнение: недостача перевода по факту — потеря монеты при выводе с биржи, не объяснённая комиссией
    /// вывода и налогом перевода (core/withdraw_seen.rs, при transfer.seen_cost).
    TransferShortfall,
    /// Решение 413 (t198): удержание биржи-получателя при зачислении — на счёт пришло меньше записи депозита (живой
    /// случай WKC → MEXC 18.11: ровно −2 % налога токена). Замер или консервативное допущение — core/deposit_hold.rs.
    DepositHold,
    /// Влияние крючка группы B/C, измеренное пробным обменом.
    HookImpact,
    /// Чаевые каналу отправки (нативная монета сети).
    ChannelTip,
    /// Комиссия вывода биржи.
    WithdrawFee,
    /// Стоимость перегона USDT обратно (режим «в каждой сделке», решение 34) — считает ядро.
    UsdtReturn,
    /// Запас на движение цены за время перевода r = выручка·(1 − e^(−k·σ·√T)) (решение 390) — считает ядро.
    PriceMoveReserve,
}

/// Одна затрата.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    pub kind: CostKind,
    /// Сумма в единицах `asset`, неотрицательная.
    pub amount: Decimal,
    /// В чём: «USDT», «BNB» или тикер монеты.
    pub asset: String,
    /// true — уже учтено в средней цене котировки (показывается для прозрачности, повторно не вычитается);
    /// false — вычитается отдельно.
    pub in_price: bool,
    /// Шаг маршрута обмена, к которому относится затрата (решение 52): комиссия пула, проскальзывание,
    /// газ, налог — на каждом шаге «USDT → BNB», «BNB → монета». None — затрата всего маршрута или не обмена
    /// (комиссия биржи, вывод, возврат USDT, запас r). Прямой одношаговый маршрут — шаг 1.
    #[serde(default)]
    pub step: Option<RouteStep>,
    /// Решение 219: торговая комиссия, которую биржа берёт монетой скидки (GT у Gate, BNB у Binance), а сумма известна
    /// только в `asset` (USDT-эквивалент по ставке со скидкой: цены монеты скидки у адаптера нет). Тикер монеты
    /// скидки — из `asset` не списывается (не входит в предел списания котируемой монеты, не уменьшает количество
    /// монет), в прибыль идёт по сумме в `asset`. None — списывается сама `asset`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_in: Option<String>,
}

/// Шаг маршрута обмена: номер (с 1) и пара токенов «откуда → куда» (решение 52).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RouteStep {
    /// Номер шага по порядку, с 1.
    pub index: u32,
    /// Тикер того, что отдаём на шаге (например «USDT»).
    pub from: String,
    /// Тикер того, что получаем на шаге (например «BNB»).
    pub to: String,
    /// Адреса токенов в BSC (адрес — главный идентификатор); None — нативная монета или неизвестно.
    pub from_token: Option<alloy_primitives::Address>,
    pub to_token: Option<alloy_primitives::Address>,
}

impl Cost {
    /// Создаёт затрату без шага маршрута. Принимает: вид, сумму, актив, учтена ли в цене. Ошибок нет.
    pub fn new(kind: CostKind, amount: Decimal, asset: impl Into<String>, in_price: bool) -> Self {
        Self {
            kind,
            amount,
            asset: asset.into(),
            in_price,
            step: None,
            paid_in: None,
        }
    }

    /// Решение 219: та же затрата, но платится монетой скидки `coin` (см. поле paid_in). Ошибок нет.
    pub fn paid_with(mut self, coin: impl Into<String>) -> Self {
        self.paid_in = Some(coin.into());
        self
    }

    /// Привязывает затрату к шагу маршрута (адаптер DEX — для каждого обмена маршрута).
    /// Принимает: шаг. Возвращает: ту же затрату с шагом.
    pub fn with_step(mut self, step: RouteStep) -> Self {
        self.step = Some(step);
        self
    }
}

/// Режим обмена на DEX (решения 29, 38, 80).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RouteMode {
    /// Лучший одиночный пул, прямой контракт обмена.
    Direct,
    /// Маршрут через несколько пулов (хопы, доли), исполняет официальный Universal Router.
    Smart,
    /// Маршрут по локальному графу токенов (решение 80): любые площадки и промежуточные монеты, сплит между пулами.
    /// Исполнимость одной транзакцией — поле DexRoute.executable (решение 84).
    Graph,
    /// Одна подписанная RFQ. Идентификатор привязывает цену и вызов; подпись хранится только у адаптера в памяти.
    Rfq(alloy_primitives::B256),
    /// Проверенный личный Ethereum-вызов через AllowanceHolder зарегистрированного 0x Settler.
    ZeroEx(alloy_primitives::B256),
    /// Индикативные уровни: до внешней финальной котировки отправлять нечего.
    RfqIndicative,
    /// Исполняемый снимок и сугубо индикативная книга цены строителя следующего блока.
    Slot(alloy_primitives::B256),
    SlotIndicative,
    /// Собственный слот PropAMM для денежного шага. До финальной котировки билета нет.
    PropSettlementSlot(Option<alloy_primitives::B256>),
    /// Обычная заявка Raindex и отдельный однократный своп в денежном круге.
    Raindex(Option<alloy_primitives::B256>),
    RaindexSettlement(Option<alloy_primitives::B256>),
    /// Одна подписанная котировка Native в валюте исходного денежного шага.
    NativeRfqSettlement(Option<alloy_primitives::B256>),
    /// Поручение PancakeSwap X. У предварительной котировки ещё нет билета.
    PancakeX(Option<alloy_primitives::B256>), /** Решение 585 ч. 4: ордер Tristero (Permit2, исполняет филлер; None — предварительная котировка без билета). */ Tristero(Option<alloy_primitives::B256>),
    /// Подтверждаемое релеем EIP-712 поручение Ryze и предварительная цена.
    Relay(alloy_primitives::B256),
    RelayIndicative,
    /// Исполнимый снимок ончейн-книги, привязанный адаптером к параметрам ордера.
    Orderbook(alloy_primitives::B256),
    /// Глубина ончейн-книги для подбора размера до подтверждения условий исполнения.
    OrderbookIndicative,
}

impl RouteMode {
    /// Билет для чтения исходной квитанции строителя. Старые записи сериализованы как Slot(id).
    pub fn slot_ticket(self) -> Option<alloy_primitives::B256> {
        match self {
            Self::Slot(id) | Self::PropSettlementSlot(Some(id)) => Some(id),
            _ => None,
        }
    }
}

/// Выбранная ставка опубликованного ABI роутера.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RouterFeeMode {
    Standard,
    Rebate,
    /// Официальный роутер проверяет валовую выплату ETH; аванс прибавлен к подписанному минимуму.
    NativeGrossMinimum,
    /// Canonical LLAMMA pool, signed maximum input and optional exact target.
    Llamma {
        target: alloy_primitives::Address,
        maximum: alloy_primitives::U256,
        desired: Option<alloy_primitives::U256>,
        v5: Option<alloy_primitives::Address>,
    },
    /// Settlement through the configured Mooniswap wallet, preserving native ETH or wrapped ERC20.
    Mooniswap {
        target: alloy_primitives::Address,
        native: bool,
        native_cash: bool,
    },
    /// Личный EulerSwapWallet в шаге 17 существующего исполнителя.
    EulerModuleV5 {
        module: alloy_primitives::Address,
        executor: alloy_primitives::Address,
    },
    DefiPlaza {
        target: alloy_primitives::Address,
        native: bool,
        native_cash: bool,
    },
    /// Original YieldBasis market paid through a module bound to its Ethereum factory.
    YieldBasis {
        target: alloy_primitives::Address,
        native: bool,
        native_cash: bool,
        /// Raw input paid by the selected wallet simulation, in the original input token.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        principal: Option<alloy_primitives::U256>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        v5: Option<alloy_primitives::Address>,
    },
    /// Signed Bancor v2.1 source path with its wallet currency and original raw debit.
    BancorLegacy {
        target: alloy_primitives::Address,
        native: bool,
        native_cash: bool,
        principal: Option<alloy_primitives::U256>,
        v5: Option<alloy_primitives::Address>,
    },
    /// Protected BPool with explicit exact-output budget and native/WETH settlement mode.
    BalancerV1 {
        target: alloy_primitives::Address,
        native: bool,
        native_cash: bool,
        desired: Option<alloy_primitives::U256>,
    },
    /// Original Bancor amount mode and the fee class verified for the actual caller.
    BancorV3 {
        target: alloy_primitives::Address,
        module: bool,
        native: bool,
        native_cash: bool,
        exempt: bool,
        desired: Option<alloy_primitives::U256>,
    },
    /// Original V1 exchange or a wallet module, with explicit physical ETH settlement.
    UniswapV1 {
        target: alloy_primitives::Address,
        module: bool,
        native: bool,
        native_cash: bool,
    },
    /// Нативный ETH Omni Flux, подписанный Universal Router и направление расчёта.
    FluxEth {
        target: alloy_primitives::Address,
        native_cash: bool,
    },
    /// Нативный расчёт через принятый модуль кошелька. Адрес и денежная сторона сохраняются в поручении.
    NativeWallet {
        target: alloy_primitives::Address,
        native_cash: bool,
    },
    /// Защитный модуль ERC20 выбран по чистой выплате и закреплён до подписи.
    ProtectedWallet {
        target: alloy_primitives::Address,
    },
    /// DAGrow SSP: точный вход или заявленная сумма выхода, привязанные к адресу исполнения.
    /// В подписанном поручении площадки явно разрешён либо запрещён резервный рынок.
    /// Полная отдельная плата нативной монетой за подписанное поручение между ERC20.
    NativeFlat {
        target: alloy_primitives::Address,
        wei: alloy_primitives::U256,
    },
    VenueFallback {
        target: alloy_primitives::Address,
        allowed: bool,
    },
    FluidHop {
        target: alloy_primitives::Address,
        principal: alloy_primitives::U256,
    },
    WalletBounds {
        target: alloy_primitives::Address,
        desired: Option<alloy_primitives::U256>,
    },
    Dagrow {
        target: alloy_primitives::Address,
        desired: Option<alloy_primitives::U256>,
    },
    /// Ethereum Antfarm reimburses physical ATF from this trade's output, in the same call.
    AntfarmProceeds {
        target: alloy_primitives::Address,
        tier: u16,
        loan: bool,
    },
    /// Семейство Carbon сохраняет прямой контроллер или выбранный модуль и физическую расчётную валюту.
    CarbonWallet {
        module: Option<alloy_primitives::Address>,
        native_cash: bool,
        #[serde(default)]
        allocation: Option<alloy_primitives::B256>,
    },
    /// Нативная расчётная валюта; фиксируется вид минимума выбранного публичного ABI.
    NativeSettlement {
        gross_minimum: bool,
    },
    MotoswapPath {
        target: alloy_primitives::Address,
        principal: alloy_primitives::U256,
    },
}

/// Один пул на пути доли.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteHop {
    /// Вид пула у адаптера (id области «DEX»).
    pub family: String,
    pub kind: PoolKind,
    pub pool: PoolRef,
    /// Вариант одного и того же обмена, зафиксированный сравнением чистой выплаты.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee_mode: Option<RouterFeeMode>,
}

/// Доля маршрута: часть входа идёт по цепочке пулов.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteLeg {
    /// Доля входа, 0–1. У прямого обмена — одна доля 1.
    pub share: Decimal,
    pub hops: Vec<RouteHop>,
    /// Ожидаемый выход доли по расчёту адаптера (в единицах выходного актива).
    pub expected_out: Decimal,
}

/// Маршрут обмена на DEX, на который рассчитана котировка; тот же маршрут уходит в TradeRequest.
#[derive(Debug, Clone, PartialEq)]
pub struct DexRoute {
    pub mode: RouteMode,
    pub legs: Vec<RouteLeg>,
    /// Блок, по состоянию которого посчитан маршрут.
    pub block: u64,
    /// Оценка газа обмена (единиц газа).
    pub gas_units: u64,
    /// Исполним ли маршрут одной транзакцией как есть (решение 84): прямая форма (один пул) или всё через один
    /// Universal Router (умный путь PancakeSwap). false — маршрут выходит за один роутер и нужен бандл свопов
    /// (решение 84, фаза исполнения): это сигнал/карточка, авто-сделкой пока не исполняется. Direct/Smart — всегда true.
    pub executable: bool,
    /// Причина неисполнимости как есть (для карточки сигнала, решение 74). None — исполним.
    pub exec_note: Option<String>,
}

#[path = "route_wire.rs"]
mod route_wire;
