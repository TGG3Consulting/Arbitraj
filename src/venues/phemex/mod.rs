//! Файл: venues/phemex/mod.rs
//! Что делает: адаптер биржи Phemex (только спот) — реализация контракта gateway/contract.rs (решение 168).
//! Всё общение с Phemex — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «phemex», feed.stale_after_ms; секреты phemex.api_key, phemex.api_secret.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации Phemex (https://phemex-docs.github.io/, исходники — github.com/phemex-docs/
//! phemex-docs.github.io) и официальному примеру клиента github.com/phemex/phemex-python-api. Особенность Phemex —
//! масштабированные целые (…Ep, …Ev, …Er) со своим масштабом у каждой монеты: перевод только в num.rs, наружу — Decimal.
//! Справочник сетей — по одной монете за запрос (фоновый круг networks_crawl.rs). Ссылки и что не описано — README.md.

pub mod account;
pub mod all_balances;
pub mod book;
pub mod book_lane;
pub mod book_pick;
pub mod book_print;
pub mod ctx;
pub mod delist;
pub mod deposit_addr;
pub mod deposit_page;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod fees;
pub mod fund_lookup;
pub mod fund_move;
pub mod history;
pub mod history_page;
pub mod local_book;
pub mod market;
pub mod market_sell;
pub mod networks_crawl;
pub mod networks_parse;
pub mod num;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod rate_head;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod sell_limit;
pub mod sign;
pub mod subs;
pub mod symbols;
pub mod symbols_parse;
pub mod trade;
pub mod transfers;
pub mod user_stream;
pub mod user_stream_conn;
pub mod wallet;
pub mod wallet_update;
pub mod ws;
pub mod ws_conn;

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

/// Адаптер Phemex.
pub struct Phemex {
    ctx: Ctx,
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    nets: Networks,
    addrs: DepositAddrs,
}

