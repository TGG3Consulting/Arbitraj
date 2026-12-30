//! Файл: venues/htx/mod.rs
//! Что делает: адаптер биржи HTX (бывший Huobi; спот, API v1/v2) — реализация контракта gateway/contract.rs (решение
//! 171). Всё общение с HTX — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «htx», feed.stale_after_ms; секреты htx.api_key, htx.api_secret.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации HTX Spot API (https://huobiapi.github.io/docs/spot/v1/en/) и официальному SDK
//! github.com/HuobiRDCenter/huobi_Golang. Только спот: фьючерсов, маржи и переводов между счетами в адаптере нет
//! (депозит зачисляется на спот — отдельного фонда у спот-API нет). Адреса контракта BEP20 в документации нет: без
//! venue.contract_field монеты HTX не сопоставляются (сделок нет). Ссылки и что не описано — README.md этой папки.

pub mod account;
pub mod account_update;
pub mod accounts;
pub mod all_balances;
pub mod book;
pub mod book_fast;
pub mod book_mode;
pub mod book_print;
pub mod book_rule;
pub mod ctx;
pub mod delist;
pub mod deposit_addr;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod fast_book;
pub mod fast_conn;
pub mod fast_log;
pub mod fast_pair;
pub mod fast_reqs;
pub mod fast_resync;
pub mod fast_ws;
pub mod fees;
pub mod market;
pub mod market_sell;
pub mod mbp;
pub mod networks_parse;
pub mod num;
pub mod order_fee;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod records;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod sign;
pub mod snap_out;
pub mod subs;
pub mod sell_band;
pub mod symbols;
pub mod symbols_parse;
pub mod trade;
pub mod transfers;
pub mod user_stream;
pub mod user_stream_conn;
pub mod wallet;
mod withdraw_address;
mod withdraw_record;
pub mod ws;
pub mod ws_conn;

use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    AccountBalances, Asset, Balance, CoinNetworkInfo, Cost, Quote, SendChannelInfo, Side,
    TradeRequest, TradeResult, Transfer, VenueId, WithdrawHold, WithdrawRequest,
};
use crate::gateway::contract::{ConnectionCheck, DexFamily, Venue, VenueKind};
use crate::gateway::deep_book::{self, Deeper};
use crate::gateway::{errors::{ErrorCode, GatewayError, GatewayResult}, unsent::BeforeSend};
use crate::gateway::events::MarketEvent;
use crate::gateway::frozen::QuoteSnapshot;
use crate::venues::band_price::{Pair, is_ioc, tick_up};
use crate::venues::band_sell::{self, Band};

use accounts::SpotId;
use book::Books;
use ctx::Ctx;
use deposit_addr::DepositAddrs;
use fees::Fees;
use subs::{Parts, Subs};
use symbols::Symbols;
use wallet::Networks;

/// Адаптер HTX.
pub struct Htx {
    ctx: Ctx,
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    nets: Networks,
    addrs: DepositAddrs,
    spot: SpotId,
}

impl Htx {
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
            spot: SpotId::default(),
        }
    }

    /// Ответ «не применимо» для функций контракта только для DEX.
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("HTX — биржа: {what} к ней не применимо"),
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
            ok: Box::new(move |q, p| order_rules::check_rules(&r, Side::Sell, q, p).is_ok()),
        })
    }
}

