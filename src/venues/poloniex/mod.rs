//! Файл: venues/poloniex/mod.rs
//! Что делает: адаптер биржи Poloniex (спот, Spot API) — реализация контракта gateway/contract.rs (решение 169).
//! Всё общение с Poloniex — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «poloniex», feed.stale_after_ms; секреты poloniex.api_key, poloniex.api_secret.
//! Решение 686: через venues/cut_sell.rs — stuck.unsent_retries_max (вся система).
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации Poloniex Spot API (https://api-docs.poloniex.com/spot/) и официальному SDK
//! github.com/poloniex/polo-sdk-python. Счёт один — спот («SPOT is the default and only supported one»): депозит и
//! вывод — с него, переводов между счетами нет. Ссылки и что не описано — README.md этой папки.

pub mod account;
pub mod account_update;
pub mod activity;
pub mod all_balances;
pub mod body;
pub mod book;
pub mod book_print;
pub mod ctx;
pub mod deposit_addr;
pub mod deposit_addr_new;
pub mod deposit_net;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod fast_book;
pub mod fees;
pub mod fills;
pub mod local_book;
pub mod lv2;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod order_rules;
pub mod order_state;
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
pub mod user_stream;
pub mod wallet;
mod withdraw_alias;
pub mod withdraw_recover;
pub mod ws;
pub mod ws_book;
pub mod ws_book_sync;
pub mod ws_conn;

use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    AccountBalances, Asset, Balance, CoinNetworkInfo, Cost, Quote, SendChannelInfo, Side,
    TradeRequest, TradeResult, Transfer, VenueId, WithdrawRequest,
};
use crate::gateway::contract::{
    ConnectionCheck, DexFamily, LocalSellOrder, LocalSellRules, Venue, VenueKind,
};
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

/// Адаптер Poloniex.
pub struct Poloniex {
    ctx: Ctx,
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    nets: Networks,
    addrs: DepositAddrs,
}

impl Poloniex {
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
            format!("Poloniex — биржа: {what} к ней не применимо"),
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
impl Venue for Poloniex {
    /// Счёт у Poloniex один — спот: «account type. Currently only SPOT is supported» (GET /accounts,
    /// https://api-docs.poloniex.com/spot/api/private/account) — депозит зачисляется на торговый счёт.
    fn supports_settlement_credit(&self) -> bool {
        true
    }
    /// withdrawOrderId — уникальный ключ вывода, повтор идемпотентен; история выводов возвращает его
    /// (https://api-docs.poloniex.com/spot/api/private/wallet). Закрытый вывод (withdrawalEnable = false) ядро видит в
    /// справочнике сетей (networks_parse.rs) и в круг не пускает.
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }
    /// Решение 231: вывод с неизвестным итогом — по своему withdrawOrderId в истории (withdraw_recover.rs). Принимает:
    /// исходный запрос, «чем найти». Возвращает: Some(перевод) или None — не подтверждён. Ошибки: разбор записи.
    async fn resolve_withdraw(&self, req: WithdrawRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<Transfer>> {
        withdraw_recover::settlement(&self.ctx, &self.nets, req, p).await
    }

    /// GET сверяет окончательный ордер по ID из заявки. Открытый ордер остаётся на сверке.
    async fn inspect_settlement_order(&self, req: TradeRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        order_state::inspect(&self.ctx, req, p).await
    }
    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }
    /// Подготовленный символ проверяется по контракту спотового ордера. https://api-docs.poloniex.com/spot/api/private/order
    fn matches_settlement_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        p.symbol
            .as_deref()
            .is_some_and(|s| s == format!("{asset}_{quote}"))
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар этой биржи (symbols.rs: tick_size, step_size — по официальной документации, ссылка в
    /// шапке symbols.rs). Настройки не читает. None — пары asset-quote нет в справочнике.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &[r.tick_size], &[r.step_size])
    }