impl Phemex {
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
            format!("Phemex — биржа: {what} к ней не применимо"),
        ))
    }

    /// Решение 688: правила пары для подбора цены (venues/band_sell.rs) — те же check_rules, что у ордера. Зовётся только после
    /// отказа биржи по цене. Возвращает: None — пары или срока действия ордера нет. Ошибок нет.
    fn band_pair(&self, asset: &crate::core::types::Pair) -> Option<Pair> {
        let r = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash()).ok()?;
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
impl Venue for Phemex {
    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    /// Решение 521: коридор ручных кнопок у Phemex не подключён — NotApplicable, ядро продаёт кнопкой как раньше. Сам предел известен:
    /// «the sell price cannot be lower than 90% of the latest transaction price» (https://phemex.com/announcements/
    /// upgrade-to-spot-trading-order-placement, 30.03.2022), доля пары — sellPriceLowerLimitPct в /public/products. Его читает
    /// решение 688 (sell_limit.rs), только после отказа 11055 TE_PRICE_TOO_SMALL.
    async fn sell_band(&self, asset: &crate::core::types::Pair) -> GatewayResult<Option<crate::gateway::sell_band::SellBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let _ = asset;
        Err(crate::gateway::errors::GatewayError::new(
            crate::gateway::errors::ErrorCode::NotApplicable,
            Some(self.id()),
            "Phemex: коридор продажи к ручным кнопкам не подключён (предел читается только после отказа 11055)",
        ))
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Ok(account::check(&self.ctx, &self.symbols).await)
    }

    /// Собранное фоновым кругом (по монете за запрос); первый вызов запускает круг — wallet.rs.
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.symbols, &self.nets).await
    }

    /// Решение 113: сети одной монеты — свежими запросами chainCfg и asset/info.
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks_of(&self.ctx, &self.nets, ticker).await
    }

    async fn subscribe_market(&self, assets: Vec<crate::core::types::Pair>, loaded: Vec<String>, out: mpsc::Sender<MarketEvent>) -> GatewayResult<()> {
        // Решение 770: валюты, пары к которым нужны ядру; пара в другой — отказ всей подписке, набор остаётся прежним.
        self.symbols.quote.take(ctx::ID, loaded, &assets)?;
        let parts = Parts {
            ctx: self.ctx.clone(),
            symbols: self.symbols.clone(),
            books: self.books.clone(),
            fees: self.fees.clone(),
        };
        self.subs.subscribe(&parts, assets, out).await
    }

    /// Каналов у Phemex на все пары не хватает: порядок мест — для следующей пересподписки (subs.rs, решение 770).
    fn reorder(&self, pairs: Vec<crate::core::types::Pair>) {
        self.subs.reorder(pairs);
    }

    async fn quote(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        self.books
            .quote(&self.ctx, &self.fees, &symbol, asset, side, qty)
            .await
    }

    /// Решение 217: снимок стакана монеты на момент решения (book.rs freeze — копия стакана из памяти, без запросов).
    /// Ошибки: как у котировки до прохода по уровням (стакана нет, устарел, комиссия, настройка).
    async fn quote_snapshot(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        let f = self
            .books
            .freeze(&self.ctx, &self.fees, &symbol, asset, side)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot (GET
    /// /md/orderbook), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let rules = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?;
        let book = book_print::snapshot(&self.ctx, &rules, asset).await?;
        let f = book::frozen(&self.ctx, &self.fees, &rules.symbol, asset, side, book)?;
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
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        self.fees.get(&self.ctx, &symbol)?;
        Ok(())
    }

    /// Решение 619: исход своего ордера с потерянным ответом — resolve.rs trade.
    async fn resolve_trade(&self, req: TradeRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        resolve::trade(&self.ctx, &self.symbols, req, p).await
    }

    /// Решение 619: создан ли вывод с потерянным ответом — resolve.rs withdraw.
    async fn resolve_withdraw(&self, req: WithdrawRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<Transfer>> {
        resolve::withdraw(&self.ctx, &self.symbols, req, p).await
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — последняя сделка × sellPriceLowerLimitPct (sell_limit.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "PUT /spot/orders/create",
            low: errors::low,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { sell_limit::read(&self.ctx, &self.symbols, &a).await };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (PUT /spot/orders/create, ordType Market).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        market_sell::sell(&self.ctx, &self.symbols, req).await
    }

    /// Решение 770: ордер обмена до отправки — trade.rs prepare.
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        trade::prepare(&self.ctx, &self.symbols, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера у Phemex нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::ready(&self.ctx, &self.symbols, req)
            .await
            .map(|_| ())
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, &self.symbols, req).await
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, &self.symbols, venue_ref).await
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        self.addrs.get(&self.ctx, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, &self.symbols, asset, tx_hash).await
    }

    /// Решение 144: все счета Phemex для панели «Балансы» — all_balances.rs (только чтение).
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx, &self.symbols).await
    }

    /// Решение 226: делистинги — timeline[3] («delist time») спот-пар GET /public/products-plus (delist.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx, &self.symbols, None).await
    }

    /// Решение 113: баланс одной монеты — GET /spot/wallets?currency=.
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        Ok(account::balances(&self.ctx, &self.symbols, Some(asset))
            .await?
            .into_iter()
            .find(|b| b.asset == asset))
    }

    /// Решение 102: депозит на CONTRACT — перевод на SPOT (venue.deposit_to_spot), fund_move.rs.
    async fn deposit_to_trading(&self, asset: &Asset, amount: Decimal) -> GatewayResult<Option<String>> {
        fund_move::to_spot(&self.ctx, &self.symbols, asset, amount).await
    }

    /// Решение 577: поиск своего внутреннего перевода в истории биржи (fund_lookup.rs).
    async fn transfer_lookup(&self, q: &crate::gateway::fund_lookup::TransferQuery) -> GatewayResult<crate::gateway::fund_lookup::Found> {
        fund_lookup::lookup(&self.ctx, q.clone()).await
    }

    /// Комиссия вывода — для этой суммы (asset/info с amount), wallet.rs.
    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        wallet::withdraw_cost(&self.ctx, asset, network, amount).await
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
    /// - scheduled = false: изменения — при изменении стакана, контрольный снимок — «published with 60-second interval
    ///   for client self-verification» (OrderBook message); слов «и без изменений» нет (как «every 1 minute» у CoinEx),
    ///   при confirm = true поле не влияет. Тишина пары дольше 60 с с запасом — признак потери (venue.book_stale_ms ×
    ///   venue.pair_dead_mult больше 60 000, docs/FIRST_RUN.md);
    /// - per_pair = true, как у CoinEx: отписки одной пары нет («orderbook.unsubscribe … unsubscribes all orderbook related
    ///   subscriptions»), поэтому «переподписать пару» = orderbook.unsubscribe + orderbook.subscribe всех пар соединения
    ///   (ws_conn.rs); соседи получают новый снимок и прогрев;
    /// - confirm = true (решение 213, по содержимому): связь sequence ответа GET /md/orderbook с sequence кадра в
    ///   документации не описана — сравниваются первые venue.depth_levels уровней ответа и стакана в памяти
    ///   (book_print.rs, core/feed_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: отпечатки стакана пары для подтверждения тихой пары по содержимому (book_print.rs). Символ и масштабы
    /// — из справочника пар (symbols.rs). Ошибки: пары нет в справочнике, как у book_print::book_version.
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        let rules = self.symbols.rules(&self.ctx, &on.ticker, on.cash())?;
        book_print::book_version(&self.ctx, &self.books, &rules, on).await
    }

    /// Решение 213: тихая пара подтверждена — стакан свежий в котировке до until_ms (book.rs, confirm; действует, если
    /// задана venue.book_stale_ms).
    fn book_confirmed(&self, on: &crate::core::types::Pair, until_ms: i64) {
        if self.symbols.quote.sure(ctx::ID, on.cash()).is_err() {
            return;
        }
        self.books.confirm(on, until_ms);
    }

    /// Решение 367 (повторное ревью t163, Б1): снять подтверждение тихой пары (book.rs unconfirm).
    fn book_unconfirmed(&self, on: &crate::core::types::Pair) {
        if self.symbols.quote.sure(ctx::ID, on.cash()).is_err() {
            return;
        }
        self.books.unconfirm(on);
    }

    /// Решение 202: переподписать пару — у Phemex отписка только всех пар соединения: orderbook.unsubscribe +
    /// orderbook.subscribe каждой пары соединения (ws_conn.rs).
    async fn resubscribe_pair(&self, conn: &str, on: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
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
