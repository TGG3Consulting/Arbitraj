//! Файл: venues/okx/mod.rs
//! Что делает: адаптер биржи OKX (спот, API v5) — реализация контракта gateway/contract.rs (решение 161).
//! Всё общение с OKX — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «okx», feed.stale_after_ms; секреты okx.api_key, okx.api_secret, okx.api_passphrase.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации OKX API v5 (https://www.okx.com/docs-v5/en/, журнал изменений
//! https://www.okx.com/docs-v5/log_en/, SDK github.com/okxapi/python-okx v0.4.4). Счета: торговля — на Trading (18),
//! депозит — на счёт адреса (Funding 6 или Trading 18), вывод — только с Funding; переводы — fund_move.rs. Домен REST и
//! WebSocket — настройки (основной / EEA / US — по сущности счёта, выбирает Тигран). Ссылки — README.md этой папки.

pub mod account;
pub mod all_balances;
pub mod backup;
pub mod book;
pub mod book_print;
pub mod ctx;
pub mod delist;
pub mod delist_ann;
pub mod deposit_addr;
pub mod deposit_event;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod failover;
pub mod fees;
pub mod fund_lookup;
pub mod fund_move;
pub mod local_book;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod order_result;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod price_band;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod sign;
pub mod subs;
pub mod sell_band;
pub mod symbols;
pub mod symbols_parse;
pub mod trade;
pub mod transfers;
pub mod withdraw_ready;
pub mod user_stream;
pub mod user_stream_conn;
pub mod wallet;
pub mod ws;
pub mod ws_conn;
pub mod ws_req;

use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    AccountBalances, Asset, Balance, CoinNetworkInfo, Cost, Quote, SendChannelInfo, Side,
    TradeRequest, TradeResult, Transfer, VenueId, WithdrawHold, WithdrawRequest,
};
use crate::gateway::contract::{AccountRole, ConnectionCheck, DexFamily, Venue, VenueKind};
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

/// Адаптер OKX.
pub struct Okx {
    ctx: Ctx,
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    nets: Networks,
    addrs: DepositAddrs,
}

impl Okx {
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
            format!("OKX — биржа: {what} к ней не применимо"),
        ))
    }

    /// Решение 688: правила пары для подбора цены (venues/band_sell.rs) — те же check_rules, что у ордера. Зовётся только после
    /// отказа биржи по цене. Возвращает: None — пары или срока действия ордера нет. Ошибок нет.
    fn band_pair(&self, asset: &crate::core::types::Pair) -> Option<Pair> {
        let r = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash()).ok()?;
        let tif = self.ctx.text("venue.order_type").ok()?;
        Some(Pair {
            ioc: is_ioc(&tif),
            up: tick_up(r.tick_size),
            step: r.step_size,
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p, &tif).is_ok()),
        })
    }
}

