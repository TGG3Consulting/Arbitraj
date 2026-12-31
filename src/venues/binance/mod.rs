//! Файл: venues/binance/mod.rs
//! Что делает: адаптер биржи Binance (спот API + Wallet SAPI) — реализация контракта gateway/contract.rs (решение 160).
//! Всё общение с Binance — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «binance», feed.stale_after_ms; секреты binance.api_key, binance.api_secret,
//! binance.sbe_api_key (решение 425: быстрый стакан SBE — sbe_*.rs, fast.rs).
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//! Расчётный круг Base (USDC ↔ USDT): ордер и вывод с сохранением своего ID до отправки и сверкой — settle.rs,
//! trade.rs, transfers.rs; прямое зачисление на спот — по решению Тиграна 28.11.2026: «selected wallet» депозита — Spot (supports_settlement_credit = true).
//!
//! Только по официальной документации Binance (https://developers.binance.com/legacy-docs/binance-spot-api-docs/ и
//! Wallet SAPI https://developers.binance.com/docs/wallet/). Ссылки — в шапке каждого файла и в README.md папки.
//! Разбор перед подключением — docs/notes/binance-analysis-2026-11-05.md.

pub mod account;
pub mod account_update;
pub mod all_balances;
pub mod book;
pub mod book_print;
pub mod ctx;
pub mod delist;
mod denomination;
mod denomination_store;
pub mod deposit_addr;
pub mod deposits;
pub mod depth;
pub mod discount_balance;
pub mod errors;
pub mod exec_rules;
pub mod fast;
pub mod fast_check;
pub mod fast_sbe;
pub mod fee_rates;
pub mod feed;
pub mod fees;
pub mod fills;
pub mod fund_lookup;
pub mod fund_move;
pub mod key_check;
pub mod market;
pub mod market_sell;
pub mod networks_parse;
pub mod num;
pub mod order_rules;
pub mod order_state;
pub mod pairs;
pub mod pairs_watch;
pub mod price_band;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod sbe;
pub mod sbe_book;
pub mod sbe_check;
pub mod sbe_conn;
pub mod sbe_pair;
pub mod sbe_run;
pub mod sbe_snap;
pub mod sell_band;
pub mod settle;
pub mod sign;
pub mod subs;
pub mod symbols;
pub mod symbols_parse;
pub mod tap;
pub mod tap_decode;
pub mod trade;
pub mod transfers;
pub mod user_stream;
pub mod user_stream_conn;
pub mod wallet;
mod withdraw_address;
mod withdraw_diag;
pub mod withdraw_ready;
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
use crate::gateway::contract::{AccountRole, ConnectionCheck, DexFamily, Venue, VenueKind};
use crate::gateway::deep_book::{self, Deeper};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::MarketEvent;
use crate::gateway::frozen::QuoteSnapshot;
use crate::gateway::tap::{TapData, TapInfo, TapSink, TapStream};
use crate::venues::band_price::{Pair, is_ioc, tick_up};
use crate::venues::band_sell::{self, Band};

use book::Books;
use ctx::Ctx;
use deposit_addr::DepositAddrs;
use fees::Fees;
use subs::{Parts, Subs};
use symbols::Symbols;
use wallet::Networks;

/// Адаптер Binance.
pub struct Binance {
    ctx: Ctx,
    /// Текущая подписка: задачи соединений, обновление справочника пар и комиссий (subs.rs).
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    /// Справочник монет и сетей (wallet.rs).
    nets: Networks,
    /// Адреса депозита в памяти (deposit_addr.rs).
    addrs: DepositAddrs,
}

impl Binance {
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

    /// Решение 253, дополнение t89: своя сделка с исполнением — начало окна «ещё не доступна для вывода» (transfers.rs) и
    /// паузы ядра venue.withdraw_min_delay_ms — по монете сделки и валюте её пары (выручка). Решение 770: валюта — самой пары, а не
    /// основная: выручка X/USDC ждёт как USDC. Принимает: пару, символ отправленного ордера (известен — валюта из него), время, итог.
    fn mark(&self, on: &crate::core::types::Pair, symbol: Option<&str>, sent: tokio::time::Instant, r: Option<&TradeResult>) {
        if r.is_some_and(|t| t.filled_qty > Decimal::ZERO) {
            withdraw_ready::traded(&on.ticker, sent);
            let own = symbol.and_then(|s| s.strip_prefix(on.ticker.as_str())).filter(|q| !q.is_empty());
            if let Some(q) = own.map(str::to_string).or_else(|| self.ctx.quote_of(on.cash()).ok()) {
                withdraw_ready::traded(&q, sent);
            }
        }
    }