    fn id(&self) -> VenueId {
        self.ctx.venue()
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

    /// Решение 113: у Poloniex есть запрос одной монеты (GET /v2/currencies/{currency}).
    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks_of(&self.ctx, ticker).await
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

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot (GET
    /// /markets/{symbol}/orderBook), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        let book = book_print::snapshot(&self.ctx, &symbol, asset).await?;
        let f = book::frozen(&self.ctx, &self.fees, &symbol, asset, side, book)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 513 (как у Gate и MEXC): локальная предпосылка REST-стакана — ставка комиссии пары в памяти (без неё
    /// book::frozen откажет уже после HTTP). Нет — StaleData без запроса. Только память. Ошибки: StaleData, справочник.
    fn rest_book_prerequisite(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        self.fees.get(&self.ctx, &symbol)?;
        Ok(())
    }

    fn local_sell_rules(&self, order: &dyn Fn() -> Option<LocalSellOrder>) -> LocalSellRules {
        // Решение 770: правила — своей пары; валюты нет в наборе ядра — «не знаю».
        let Some(order) = order().filter(|o| self.symbols.quote.sure(ctx::ID, o.asset.cash()).is_ok()) else {
            return LocalSellRules::Unknown;
        };
        order_rules::local_sell(
            &self.ctx,
            &self.symbols,
            &order.asset,
            order.qty,
            order.worst.get(),
            order.best_bid.get(),
        )
    }

    /// Решение 619: исход своего ордера с потерянным ответом — resolve.rs trade.
    async fn resolve_trade(&self, req: TradeRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        resolve::trade(&self.ctx, req, p).await
    }

    /// Решение 751: глубже обычного стакана — ступени book_print::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, book_print::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /markets/{symbol}/orderBook; комиссия — тот же план (book.rs
    /// frozen); в память адаптера и ядру не кладётся.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        let sent = chrono::Utc::now();
        let book = book_print::snapshot_rows(&self.ctx, &symbol, asset, rows.into()).await?;
        let f = book::frozen(&self.ctx, &self.fees, &symbol, asset, side, book)?;
        Ok(deep_book::snapshot(f, sent, rows, rows))
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — lowestAsk справочника, запроса нет.
        let spent = AtomicU64::new(0);
        let band = || Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /orders",
            low: errors::low,
            spent: &spent,
        };
        let limit = |a: crate::core::types::Pair| async move { self.price_band(&a).await };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        // Решение 686: отказ «уменьшите объём» у продажи — половина (venues/cut_sell.rs); остальное — прежний trade::trade.
        let cut = crate::venues::cut_sell::Cut {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /orders",
            asks: errors::cut_size,
            spent: &spent,
        };
        // Решение 770: шаг — пары этой продажи.
        let cash = req.cash.clone();
        crate::venues::cut_sell::trade(
            cut,
            req,
            |t| self.symbols.rules(&self.ctx, t, &cash).ok().map(|r| r.step_size),
            |r| band_sell::trade(band(), r, |a| self.band_pair(a), limit, bids, order),
        )
        .await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /orders, type MARKET).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        market_sell::sell(&self.ctx, &self.symbols, req).await
    }

