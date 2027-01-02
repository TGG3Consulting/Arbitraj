//! Файл: venues/xt/mod.rs
//! Что делает: адаптер биржи XT.com (спот, API v4) — реализация контракта gateway/contract.rs (решение 167).
//! Всё общение с XT — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «xt», feed.stale_after_ms; секреты xt.api_key, xt.api_secret.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации XT (https://doc.xt.com/, исходник — github.com/xt-com/xt4-api). Ссылки — в
//! шапке каждого файла и в README.md папки. Разбор перед подключением — docs/notes/xt-analysis-2026-11-05.md.

pub mod account;
pub mod all_balances;
pub mod backup;
pub mod backup_conn;
pub mod book;
pub mod book_version;
pub mod ctx;
pub mod deposit_addr;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod futures;
pub mod key_check;
pub mod local_book;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod price_band;
pub mod range;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod sell_limit;
pub mod sign;
pub mod snapshots;
pub mod subs;
pub mod symbols;
pub mod symbols_parse;
pub mod trade;
pub mod transfers;
pub mod wallet;
pub mod ws;
pub mod ws_book;
pub mod ws_conn;
pub mod ws_dial;
pub mod ws_diff;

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
use crate::venues::band_price::{Pair, is_ioc};
use crate::venues::band_sell::{self, Band};

use book::Books;
use ctx::Ctx;
use deposit_addr::DepositAddrs;
use subs::{Parts, Subs};
use symbols::Symbols;
use wallet::Networks;

/// Адаптер XT.com.
pub struct Xt {
    ctx: Ctx,
    /// Текущая подписка: задачи соединений и обновление справочника пар (subs.rs).
    subs: Subs,
    symbols: Symbols,
    books: Books,
    /// Справочник монет и сетей (wallet.rs).
    nets: Networks,
    /// Адреса депозита в памяти (deposit_addr.rs).
    addrs: DepositAddrs,
}

impl Xt {
    /// Создаёт адаптер. Ничего не подключает: соединения открываются по запросу ядра.
    pub fn new(ctx: Ctx) -> Self {
        Self {
            ctx,
            subs: Subs::default(),
            symbols: Symbols::default(),
            books: Books::default(),
            nets: Networks::default(),
            addrs: DepositAddrs::default(),
        }
    }

    /// Ответ «не применимо» для функций только DEX. Ошибок нет.
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("XT — биржа: {what} к ней не применимо"),
        ))
    }

    /// Решение 688: правила пары для подбора цены (venues/band_sell.rs) — те же check_rules, что у ордера. Зовётся только после
    /// отказа биржи по цене. Возвращает: None — пары или срока действия ордера нет. Ошибок нет.
    fn band_pair(&self, asset: &crate::core::types::Pair) -> Option<Pair> {
        let r = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash()).ok()?;
        let tif = self.ctx.text("venue.order_time_in_force").ok()?;
        let price = r.price.clone();
        Some(Pair {
            ioc: is_ioc(&tif),
            up: Box::new(move |v| Some(price.round(v, rust_decimal::RoundingStrategy::AwayFromZero))),
            step: r.qty.step().unwrap_or_default(),
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p, &tif).is_ok()),
        })
    }
}