#[async_trait]
impl Venue for Htx {
    /// Зачисление депозита на spot account. Документация (https://huobiapi.github.io/docs/spot/v1/en/): состояние
    /// депозита confirmed — «the user can transfer and trade» (#search-for-existed-withdraws-and-deposits); тип deposit
    /// есть в истории счёта по account-id (#get-account-history); фондового счёта среди типов счетов нет (Glossary).
    /// Прямой фразы «депозит зачисляется на spot» в документации нет — открытый вопрос Тиграну (README.md). Возвращает
    /// true, ошибок нет.
    fn supports_settlement_credit(&self) -> bool {
        true
    }
    /// Вывод со своим client-order-id («idempotent verification will be performed», POST /v1/dw/withdraw/api/create),
    /// сохранённым до POST вместе с условиями (transfers.rs), и поиском GET /v1/query/withdraw/client-order-id
    /// (https://huobiapi.github.io/docs/spot/v1/en/#create-a-withdraw-request). Возвращает true, ошибок нет.
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }
    async fn resolve_withdraw(&self, req: WithdrawRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<Transfer>> {
        transfers::recover_settlement(&self.ctx, req, p).await
    }

    /// GET сверяет окончательный ордер по ID из заявки. Открытый ордер остаётся на сверке.
    async fn inspect_settlement_order(&self, req: TradeRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        order_state::inspect(&self.ctx, req, p).await
    }
    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }
    /// Подготовленный символ проверяется по контракту спотового ордера. https://huobiapi.github.io/docs/spot/v1/en/#get-the-order-detail-of-an-order-based-on-client-order-id
    fn matches_settlement_order(
        &self,
        p: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        p.symbol
            .as_deref()
            .is_some_and(|s| s == format!("{asset}{quote}").to_lowercase())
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

    /// Решение 521: коридор продажи по нажатию человека — sell_band.rs (последняя сделка × slmgt / × (1 − msormlt)).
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

    /// Решение 113: у HTX есть запрос одной монеты (GET /v2/reference/currencies?currency=).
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
            spot: self.spot.clone(),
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
    /// /market/depth), комиссия — тот же план, что у стакана потока (book.rs frozen).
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

    /// Решение 619: исход своего ордера с потерянным ответом — resolve.rs trade.
    async fn resolve_trade(&self, req: TradeRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        resolve::trade(&self.ctx, req, p).await
    }

    /// Решение 751: глубже обычного стакана — ступени book_print::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, book_print::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /market/depth без depth (150 строк); комиссия — тот же план (book.rs
    /// frozen); в память адаптера и ядру не кладётся.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let symbol = self.symbols.rules(&self.ctx, &asset.ticker, asset.cash())?.symbol;
        let sent = chrono::Utc::now();
        let book = book_print::snapshot_depth(&self.ctx, &symbol, asset, None).await?;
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
        // предел — в тексте отказа, иначе последняя цена × slmgt (sell_band.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /v1/order/orders/place",
            low: errors::low,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { self.sell_band(&a).await.map(|b| b.map(band_sell::from_sell)) };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, &self.spot, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /v1/order/orders/place, type sell-market).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        let symbol = self.symbols.rules(&self.ctx, &req.asset.ticker, &req.cash)?.symbol;
        // Решение 662: лучшие цены стакана из памяти (без запроса) — для рыночного предела биржи.
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let book = self.books.freeze(&self.ctx, &self.fees, &symbol, &on, req.side);
        let top = crate::venues::market_cap::top(book);
        market_sell::sell(&self.ctx, &self.symbols, &self.spot, req, top).await
    }

    /// Решение 770: метка времени — 5 минут (там же есть «1 минута», берём больше); законченный ордер по своему ID — 2 часа: https://huobiapi.github.io/docs/spot/v1/en/
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        Some(crate::gateway::order_proof::OrderProof::new(5 * 60, 5 * 60, 2))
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
        trade::prepare(&self.ctx, &self.symbols, &self.spot, req).await
    }

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера у HTX нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::ready(&self.ctx, &self.symbols, &self.spot, req)
            .await
            .map(|_| ())
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        let info = wallet::withdraw_network(&self.ctx, &req.asset.ticker, &req.network).await.before_send()?;
        transfers::withdraw(&self.ctx, req, &info).await
    }

    fn use_net_withdrawal_budget(&self) -> bool {
        true
    }

    async fn withdraw_with_network(
        &self,
        req: WithdrawRequest,
        info: &CoinNetworkInfo,
    ) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, req, info).await
    }

    fn requires_withdraw_destination_check(&self) -> bool {
        true
    }

    /// Та же адресная книга ключа и те же идентификаторы сетей, что перед POST вывода.
    /// GET /v2/account/withdraw/address: https://www.htx.com/en-us/opend/newApiPages/?id=7ec50654-7773-11ed-9966-0242ac110003
    async fn check_withdraw_destination(
        &self,
        asset: &Asset,
        network: &str,
        address: &str,
    ) -> GatewayResult<()> {
        let chain =
            wallet::address_check_chain(&self.ctx, &self.nets, &asset.ticker, network).await?;
        withdraw_address::check(&self.ctx, &asset.ticker, &chain, address).await
    }

    /// Сеть записи — сетью ядра (records::core_net, аудит круга Base 29.11.2026).
    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        let t = transfers::withdrawal_status(&self.ctx, venue_ref).await?;
        records::core_net(&self.ctx, &self.nets, t).await
    }

    /// Заявка с условиями («id/cid/условия») — тикер и сеть заявки; иначе сеть записи сетью ядра.
    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        let mut found = self.withdrawal_status(&created.venue_ref).await?;
        if created.venue_ref.splitn(3, '/').count() == 3
            && found.asset.ticker == created.asset.ticker
        {
            found.asset = created.asset.clone();
            found.network = created.network.clone();
        }
        Ok(found)
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        self.addrs.get(&self.ctx, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, &self.nets, asset, tx_hash).await
    }

    /// Решение 144: все счета HTX для панели «Балансы» — all_balances.rs (только чтение).
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx).await
    }

    /// Решение 226: делистинги — dl («delist») и tca («trade close at») пар GET /v1/settings/common/symbols (delist.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx, &self.spot).await
    }

    /// Решение 150: депозиты в состоянии confirmed — торговать можно, вывести нельзя до safe (deposits.rs).
    async fn withdraw_hold(&self, _quote: &str) -> GatewayResult<WithdrawHold> {
        deposits::withdraw_hold(&self.ctx).await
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
    /// - scheduled = false: mbp.refresh — «The update interval is around 100ms»; шлёт ли тема снимок без изменений, не
    ///   сказано; при confirm = true поле не влияет;
    /// - per_pair = true: «Websocket Market Data → Unsubscribe» — {"unsub": тема, "id"} одной пары (ws_conn.rs);
    /// - confirm = true (решение 213, по содержимому): seqNum снимка и version ответа GET /market/depth («Internal data»)
    ///   документация не связывает — сравниваются первые venue.depth_levels уровней ответа и стакана в памяти
    ///   (book_print.rs, core/feed_print.rs).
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

    /// Решение 202: переподписать одну пару в её соединении (unsub + sub темы mbp.refresh, ws_conn.rs).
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
impl Htx {
    /// Адаптер с готовой ставкой и справочником пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, symbol: &str, pairs: &serde_json::Value) -> Self {
        let x = Self::new(ctx);
        x.symbols.load(symbols_parse::parse_list(pairs, "USDT").unwrap().0, chrono::Utc::now());
        x.fees.known(symbol);
        x
    }
}
