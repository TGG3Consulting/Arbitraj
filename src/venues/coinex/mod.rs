//! Файл: venues/coinex/mod.rs
//! Что делает: адаптер биржи CoinEx (спот, API v2) — реализация контракта gateway/contract.rs (решение 170).
//! Всё общение с CoinEx — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «coinex», feed.stale_after_ms; секреты coinex.api_key, coinex.api_secret.
//! Решение 686: через venues/cut_sell.rs — stuck.unsent_retries_max (вся система).
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации CoinEx API v2 (https://docs.coinex.com/api/v2/; v1 выключен 25.09.2024 — changelog).
//! Счёт один — спот: депозит и вывод со спота (funding-счёта нет), внутренних переводов нет. Адрес контракта BSC — из
//! /assets/info (contracts.rs, отдельное имя цепи venue.bsc_contract_chain). Поток аккаунта, окна и удержание вывода
//! не подключены — почему, README.md этой папки. Ссылки и что не описано — там же.

pub mod account;
pub mod all_balances;
pub mod book;
pub mod book_print;
pub mod contracts;
pub mod ctx;
pub mod deals;
pub mod delist;
pub mod deposit_addr;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod fees;
pub mod inflate;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod order_fee;
pub mod order_result;
pub mod order_rules;
pub mod order_state;
pub mod own_chains;
pub mod pairs;
pub mod pairs_watch;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod sign;
pub mod subs;
pub mod symbols;
pub mod symbols_parse;
pub mod trade;
pub mod transfers;
pub mod wallet;
pub mod ws;
pub mod ws_conn;
pub mod ws_msg;

use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    AccountBalances, Asset, Balance, CoinNetworkInfo, Cost, Quote, SendChannelInfo, Side,
    TradeRequest, TradeResult, Transfer, VenueId, WithdrawRequest,
};
use crate::gateway::contract::{ConnectionCheck, DexFamily, Venue, VenueKind};
use crate::gateway::deep_book::{self, Deeper};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::frozen::QuoteSnapshot;
use crate::venues::band_price::{Pair, is_ioc, tick_up};
use crate::venues::band_sell::{self, Band};

use book::Books;
use ctx::Ctx;
use deposit_addr::DepositAddrs;
use fees::Fees;
use subs::{Parts, Subs};
use symbols::Symbols;
use wallet::Networks;

/// Адаптер CoinEx.
pub struct CoinEx {
    ctx: Ctx,
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    nets: Networks,
    addrs: DepositAddrs,
}

impl CoinEx {
    /// Создаёт адаптер. Ничего не подключает: соединения открываются по запросу ядра.
    pub fn new(ctx: Ctx) -> Self {
        Self {
            ctx,
            subs: Subs::default(),
            symbols: Symbols::default(),
            books: Books::default(),
            fees: Fees::default(),
            nets: Networks::default(),
            addrs: DepositAddrs::default(),
        }
    }

    /// Ответ «не применимо» для функций контракта только для DEX.
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("CoinEx — биржа: {what} к ней не применимо"),
        ))
    }

    /// Решение 688: правила пары для подбора цены (venues/band_sell.rs) — те же check_rules, что у ордера. Зовётся только после
    /// отказа биржи по цене. Возвращает: None — пары или срока действия ордера нет. Ошибок нет.
    fn band_pair(&self, asset: &Asset) -> Option<Pair> {
        let r = self.symbols.get(&self.ctx, &asset.ticker).ok()?;
        let tif = self.ctx.text("venue.order_time_in_force").ok()?;
        Some(Pair {
            ioc: is_ioc(&tif),
            up: tick_up(r.tick_size),
            step: r.step_size,
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p, &tif).is_ok()),
        })
    }
}

#[async_trait]
impl Venue for CoinEx {
    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    /// Решение 521: коридор продажи CoinEx не читается — в Get Market Status полей нет, есть коды 3606 «latest price», 3615 / 3618 «index
    /// price» без процентов. Явно: NotApplicable (ядро продаёт кнопкой как раньше,
    /// отказ биржи разбирает существующий код). Источник: https://docs.coinex.com/api/v2/error,
    /// https://docs.coinex.com/api/v2/spot/market/http/list-market.
    async fn sell_band(&self, asset: &crate::core::types::Pair) -> GatewayResult<Option<crate::gateway::sell_band::SellBand>> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        let _ = asset;
        Err(crate::gateway::errors::GatewayError::new(
            crate::gateway::errors::ErrorCode::NotApplicable,
            Some(self.id()),
            "CoinEx: полей ценового коридора в API нет (только коды 3606 / 3615 / 3618)",
        ))
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    /// Решение 770: потока аккаунта у адаптера нет — изменений баланса он не присылает.
    fn silent_balance(&self) -> bool {
        true
    }