    /// Ответ «не применимо» для функций только DEX. Ошибок нет.
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("Binance — биржа: {what} к ней не применимо"),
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
impl Venue for Binance {
    fn id(&self) -> VenueId {
        self.ctx.venue()
    }

    /// Расчётный круг Base: отпечаток публичного ключа API торгового счёта (gateway/settlement_intent.rs account).
    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }

    /// Сохранённая заявка — ордер расчётной пары по справочнику exchangeInfo (settle.rs matches).
    fn matches_settlement_order(&self, p: &crate::gateway::pending::PendingRef, asset: &str, quote: &str) -> bool {
        settle::matches(&self.ctx, &self.symbols, p, asset, quote)
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар этой биржи (symbols.rs: tick_size, step_size — по официальной документации, ссылка в
    /// шапке symbols.rs). Настройки не читает. None — пары asset-quote нет в справочнике.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &[r.tick_size], &[r.step_size])
    }

    /// Только GET: окончательный итог сохранённого ордера конверсии (settle.rs inspect).
    async fn inspect_settlement_order(&self, req: TradeRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        settle::inspect(&self.ctx, req, p).await
    }

    /// Вывод со своим withdrawOrderId, сохранённым до отправки (transfers.rs), сверка после потери ответа — по нему в
    /// истории выводов (settle.rs withdraw; Withdraw History: «can be used here for query»).
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }

    /// Белый список адресов вывода Binance (−4035) — проверка до покупки, если в кабинете он включён
    /// (venue.withdraw_address_book; withdraw_address.rs). Аудит круга Base 29.11.2026.
    fn requires_withdraw_destination_check(&self) -> bool {
        true
    }

    /// Нужен ли адрес для проверки: только при venue.withdraw_address_book = да (иначе — как раньше, без проверки).
    async fn needs_withdraw_destination_address(
        &self,
        _asset: &Asset,
        _network: &str,
    ) -> GatewayResult<bool> {
        Ok(withdraw_address::enabled(&self.ctx))
    }

    /// Только чтение: GET /sapi/v1/capital/withdraw/address/list (withdraw_address.rs). Принимает: монету тикером
    /// Binance, сеть Binance, адрес. Ошибки: WithdrawRejected — записи нет; коды Binance, связь.
    async fn check_withdraw_destination(
        &self,
        asset: &Asset,
        network: &str,
        address: &str,
    ) -> GatewayResult<()> {
        if !withdraw_address::enabled(&self.ctx) {
            return Ok(());
        }
        withdraw_address::check(&self.ctx, &asset.ticker, network, address).await
    }

    /// Зачисление депозита сразу на спот (торговый счёт), без второго перевода. Решение Тиграна 28.11.2026 (через
    /// арбитра): «выбранный кошелёк» депозита в аккаунте бота — Spot. Дока (Withdraw, параметр walletType,
    /// https://developers.binance.com/docs/wallet/capital/withdraw): «Default walletType is the current "selected
    /// wallet" under wallet->Fiat and Spot/Funding->Deposit». Прочитать этот выбор по API документация не даёт, поэтому
    /// флаг держится на решении Тиграна. УСЛОВИЕ: если в кабинете выбрать Funding — флаг вернуть в false (депозит на
    /// Funding требует второго перевода, fund_move.rs, что контракт расчётного круга запрещает).
    fn supports_settlement_credit(&self) -> bool {
        true
    }