#[async_trait]
impl Venue for Xt {
    /// Счёт зачисления депозита в документации XT не назван (GetDepositHistory, xt4-api: счета SPOT, LEVER, FINANCE,
    /// FUTURES_U, FUTURES_C). Основание — решение 370 (слово Тиграна 17.11: депозит на XT приходит на торговый счёт),
    /// не факт документации: подтверждается первой живой сделкой «→ XT».
    fn supports_settlement_credit(&self) -> bool {
        true
    }
    /// clientOrderId вывода и поиск записи по нему — POST/GET /v4/withdraw
    /// (https://doc.xt.com/docs/spot/Deposit&Withdrawal/Withdraw, …/WithdrawDetail); сохранение до POST — transfers.rs.
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }

    /// GET сверяет окончательный ордер по ID из заявки. Открытый ордер остаётся на сверке.
    async fn inspect_settlement_order(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        order_state::inspect(&self.ctx, req, p).await
    }
    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }
    /// Подготовленный символ проверяется по контракту спотового ордера. https://doc.xt.com/docs/spot/
    fn matches_settlement_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        p.symbol
            .as_deref()
            .is_some_and(|s| s == format!("{asset}_{quote}").to_lowercase())
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар XT (symbols.rs, range.rs: tickSize или 10^−pricePrecision / quantityPrecision; цена
    /// и количество — «min + целое число шагов», поэтому учитывается и минимум). Настройки не читает. None — пары нет.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        let grid = |g: &range::Range| -> Option<Vec<rust_decimal::Decimal>> {
            let step = g.step()?;
            Some(match (g.tick, g.min) {
                (Some(_), Some(min)) => vec![step, min],
                _ => vec![step],
            })
        };
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &grid(&r.price)?, &grid(&r.qty)?)
    }

    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    /// Решение 770: потока аккаунта у адаптера нет — изменений баланса он не присылает.
    fn silent_balance(&self) -> bool {
        true
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Ok(key_check::check(&self.ctx).await)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets).await
    }

    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks_of(&self.ctx, &self.nets, ticker).await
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
        };
        self.subs.subscribe(&parts, assets, out).await
    }

    async fn quote(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.books
            .quote(&self.ctx, &self.symbols, asset, side, qty)
            .await
    }

    /// Решение 217: снимок стакана монеты на момент решения (book.rs freeze — копия стакана из памяти, без запросов).
    /// Ошибки: как у котировки до прохода по уровням (стакана нет, устарел, комиссия, настройка).
    async fn quote_snapshot(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let f = self.books.freeze(&self.ctx, &self.symbols, asset, side)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_version.rs snapshot (GET
    /// /v4/public/depth), комиссия — тот же план, что у стакана потока (book.rs frozen: takerFeeRate пары). Справочник
    /// пар — свежий, как у ордера (trade: symbols.rs ensure_fresh).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        let book = book_version::snapshot(&self.ctx, &self.symbols, asset).await?;
        let f = book::frozen(&self.ctx, &self.symbols, asset, side, book)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 751: глубже обычного стакана — ступени book_version::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, book_version::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /v4/public/depth в общем темпе снимков (snapshots.rs turn); комиссия —
    /// тот же план (book.rs frozen); в память адаптера и ядру не кладётся.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        snapshots::turn(&self.ctx).await;
        let sent = chrono::Utc::now();
        let book = book_version::snapshot_rows(&self.ctx, &self.symbols, asset, rows.into()).await?;
        let f = book::frozen(&self.ctx, &self.symbols, asset, side, book)?;
        Ok(deep_book::snapshot(f, sent, rows, rows))
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — последняя сделка × (1 − sellPriceLimitCoefficient) (sell_limit.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /v4/order",
            low: errors::low,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { sell_limit::read(&self.ctx, &self.symbols, &a).await };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /v4/order, type MARKET).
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

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера у XT нет.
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

    /// Запись вывода по ID заявки — в виде заявки: сеть и тикер заявки, сырые значения — в журнал
    /// (venues/record_view.rs, аудит круга Base 29.11.2026).
    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        let found = self.withdrawal_status(&created.venue_ref).await?;
        let (sent, note) = crate::venues::record_view::withdrawal_as_request(created, found);
        if let Some(n) = note {
            self.ctx
                .log(crate::storage::journal::Level::Info, "venue.transfer", n)
                .await;
        }
        Ok(sent)
    }

    /// Решение 231: итог ордера с неизвестным исходом — resolve.rs.
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        resolve::trade(&self.ctx, req, p).await
    }

    /// Решение 770: что биржа отвечает об ордере с этим своим ID — order_state.rs own.
    async fn own_order(&self, p: &crate::gateway::pending::PendingRef) -> GatewayResult<crate::gateway::order_proof::OwnOrder> {
        order_state::own(&self.ctx, p).await
    }

    /// Решение 231: создан ли вывод с неизвестным исходом — resolve.rs.
    async fn resolve_withdraw(
        &self,
        req: WithdrawRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<Transfer>> {
        resolve::withdraw(&self.ctx, req, p).await
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        deposit_addr::deposit_address(&self.ctx, &self.addrs, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, asset, tx_hash).await
    }

    /// Решение 175 / 226: делистинги — «неизвестно»: в GET /v4/public/symbol поля nextState / nextStateTime в документации без описания (в примере null) и пусты у всех 1110 пар в живом ответе 08.11.2026; state DELISTED — пара уже снята (решение 226: не используется, вопрос Тиграну).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        Ok(crate::core::types::Delistings::unknown(
            "в GET /v4/public/symbol поля nextState / nextStateTime в документации без описания (в примере null) и пусты у всех 1110 пар в живом ответе 08.11.2026; state DELISTED — пара уже снята (решение 226: не используется, вопрос Тиграну)",
        ))
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx).await
    }

    /// Решение 113: у XT есть баланс одной монеты (GET /v4/balance).
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        account::balance(&self.ctx, asset).await
    }

    /// Решение 144: «Спот», «Фьючерсы USDT-M», «Фьючерсы Coin-M», «Маржа» (all_balances.rs), только чтение.
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        Ok(all_balances::all(&self.ctx).await)
    }

    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        _amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        wallet::withdraw_cost(&self.ctx, &self.nets, asset, network).await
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
    /// - scheduled = false: «rate: 1000ms» (depth@, limitDepth.md) и «rate: 100ms» (depth_update@, increDepth.md) — что
    ///   кадр идёт и без изменений книги, документация не говорит (https://doc.xt.com/docs/spot/WebSocket%20Public/LimitedDepth);
    /// - per_pair = true: отписка одной темы — {"method":"unsubscribe"} (Request message format,
    ///   https://doc.xt.com/docs/spot/WebSocket%20Public/RequestMessageFormat), см. ws_conn.rs;
    /// - confirm = true (решение 213): depth_update — по номеру (lastUpdateId REST ↔ номер локального стакана,
    ///   «Orderbook manage»), depth — по содержимому (связи updateId снимка с REST нет) — book_version.rs.
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: версия стакана пары по REST GET /v4/public/depth — номер или отпечатки (book_version.rs).
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        book_version::book_version(&self.ctx, &self.symbols, &self.books, on).await
    }

    /// Решение 213: тихая пара подтверждена — стакан свежий в котировке до until_ms (book.rs, confirm).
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

#[cfg(test)]
impl Xt {
    /// Адаптер с готовой ставкой и справочником пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, _symbol: &str, pairs: &serde_json::Value) -> Self {
        let x = Self::new(ctx);
        x.symbols.load(symbols_parse::parse_list(pairs, "USDT").unwrap().map.unwrap(), chrono::Utc::now());
        x
    }
}