    /// Проба ставки комиссии — на любой паре справочника (справочник не получен — без пробы).
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        let _ = self.symbols.ensure_fresh(&self.ctx).await;
        let market = self.symbols.all().values().map(|r| r.symbol.clone()).min();
        Ok(account::check(&self.ctx, market).await)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets).await
    }

    /// Решение 175: делистинги — delisted_at пар справочника (delist.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx).await
    }

    /// Решение 113: у CoinEx есть запрос одной монеты (deposit-withdraw-config?ccy=, assets/info?ccy=).
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks_of(&self.ctx, ticker).await
    }

    async fn subscribe_market(&self, assets: Vec<crate::core::types::Pair>, _loaded: Vec<String>, out: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        crate::gateway::pair_cash::only_base_all(ctx::ID, &assets)?;
        let assets: Vec<Asset> = assets.iter().map(|p| p.asset().clone()).collect();
        let parts = Parts {
            ctx: self.ctx.clone(),
            symbols: self.symbols.clone(),
            books: self.books.clone(),
            fees: self.fees.clone(),
        };
        self.subs.subscribe(&parts, assets, out).await
    }

    async fn quote(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        let symbol = self.symbols.get(&self.ctx, &asset.ticker)?.symbol;
        self.books
            .quote(&self.ctx, &self.fees, &symbol, asset, side, qty)
            .await
    }

    /// Решение 217: снимок стакана монеты на момент решения (book.rs freeze — копия стакана из памяти, без запросов).
    /// Ошибки: как у котировки до прохода по уровням (стакана нет, устарел, комиссия, настройка).
    async fn quote_snapshot(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        let symbol = self.symbols.get(&self.ctx, &asset.ticker)?.symbol;
        let f = self
            .books
            .freeze(&self.ctx, &self.fees, &symbol, asset, side)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot
    /// (GET /v2/spot/depth), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        let symbol = self.symbols.get(&self.ctx, &asset.ticker)?.symbol;
        let book = book_print::snapshot(&self.ctx, &symbol, asset).await?;
        let f = book::frozen(&self.ctx, &self.fees, &symbol, asset, side, book)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 751: глубже обычного стакана взять нечем (обычный запрос — уже предел, book_print.rs); снимок REST короче запрошенного
    /// — стакан весь. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        deep_book::deeper(seen, rest, self.ctx.int("venue.depth_levels").ok(), &[])
    }

    /// Решение 513 (как у Gate и MEXC): локальная предпосылка REST-стакана — ставка комиссии пары в памяти (без неё
    /// book::frozen откажет уже после HTTP). Нет — StaleData без запроса. Только память. Ошибки: StaleData, справочник.
    fn rest_book_prerequisite(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        let symbol = self.symbols.get(&self.ctx, &asset.ticker)?.symbol;
        self.fees.get(&self.ctx, &symbol)?;
        Ok(())
    }

    /// Решение 619: создан ли вывод с потерянным ответом — resolve.rs withdraw.
    async fn resolve_withdraw(&self, req: WithdrawRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<Transfer>> {
        resolve::withdraw(&self.ctx, req, p).await
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::gateway::pair_cash::only_base(ctx::ID, &req.cash)?;
        self.symbols.ensure_fresh(&self.ctx).await?;
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предела в API нет — цена по стакану.
        let spent = AtomicU64::new(0);
        let band = || Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /v2/spot/order",
            low: crate::venues::band_low::any_price,
            spent: &spent,
        };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        // Решение 686: отказ «уменьшите объём» у продажи — половина (venues/cut_sell.rs); остальное — прежний trade::trade.
        let cut = crate::venues::cut_sell::Cut {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /v2/spot/order",
            asks: errors::cut_size,
            spent: &spent,
        };
        crate::venues::cut_sell::trade(
            cut,
            req,
            |t| self.symbols.get(&self.ctx, t).ok().map(|r| r.step_size),
            |r| band_sell::trade(band(), r, |a| self.band_pair(a), band_sell::no_limit, bids, order),
        )
        .await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /v2/spot/order, type market).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::gateway::pair_cash::only_base(ctx::ID, &req.cash)?;
        self.symbols.ensure_fresh(&self.ctx).await?;
        market_sell::sell(&self.ctx, &self.symbols, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера у CoinEx нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        crate::gateway::pair_cash::only_base(ctx::ID, &req.cash)?;
        self.symbols.ensure_fresh(&self.ctx).await?;
        order_rules::ready(&self.ctx, &self.symbols, req)
            .await
            .map(|_| ())
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, req).await
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, venue_ref).await
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        self.addrs.get(&self.ctx, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, asset, tx_hash).await
    }

    /// Решение 144: все счета CoinEx для панели «Балансы» — all_balances.rs (только чтение).
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx).await
    }

    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        _amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        wallet::withdraw_cost(&self.ctx, asset, network).await
    }

    async fn recheck_coins(&self, _assets: Vec<Asset>) -> GatewayResult<()> {
        Err(self.not_applicable("проверка налогов токена и крючков пулов"))
    }

    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        Err(self.not_applicable("список видов пулов DEX"))
    }

    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        Err(self.not_applicable("список каналов отправки транзакций"))
    }

    async fn check_send_channel(&self, _id: &str) -> GatewayResult<ConnectionCheck> {
        Err(self.not_applicable("проверка канала отправки транзакций"))
    }

    /// Решение 202 (для всех бирж, Тигран 08.11): свежесть соединений и пар стаканов (ws_conn.rs, gateway/feed_reg.rs).
    /// - scheduled = false: WS Market Depth — «No push if there is no depth update»; «Full market depth push is delivered
    ///   every 1 minute» — без слов «и без изменений книги» (как «200ms» у Bitget); при confirm = true поле не влияет.
    ///   Каждый пуш (и полный раз в минуту с прежним updated_at) отмечается как кадр пары — тишина пары дольше минуты
    ///   видна сторожу;
    /// - per_pair = true: переподписка без обрыва соединения — depth.unsubscribe всех рынков + depth.subscribe всех
    ///   рынков соединения (ws_conn.rs: что делает повторный depth.subscribe, документация не говорит);
    /// - confirm = true (решение 213, по содержимому): номера у стакана CoinEx нет; updated_at — «Timestamp,
    ///   millisecond», checksum — «of the full depth data» — не «книга не менялась»; сравниваются первые
    ///   venue.depth_levels уровней GET /v2/spot/depth и стакана в памяти (book_print.rs, core/feed_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: отпечатки стакана пары для подтверждения тихой пары по содержимому (book_print.rs). Рынок — из
    /// справочника пар (symbols.rs). Ошибки: пары нет в справочнике, как у book_print::book_version.
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        crate::gateway::pair_cash::only_base(ctx::ID, on.cash())?;
        let market = self.symbols.get(&self.ctx, &on.ticker)?.symbol;
        book_print::book_version(&self.ctx, &self.books, &market, &on.ticker).await
    }

    /// Решение 213: тихая пара подтверждена — стакан свежий в котировке до until_ms (book.rs, confirm; действует, если
    /// задана venue.book_stale_ms).
    fn book_confirmed(&self, on: &crate::core::types::Pair, until_ms: i64) {
        if crate::gateway::pair_cash::only_base(ctx::ID, on.cash()).is_err() {
            return;
        }
        self.books.confirm(&on.ticker, until_ms);
    }

    /// Решение 367 (повторное ревью t163, Б1): снять подтверждение тихой пары (book.rs unconfirm).
    fn book_unconfirmed(&self, on: &crate::core::types::Pair) {
        if crate::gateway::pair_cash::only_base(ctx::ID, on.cash()).is_err() {
            return;
        }
        self.books.unconfirm(&on.ticker);
    }

    /// Решение 202: переподписать пару в её соединении (depth.unsubscribe всех + depth.subscribe всех рынков
    /// соединения, ws_conn.rs).
    async fn resubscribe_pair(&self, conn: &str, on: &crate::core::types::Pair) -> GatewayResult<()> {
        crate::gateway::pair_cash::only_base(ctx::ID, on.cash())?;
        use crate::gateway::feed_health::Cmd;
        self.books
            .feed
            .command(self.id(), conn, Cmd::Resub(on.clone()))
    }

    /// Решение 202: переподключить одно соединение с теми же парами (ws.rs подключается заново).
    async fn reconnect_conn(&self, conn: &str) -> GatewayResult<()> {
        use crate::gateway::feed_health::Cmd;
        self.books.feed.command(self.id(), conn, Cmd::Reconnect)
    }
}