    /// Расчётный круг Base: создан ли вывод с потерянным ответом — по своему withdrawOrderId (settle.rs withdraw).
    async fn resolve_withdraw(
        &self,
        req: WithdrawRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<Transfer>> {
        settle::withdraw(&self.ctx, req, p).await
    }

    fn kind(&self) -> VenueKind {
        VenueKind::Cex
    }

    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        // Решение 425: ключ HMAC (торговля) и ключ Ed25519 потоков SBE (быстрый стакан) — каждый со своим итогом.
        let mut c = key_check::check(&self.ctx).await;
        let (ok, sbe) = sbe_check::check(&self.ctx).await;
        c.ok &= ok;
        c.details = format!("{} · {sbe}", c.details);
        Ok(c)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets).await
    }

    async fn coin_networks_of(&self, ticker: &str) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks_of(&self.ctx, &self.nets, ticker).await
    }

    fn market_units_per_raw(
        &self,
        asset: &Asset,
        network: &str,
        withdrawing: bool,
    ) -> Result<Option<Decimal>, String> {
        self.nets
            .units_per_raw(&self.ctx, asset, network, withdrawing)
    }

    async fn subscribe_market(
        &self,
        assets: Vec<crate::core::types::Pair>,
        loaded: Vec<String>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        // Решение 770: валюты, пары к которым нужны ядру; пара в другой — отказ всей подписке, набор остаётся прежним.
        self.symbols.quote.take(ctx::ID, loaded, &assets)?;
        // Решение 513: события venue.waf_blocked / venue.waf_cleared — через канал событий ядра (gateway/waf_block.rs).
        crate::gateway::waf_block::set_out(ctx::ID, out.clone());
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
        self.books
            .quote(&self.ctx, &self.fees, asset, side, qty)
            .await
    }

    /// Решение 217: снимок стакана монеты на момент решения (book.rs freeze — копия стакана из памяти, без запросов).
    /// Ошибки: как у котировки до прохода по уровням (стакана нет, устарел, комиссия, настройка).
    async fn quote_snapshot(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let f = self.books.freeze(&self.ctx, &self.fees, asset, side)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot (GET
    /// /api/v3/depth, вес 5), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let book = book_print::snapshot(&self.ctx, asset).await?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book)?;
        Ok(std::sync::Arc::new(f))
    }

    /// Решение 513 (как у Gate и MEXC): локальная предпосылка REST-стакана — ставка комиссии пары в памяти (без неё
    /// book::frozen откажет уже после HTTP). Нет — StaleData без запроса. Только память. Ошибки: StaleData, справочник.
    fn rest_book_prerequisite(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.fees.get(&self.ctx, &self.ctx.symbol(asset)?)?;
        Ok(())
    }

    /// Решение 619: исход своего ордера с потерянным ответом — resolve.rs trade; отметка своей сделки (t89) — как у trade.
    async fn resolve_trade(&self, req: TradeRequest, p: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let sent = tokio::time::Instant::now();
        let r = resolve::trade(&self.ctx, req, p).await;
        self.mark(&on, p.symbol.as_deref(), sent, r.as_ref().ok().and_then(|o| o.as_ref()));
        r
    }

    /// Решение 751: глубже обычного стакана — ступени book_print::DEEP_LEVELS. Только память. Ошибок нет.
    fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        let ordinary = self.ctx.int("venue.depth_levels").ok();
        deep_book::deeper(seen, rest, ordinary, book_print::DEEP_LEVELS)
    }

    /// Решение 751: самый полный стакан для продажи — GET /api/v3/depth (вес 50 или 250); комиссия — тот же план (book.rs
    /// frozen); в память адаптера и ядру не кладётся.
    async fn quote_deep(&self, asset: &crate::core::types::Pair, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let sent = chrono::Utc::now();
        let book = book_print::snapshot_rows(&self.ctx, asset, rows.into()).await?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book)?;
        Ok(deep_book::snapshot(f, sent, rows, rows))
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — опорная цена × множитель (price_band.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /api/v3/order",
            low: crate::venues::band_low::any_price,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { self.price_band(&a).await };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| async move {
            let on = crate::core::types::Pair::new(r.asset.clone(), r.cash.clone());
            // t89: время отправки ордера — событие остатков после него считается свежим (withdraw_ready.rs wait).
            let sent = tokio::time::Instant::now();
            let r = trade::trade(&self.ctx, &self.symbols, r, None).await;
            self.mark(&on, None, sent, r.as_ref().ok());
            r
        };
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /api/v3/order, type MARKET). Отметка своей сделки для
    /// вывода (t89) — как у trade.
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        // Решение 662: лучшие цены стакана из памяти (без запроса) — для рыночного предела биржи.
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let book = self.books.freeze(&self.ctx, &self.fees, &on, req.side);
        let top = crate::venues::market_cap::top(book);
        let sent = tokio::time::Instant::now();
        let r = market_sell::sell(&self.ctx, &self.symbols, req, top).await;
        self.mark(&on, None, sent, r.as_ref().ok());
        r
    }

    /// Решение 770: recvWindow — не больше 60 000 мс; ордер без исполнения — 90 дней: https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#timing-security
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        Some(crate::gateway::order_proof::OrderProof::new(60, 60, 90 * 24))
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

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready), и пробный ордер, если включён
    /// (order_rules::check). Решение 412: пробный — только здесь, перед настоящим ордером его нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::check(&self.ctx, &self.symbols, req).await
    }

    /// Решение 392 (t180): ценовой коридор лимитного ордера — price_band.rs (PERCENT_PRICE_BY_SIDE / PERCENT_PRICE × опорная цена фильтра).
    /// Решение 662: лучший покупатель для нижней границы продажи — из стакана в памяти, после ensure_fresh (в нём возможен запрос,
    /// и цена устарела бы); запросы прежние.
    async fn price_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::price_band::PriceBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        let book = self.books.freeze(&self.ctx, &self.fees, asset, Side::Sell);
        let bid = crate::venues::market_cap::top(book).bid;
        price_band::read(&self.ctx, &self.symbols, asset, bid).await
    }

    /// Решение 662: граница продажи для ручных кнопок — sell_band.rs (фильтры PERCENT_PRICE* и правило исполнения PRICE_RANGE);
    /// лучший покупатель — из стакана в памяти, запросы те же, что у price_band.
    async fn sell_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::sell_band::SellBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        let book = self.books.freeze(&self.ctx, &self.fees, asset, Side::Sell);
        let top = crate::venues::market_cap::top(book);
        sell_band::read(&self.ctx, &self.symbols, asset, top).await
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, req).await
    }

    /// Решение 253: купленная монета доступна для вывода — событие outboundAccountPosition, по сроку — REST баланса
    /// (withdraw_ready.rs).
    async fn withdraw_ready(
        &self,
        asset: &Asset,
        amount: Decimal,
        wait: std::time::Duration,
    ) -> GatewayResult<crate::core::types::WithdrawReady> {
        withdraw_ready::wait(&self.ctx, asset, amount, wait).await
    }

    /// Решение 253, дополнение t89: сколько прошло с последней своей сделки по монете (withdraw_ready.rs since_trade).
    fn since_own_trade(&self, asset: &Asset) -> Option<std::time::Duration> {
        withdraw_ready::since_trade(&asset.ticker)
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, venue_ref).await
    }

    /// Запись по ID заявки — сеть и тикер заявки (venues/record_view.rs, аудит круга Base 29.11.2026), затем привязка
    /// контракта по факту суммы (bind_net_withdrawal).
    async fn withdrawal_status_for(&self, created: &Transfer) -> GatewayResult<Transfer> {
        let found = self.withdrawal_status(&created.venue_ref).await?;
        let (mut sent, note) = crate::venues::record_view::withdrawal_as_request(created, found);
        if let Some(n) = note {
            self.ctx
                .log(crate::storage::journal::Level::Info, "venue.transfer", n)
                .await;
        }
        transfers::bind_net_withdrawal(created, &mut sent);
        Ok(sent)
    }

    async fn deposit_address(&self, asset: &Asset, network: &str) -> GatewayResult<String> {
        deposit_addr::deposit_address(&self.ctx, &self.addrs, asset, network).await
    }

    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        deposits::deposit_status(&self.ctx, asset, tx_hash).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx).await
    }

    /// Решение 144: «Спот», «Фонд», «Все кошельки» параллельно (all_balances.rs), только чтение.
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        Ok(all_balances::all(&self.ctx).await)
    }

    /// Решение 150: депозиты со статусом 6 «credited but cannot withdraw» (deposits.rs).
    async fn withdraw_hold(&self, _quote: &str) -> GatewayResult<WithdrawHold> {
        deposits::withdraw_hold(&self.ctx).await
    }

    /// Решение 175: делистинги — график делистинга спота GET /sapi/v1/spot/delist-schedule (delist.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    /// Решение 102: депозит, зачисленный на Funding, — на спот (fund_move.rs, venue.deposit_to_spot).
    /// Решение 174: роль счёта панели «Балансы» для кнопки «Продать» — названия те же, что в all_balances.rs: «Спот» и «Фонд» (Funding); deposit_to_trading — Funding → Spot (fund_move.rs).
    fn account_role(&self, account: &str) -> AccountRole {
        match account {
            "Спот" => AccountRole::Trading,
            "Фонд" => AccountRole::ToTrading,
            _ => AccountRole::Other,
        }
    }

    /// Решение 174: перевод со счёта ToTrading на торговый без условий deposit_to_trading (fund_move.rs).
    async fn move_to_trading(&self, asset: &Asset, amount: Decimal) -> GatewayResult<String> {
        fund_move::transfer(&self.ctx, asset, amount).await
    }

    async fn deposit_to_trading(
        &self,
        asset: &Asset,
        amount: Decimal,
    ) -> GatewayResult<Option<String>> {
        fund_move::to_spot(&self.ctx, asset, amount).await
    }

    /// Решение 577: поиск своего перевода Funding → Spot в истории универсальных переводов (fund_lookup.rs).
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

    // Решение 125: запись окна — tap.rs (стакан — ws_conn.rs, сделки и изменения — feed.rs).
    async fn window_tap(&self, asset: &crate::core::types::Pair, sink: TapSink) -> GatewayResult<TapInfo> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        tap::start(&self.ctx, &self.symbols, asset, sink)
    }

    async fn window_untap(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        tap::stop(&self.ctx, asset);
        Ok(())
    }

    fn decode_tap(
        &self,
        stream: TapStream,
        data: &TapData,
    ) -> GatewayResult<crate::core::types::TapDecoded> {
        tap::decode(stream, data)
    }

    /// Решение 202 (для всех бирж, Тигран 08.11): свежесть соединений и пар стаканов (ws_conn.rs, gateway/feed_reg.rs).
    /// - scheduled = false: Partial Book Depth Streams — «Top <levels> bids and asks, pushed every second», «Update
    ///   Speed: 1000ms or 100ms»; что кадр идёт и без изменений книги, прямо не сказано
    ///   (https://developers.binance.com/docs/binance-spot-api-docs/web-socket-streams#partial-book-depth-streams);
    /// - per_pair = true: отписка одного потока — {"method":"UNSUBSCRIBE"} (Live Subscribing/Unsubscribing to
    ///   streams), см. ws_conn.rs;
    /// - confirm = true (решение 213, по содержимому): lastUpdateId кадра частичного стакана описан только как «Last
    ///   update ID», связь с lastUpdateId GET /api/v3/depth документация даёт лишь для потока изменений (U, u — «How to
    ///   manage a local order book correctly»); сравниваются первые venue.depth_levels уровней (book_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: отпечатки стакана пары для подтверждения тихой пары по содержимому (book_print.rs).
    async fn book_version(
        &self,
        on: &crate::core::types::Pair,
    ) -> GatewayResult<crate::gateway::feed_health::BookVersion> {
        self.symbols.quote.sure(ctx::ID, on.cash())?;
        book_print::book_version(&self.ctx, &self.books, on).await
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

    /// Решение 202: переподписать одну пару в её соединении (UNSUBSCRIBE + SUBSCRIBE в очереди отправки, ws_conn.rs).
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
impl Binance {
    /// Адаптер с готовой ставкой пары — для проверки контракта quote_deep (venues/deep_tests/).
    pub(super) fn deep_test(ctx: Ctx, symbol: &str) -> Self {
        let x = Self::new(ctx);
        x.fees.known(symbol);
        x
    }
}