    /// Решение 770: метка времени действует 1 минуту (там же есть «1 секунда», берём больше); отменённые в истории ордеров — 7 дней:
    /// https://api-docs.poloniex.com/spot/api/ , https://api-docs.poloniex.com/spot/api/private/order-history
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        Some(crate::gateway::order_proof::OrderProof::new(60, 60, 7 * 24))
    }

    /// Решение 770: есть ли ордер с этим своим ID — order_state.rs find.
    async fn find_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        sent: chrono::DateTime<chrono::Utc>,
    ) -> GatewayResult<crate::gateway::order_proof::OrderFound> {
        order_state::find(&self.ctx, p, sent).await
    }

    /// Решение 770: ордер обмена до отправки — trade.rs prepare.
    async fn prepare_order(&self, req: TradeRequest) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        trade::prepare(&self.ctx, &self.symbols, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера у Poloniex нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::ready(&self.ctx, &self.symbols, req)
            .await
            .map(|_| ())
    }

    /// Решение 392 (t180): ценовой коридор — постоянные границы highestBid / lowestAsk справочника пар
    /// (symbols.rs SymbolRules::price_band; запроса к бирже нет). None — границ нет.
    async fn price_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::price_band::PriceBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        let r = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?;
        let note = format!(
            "Poloniex {}: highestBid / lowestAsk справочника пар",
            r.symbol
        );
        Ok(r.price_band().map(|rule| rule.at(None, note)))
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, req).await
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, venue_ref, false).await
    }

    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        let mut sent = transfers::withdrawal_status(&self.ctx, &created.venue_ref, created.tx_hash.is_some()).await?;
        withdraw_alias::normalize(&self.ctx, &self.nets, created, &mut sent).await;
        // Аудит круга Base 29.11.2026: сеть записи "" (transfers.rs) — сетью заявки, тикер — заявки (venues/record_view.rs).
        let (sent, note) = crate::venues::record_view::withdrawal_as_request(created, sent);
        if let Some(n) = note {
            self.ctx
                .log(crate::storage::journal::Level::Info, "venue.transfer", n)
                .await;
        }
        Ok(sent)
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        self.addrs.get(&self.ctx, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, asset, tx_hash).await
    }

    async fn recent_deposits(
        &self,
        asset: &Asset,
        search: &crate::gateway::contract::DepositSearch,
    ) -> GatewayResult<Vec<Transfer>> {
        deposits::recent(&self.ctx, asset, search).await
    }

    /// Решение 144: все счета Poloniex для панели «Балансы» — all_balances.rs (только чтение).
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx).await
    }

    /// Решение 175: делистинги — «неизвестно»: в GET /markets нет времени делистинга (delisted у монеты в справочнике валют — уже снята).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        Ok(crate::core::types::Delistings::unknown(
            "в GET /markets нет времени делистинга (delisted у монеты в справочнике валют — уже снята)",
        ))
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx).await
    }

    /// Решение 113: баланса одной монеты отдельным запросом у Poloniex нет — все балансы спота и фильтр.
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        Ok(account::balances(&self.ctx)
            .await?
            .into_iter()
            .find(|b| b.asset.eq_ignore_ascii_case(asset)))
    }

    /// Решение 102: счёт у Poloniex один — спот («SPOT is the default and only supported one»): депозит уже там,
    /// переводить нечего.
    async fn deposit_to_trading(
        &self,
        _asset: &Asset,
        _amount: Decimal,
    ) -> GatewayResult<Option<String>> {
        Ok(None)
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
    /// - scheduled = false: «Order book is updated every 100ms» (Market Data → Book) — шлёт ли канал снимок без
    ///   изменений, не сказано; при confirm = true поле не влияет;
    /// - per_pair = true: Spot → WebSocket, «Unsubscribe» — {"event": "unsubscribe", "channel", "symbols"} одной пары
    ///   (ws_conn.rs);
    /// - confirm = true (решение 213, по содержимому): у кадра book id — «id of the record (SeqId)», в ответе GET
    ///   /markets/{symbol}/orderBook номера нет — сравниваются первые venue.depth_levels уровней ответа и стакана в
    ///   памяти (book_print.rs, core/feed_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: отпечатки стакана пары для подтверждения тихой пары по содержимому (book_print.rs). Символ — из
    /// справочника пар (symbols.rs). Ошибки: пары нет в справочнике, как у book_print::book_version.
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &on.ticker, on.cash())?.symbol;
        book_print::book_version(&self.ctx, &self.books, &symbol, on).await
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

    /// Решение 202: переподписать одну пару в её соединении (unsubscribe + subscribe канала book, ws_conn.rs).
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

#[cfg(test)]
impl Poloniex {
    /// Адаптер с готовой ставкой и справочником пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, symbol: &str, pairs: &serde_json::Value) -> Self {
        let x = Self::new(ctx);
        x.symbols.load(symbols_parse::parse_list(pairs, "USDT").unwrap().0, chrono::Utc::now());
        x.fees.known(symbol);
        x
    }
}
