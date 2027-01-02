//! Файл: core/types/mod.rs
//! Что делает: общие типы ядра — единый язык данных между ядром, шлюзом, адаптерами и интерфейсом.
//! Кто вызывает: весь проект.
//! От чего зависит: account.rs (id счёта DEX, решение 132), cash.rs и px.rs (валюта пары и цены, решение 770), chain.rs (id сети, решение 416), balance.rs, market.rs, pool.rs, trade.rs, fee.rs (часть комиссии ордера), cost.rs, transfer.rs, check.rs, send.rs, send_stall.rs (застревание очереди, решение 497 E1), control.rs, directory.rs, dex_cycle.rs, dex_graph.rs (фоновый граф маршрутов DEX, решение 308), cycle_trade.rs, dry_swap.rs, executor.rs, hold.rs (удержания вывода, решение 150), presell.rs (симуляция продажи DEX до покупки, решение 234), delist.rs (делистинги, решение 175), manual_feed.rs (записи экрана «Ручное управление» с кнопками, решение 156), window.rs, pool_cond_stat.rs (статистика условия пулов, решение 439), pool_ekubo.rs (пул Ekubo, решение 447).
//! Настройки: нет.
//!
//! Это стык: менять только через запрос на изменение стыка (docs/AGENTS.md).

pub mod account;
pub mod ambient;
pub mod balance;
pub mod balancer_v1;
pub mod bancor_legacy;
pub mod bancor_v3;
pub mod bundles;
// Решение 770: валюта пары биржи (cash.rs), цена в валюте пары и в валюте сети (px.rs).
pub mod cash;
pub mod chain;
pub mod check;
pub mod control;
pub mod cost;
pub mod cycle_trade;
pub mod defiplaza;
pub mod delist;
pub mod dex_cycle;
pub mod dex_graph;
pub mod directory;
pub mod dry_swap;
pub mod executor;
pub mod fee;
pub mod fluid_dex_lite;
pub mod hold;
pub mod llamma;
pub mod shared_arc;
pub mod manual_feed;
pub mod market;
pub mod pool;
pub mod pool_amp;
pub mod pool_basin;
pub mod pool_cond_stat;
pub mod pool_crypto;
pub mod pool_dagrow_temple;
pub mod pool_depth;
pub mod pool_ekubo;
pub mod pool_fictive;
pub mod pool_lb;
pub mod pool_ledger;
pub mod pool_oracle;
pub mod pool_proteus;
pub mod pool_smart;
pub mod pool_solidly;
pub mod pool_stable_debug;
pub mod pool_tick_bin;
pub mod pool_vault;
pub mod pool_vault_v2;
pub mod pool_vault_v3;
pub mod pool_wombat;
pub mod presell;
pub mod px;
pub mod rubicon;
// Решение 585 ч. 4: книги заявок ончейн по уровням (Clober V1, Lighter V1, Mangrove).
pub mod book_levels;
pub mod send;
pub mod send_stall;
pub mod surge;
pub mod tip_share;
pub mod trade;
pub mod transfer;
pub mod uniswap_v1;
pub mod window;
pub mod yield_basis;
pub mod yield_basis_virtual;
pub mod yield_basis_crypto;

pub use account::DexAccountId;
pub use balance::{BalanceChange, BalanceKind};
pub use cash::{Cash, Pair};
pub use chain::ChainId;
pub use check::{
    BlockReason, CheckState, CoinBlock, CoinCheck, ExitGap, ExitTax, HookImpact, HookLadder,
    HookStep, PoolCheck, TaxKind, TokenTaxes,
};
pub use control::{
    BalanceRecovery, CoinGasStats, CommandSource, ManualAction, ManualCommand, ManualHolding,
    SaleLeast, StuckAlert,
};
pub use cost::{Cost, CostKind, DexRoute, RouteHop, RouteLeg, RouteMode, RouteStep, RouterFeeMode};
pub use cycle_trade::{CycleProof, CycleQuote, CycleTradeRequest, CycleTradeResult};
pub use delist::{DelistItem, Delistings};
pub use dex_cycle::{DexCycle, DexCycleHop, FlashInfo};
pub use dex_graph::{DexGraphFull, DexGraphRound, DexGraphState};
pub use directory::{
    DirectoryPool, DirectoryStatus, DirectoryToken, FactoryScan, IndexerDex, PoolDirectory,
};
pub use dry_swap::{DexDrySwap, DrySwapPool};
pub use executor::{ExecutorClassProof, ExecutorDeployQuote, ExecutorDeployed};
pub use hold::{HoldItem, WithdrawHold, WithdrawReady};
pub use manual_feed::{ManualButton, ManualRecord, RecordKind, SecondAsk};
pub use market::{Asset, Direction, OrderBook, PriceLevel, VenueId};
pub use pool::{
    AmmalgamState, AmpV2Data, AntfarmBook, AntfarmFunds, AntfarmLimits, AntfarmMarket,
    BasinFunction, BasinWellData, BrokerbotState, CandySwapState, CarbonOrder, CarbonState,
    CarbonStrategy, ColReserves, CryptoData, CryptoMath, CryptoTweak, DagrowState, DebtReserves,
    EkuboData, EkuboMev, EkuboTick, EkuboTwamm, EmpireState, EtherVistaState, FeeRule, FictiveData,
    HookGroup, HookInfo, LadderPoint, LbBinData, MemeboxState, MintClubState, MooniswapState,
    MotoswapState, OraclePmmData, OracleStale, PmmData, Pool, PoolKind, PoolRef, PoolState, ProteusData,
    ProteusUtility, SmartColDebtData, SolidlyFee, SolidlyGate, StableData, StableGuard, StableNg,
    TempleState, TickBinData, TickReserves, ToonState, UmbraeDammState, VaultCurve, VaultPoolData,
    VirtualsState, WombatData,
};
pub use pool_cond_stat::{PoolCondCounts, PoolCondStat};
pub use pool_depth::{CrossCheck, PoolDepth, SideCheck, UnreadPool};
pub use presell::{DexPresell, NoCredit, PresellOutcome, PresellShort};
pub use px::{Main, Mains, OwnBook, OwnPx, Px, Unit, UnitBook, UnitPx};
pub use send::{
    ChainTx, ChannelState, SendChannelInfo, SendChannelStats, SendMethod, TxOutcome, WalletPersist, WalletQueue,
    WalletQueueState,
};
pub use send_stall::{AttemptKind, GasAsk, GasShort, Resolved, ResolvedBy, Stall};
pub use tip_share::{TipLoss, TipOutcome, TipShare};
pub use trade::{Fee, Quote, RawQuote, Remeasure, Side, TradeRequest, TradeResult, TradeStatus};
pub use transfer::{
    AccountBalances, Balance, CoinNetworkInfo, Transfer, TransferStatus, WithdrawRequest,
};
pub use window::{TapDecoded, TapView, TradeTick};