#[async_trait]
impl Venue for Okx {
    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    /// Решение 770: счёт ордера обмена. Расчётный счёт (settlement_account) OKX по-прежнему не называет. Ошибки: ключа нет, секреты закрыты.
    fn swap_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }

    /// Решение 521: коридор продажи по нажатию человека — sell_band.rs (sellLmt; рынок — лучший bid × 0.95).
    async fn sell_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::sell_band::SellBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        sell_band::read(&self.ctx, &self.symbols, asset).await
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Ok(account::check(&self.ctx).await)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets).await
    }

    /// Решение 113: у OKX справочник одной монеты — тот же Get currencies с ccy=.
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        Ok(wallet::one(&self.ctx, ticker).await?.list)
    }

    async fn subscribe_market(
        &self,
        assets: Vec<crate::core::types::Pair>,
        loaded: Vec<String>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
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

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot
    /// (GET /api/v5/market/books), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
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
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        self.fees.get(&self.ctx, &symbol)?;
        Ok(())
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — в тексте отказа, иначе sellLmt (price_band.rs, без кэша).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /api/v5/trade/order",
            low: errors::low,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { price_band::read(&self.ctx, &self.symbols, &a).await };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /api/v5/trade/order, ordType market).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        let symbol = self.symbols.rules(&self.ctx, &req.asset.ticker, &req.cash)?.symbol;
        // Решение 662: лучшие цены стакана из памяти (без запроса) — для рыночного предела биржи.
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let book = self.books.freeze(&self.ctx, &self.fees, &symbol, &on, req.side);
        let top = crate::venues::market_cap::top(book);
        market_sell::sell(&self.ctx, &self.symbols, req, top).await
    }

    /// Решение 770: метка расходится с часами биржи не больше чем на 30 с; отменённый без исполнения — 2 часа: https://www.okx.com/docs-v5/en/
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        Some(crate::gateway::order_proof::OrderProof::new(30, 30, 2))
    }

    /// Решение 770: есть ли ордер с этим своим ID — order_state.rs find.
    async fn find_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        _sent: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<crate::gateway::order_proof::OrderFound> {
        order_state::find(&self.ctx, p).await
    }

    /// Решение 770: ордер обмена до отправки — trade.rs prepare.
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        trade::prepare(&self.ctx, &self.symbols, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера для спота у OKX нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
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

    /// Решение 231 (решение 264 для OKX): итог ордера с неизвестным исходом — resolve.rs (по ordId или clOrdId).
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        self.symbols.ensure_fresh(&self.ctx).await?;
        resolve::trade(&self.ctx, &self.symbols, req, p).await
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        deposit_addr::for_deposit(&self.addrs, &self.ctx, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, asset, tx_hash).await
    }

    /// Решение 150: депозиты в состоянии 1 «deposit credited» — торговать можно, вывести нельзя (deposits.rs).
    async fn withdraw_hold(&self, _quote: &str) -> GatewayResult<WithdrawHold> {
        deposits::withdraw_hold(&self.ctx).await
    }

    /// Решение 528: готовность вывода — funding availBal + maxWd (только чтение), withdraw_ready.rs.
    async fn withdraw_ready(
        &self,
        asset: &crate::core::types::Asset,
        amount: Decimal,
        wait: std::time::Duration,
    ) -> GatewayResult<crate::core::types::WithdrawReady> {
        withdraw_ready::wait(&self.ctx, asset, amount, wait).await
    }

    /// Решение 144: все счета OKX для панели «Балансы» — all_balances.rs (только чтение).
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx).await
    }

    /// Решение 226: делистинги — expTime спот-инструментов + анонсы делистинга спота (delist.rs, delist_ann.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx, None).await
    }

    /// Решение 113: баланс одной монеты — GET /api/v5/account/balance?ccy=.
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        Ok(account::balances(&self.ctx, Some(asset))
            .await?
            .into_iter()
            .find(|b| b.asset == asset))
    }

    /// Решение 102: депозит на Funding — перевод на Trading (venue.deposit_to_spot), fund_move.rs.
    /// Решение 174: роль счёта панели «Балансы» для кнопки «Продать» — названия те же, что в all_balances.rs: «Торговый (Trading)» (18) и «Фонд (Funding)» (6); deposit_to_trading — 6 → 18 (fund_move.rs), только если адрес депозита BSC зачисляет на Funding.
    fn account_role(&self, account: &str) -> AccountRole {
        match account {
            "Торговый (Trading)" => AccountRole::Trading,
            "Фонд (Funding)" => AccountRole::ToTrading,
            _ => AccountRole::Other,
        }
    }

    /// Решение 174: перевод со счёта ToTrading на торговый без условий deposit_to_trading (fund_move.rs).
    async fn move_to_trading(&self, asset: &Asset, amount: Decimal) -> GatewayResult<String> {
        fund_move::move_funds(
            &self.ctx,
            &asset.ticker,
            amount,
            deposit_addr::FUNDING,
            deposit_addr::TRADING,
        )
        .await
    }

    async fn deposit_to_trading(
        &self,
        asset: &Asset,
        amount: Decimal,
    ) -> GatewayResult<Option<String>> {
        fund_move::to_trade(&self.ctx, &self.addrs, asset, amount).await
    }

    /// Решение 577 (Б1): вывод по своему clientId — «Get withdrawal history» GET /api/v5/asset/withdrawal-history
    /// (clientId), https://www.okx.com/docs-v5/en/ (transfers.rs find). None — не найден.
    async fn resolve_withdraw(
        &self,
        req: crate::core::types::WithdrawRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<crate::core::types::Transfer>> {
        let Some(id) = p.client_id.as_deref() else {
            return Ok(None);
        };
        Ok(transfers::find(&self.ctx, id)
            .await
            .map(|wd| crate::gateway::pending::created(self.ctx.venue(), req, wd)))
    }

    /// Решение 577: поиск своего перевода по clientId — «Get funds transfer state» (fund_lookup.rs).
    async fn transfer_lookup(
        &self,
        q: &crate::gateway::fund_lookup::TransferQuery,
    ) -> GatewayResult<crate::gateway::fund_lookup::Found> {
        fund_lookup::lookup(&self.ctx, q.clone()).await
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
    /// - scheduled = false: «Snapshot data will be pushed every 100 ms when there are changes» (books5), без изменений —
    ///   повтор «Around 60 seconds» («Order book channel»; «Around» — не расписание); при confirm = true поле не влияет;
    /// - per_pair = true: «Overview → WebSocket → Unsubscribe» — отписка канала пары ({"op":"unsubscribe"}), ws_conn.rs;
    /// - confirm = true (решение 213, по содержимому): связь seqId кадра books5 / books с seqId ответа GET
    ///   /api/v5/market/books в документации не описана (описана только у books-rpi и SBE) — сравниваются первые
    ///   venue.depth_levels уровней ответа и стакана в памяти (book_print.rs, core/feed_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: отпечатки стакана пары для подтверждения тихой пары по содержимому (book_print.rs). instId — из
    /// справочника пар (symbols.rs). Ошибки: пары нет в справочнике, как у book_print::book_version.
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        let inst = self.symbols.rules(&self.ctx, &on.ticker, on.cash())?.symbol;
        book_print::book_version(&self.ctx, &self.books, &inst, on).await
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

    /// Решение 202: переподписать одну пару в её соединении (unsubscribe + subscribe, ws_conn.rs).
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
