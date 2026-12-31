//! Файл: venues/bybit/mod.rs
//! Что делает: адаптер биржи Bybit (API V5, только спот: category=spot) — реализация контракта gateway/contract.rs
//! (решение 136). Всё общение с Bybit — внутри этой папки; наружу — только типы ядра и единые ошибки шлюза.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: venue.* с областью «bybit», feed.stale_after_ms; секреты bybit.api_key, bybit.api_secret.
//! Решение 688: через venues/band_sell.rs — stuck.unsent_retries_max (вся система).
//!
//! Только по официальной документации Bybit V5 (https://bybit-exchange.github.io/docs/v5/intro; исходник —
//! github.com/bybit-exchange/docs). Ссылки — в шапке каждого файла и в README.md этой папки. Фьючерсов, маржи и
//! опционов нет: каждый запрос — category=spot, ордер — isLeverage=0, ключ с правами деривативов не проходит проверку.
//! Расчётный круг Base: ордер конверсии (settlement.rs), вывод (requestId до POST, сверка совпадением — resolve.rs) и
//! зачисление на UNIFIED (решение Тиграна 28.11 о настройке аккаунта) — см. флаги ниже.
//! Счёт: единый торговый (UNIFIED) — торговля и балансы; депозит — на UNIFIED по настройке кабинета (решение 136, Тигран
//! 04.11), запасной вариант — перевод FUND → UNIFIED (fund_move.rs, venue.deposit_to_spot).

pub mod account;
pub mod all_balances;
pub mod all_balances_parse;
pub mod backup;
pub mod backup_kind;
pub mod backup_log;
pub mod backup_side;
pub mod book;
pub mod book_print;
pub mod ctx;
pub mod delist;
pub mod delist_ann;
pub mod deposit_addr;
pub mod deposits;
pub mod depth;
pub mod errors;
pub mod errors_fail;
pub mod feed;
pub mod fees;
pub mod fills;
pub mod fund_lookup;
pub mod fund_move;
pub mod http;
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
pub mod private_cache;
pub mod reply;
pub mod resolve;
pub mod rest;
pub mod settlement;
pub mod subs;
pub mod symbols;
pub mod symbols_parse;
pub mod tap;
pub mod trade;
pub mod transfers;
pub mod user_stream;
pub mod user_stream_conn;
pub mod wallet;
pub mod withdraw_address;
pub mod withdrawable;
pub mod withdraw_ready;
pub mod ws;
pub mod ws_book;
pub mod ws_conn;
pub mod ws_give;
pub mod ws_lane;

use std::sync::atomic::AtomicU64;

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    AccountBalances, Asset, Balance, CoinNetworkInfo, Cost, Quote, SendChannelInfo, Side,
    TradeRequest, TradeResult, Transfer, VenueId, WithdrawRequest,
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

/// Адаптер Bybit.
pub struct Bybit {
    ctx: Ctx,
    subs: Subs,
    symbols: Symbols,
    books: Books,
    fees: Fees,
    nets: Networks,
    addrs: DepositAddrs,
}

impl Bybit {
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

    /// Ответ «не применимо» для функций контракта, которых у биржи нет (они только у DEX).
    fn not_applicable(&self, what: &str) -> GatewayError {
        self.ctx.tag(GatewayError::new(
            ErrorCode::NotApplicable,
            None,
            format!("Bybit — биржа: {what} к ней не применимо"),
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
impl Venue for Bybit {
    /// Расчётный круг Base: отпечаток публичного ключа API — идентичность торгового счёта (gateway/settlement_intent.rs).
    fn settlement_account(&self) -> GatewayResult<String> {
        crate::gateway::settlement_intent::account(&self.ctx.vault, ctx::SECRET_API_KEY)
    }

    /// Символ заявки = baseCoin + quoteCoin (факт записанного instruments-info, settlement.rs).
    /// https://bybit-exchange.github.io/docs/v5/market/instrument
    fn matches_settlement_order(
        &self,
        pending: &crate::gateway::pending::PendingRef,
        asset: &str,
        quote: &str,
    ) -> bool {
        settlement::matches_symbol(pending.symbol.as_deref(), asset, quote)
    }

    /// Общее правило «сумма исполнения в точности пары» (gateway/pair_amount.rs): единица — шаг цены × шаг количества
    /// пары из справочника пар этой биржи (symbols.rs: tick_size, step_size — по официальной документации, ссылка в
    /// шапке symbols.rs). Настройки не читает. None — пары asset-quote нет в справочнике.
    fn quote_unit(&self, asset: &str, quote: &str) -> Option<rust_decimal::Decimal> {
        let cash = self.ctx.cash_of(quote).ok()?;
        let r = self.symbols.rules(&self.ctx, asset, &cash).ok()?;
        crate::gateway::pair_amount::unit_for(&r.symbol, quote, &[r.tick_size], &[r.step_size])
    }

    /// Только GET: окончательный ордер по своему orderLinkId; открытый — на следующую сверку (settlement.rs).
    async fn inspect_settlement_order(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        settlement::inspect(&self.ctx, req, p).await
    }

    /// Поддерживается по решению арбитра 28.11.2026 на основании слов Тиграна (28.11.2026): в аккаунте Bybit бота
    /// депозит зачисляется на торговый счёт UNIFIED; факт бота — venue.deposit_to_spot [bybit] не задан, перевод
    /// FUND → UNIFIED бот не делает, а монеты сделок BSC продаются на Bybit после зачисления.
    /// Документация «Set Deposit Account» https://bybit-exchange.github.io/docs/v5/asset/deposit/set-deposit-acct:
    /// «Your funds will be deposited into FUND wallet by default. You can set the wallet for auto-transfer after
    /// deposit» — зачисление на UNIFIED держится на этой настройке аккаунта; запроса её текущего значения в документации
    /// нет. УСЛОВИЕ: если зачисление в аккаунте переключат на FUND — флаг вернуть в false.
    fn supports_settlement_credit(&self) -> bool {
        true
    }

    /// Поддерживается по решению арбитра 28.11.2026. Свой requestId (POST /v5/asset/withdraw/create
    /// https://bybit-exchange.github.io/docs/v5/asset/withdraw — «Customised ID, globally unique, it is used for
    /// idempotent verification»: идемпотентность — по документации) сохраняется до POST (transfers.rs). Поиска по
    /// requestId в истории выводов в документации НЕТ (у GET /v5/asset/withdraw/query-record нет ни параметра, ни поля
    /// requestId, https://bybit-exchange.github.io/docs/v5/asset/withdraw/withdraw-record): сверка после потери ответа —
    /// совпадением монета + сеть + адрес + сумма с момента отправки (resolve.rs, тот же путь, что у BSC): ровно одна
    /// запись — вывод найден; ни одной — пока не найден; две и больше — не выбирается, разбирает человек.
    fn supports_settlement_withdrawal(&self) -> bool {
        true
    }

    /// Bybit выводит только на адрес из адресной книги («make sure you add address in the address book first», «Withdraw»
    /// https://bybit-exchange.github.io/docs/v5/asset/withdraw) — проверка до покупки (живой KOR 29.11.2026, 131002).
    fn requires_withdraw_destination_check(&self) -> bool {
        true
    }

    /// Только чтение: GET /v5/asset/withdraw/query-address (withdraw_address.rs). Принимает: монету тикером Bybit, сеть
    /// (chain Bybit), адрес. Ошибки: WithdrawRejected — записи нет; коды Bybit, связь.
    async fn check_withdraw_destination(
        &self,
        asset: &Asset,
        network: &str,
        address: &str,
    ) -> GatewayResult<()> {
        withdraw_address::check(&self.ctx, &asset.ticker, network, address).await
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
        Ok(account::check(&self.ctx).await)
    }

    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        wallet::coin_networks(&self.ctx, &self.nets).await
    }

    /// Решение 113: у Bybit есть запрос одной монеты (coin/query-info?coin=).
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

    /// Решение 238: снимок стакана по REST для ордера (стакан потока устарел) — book_print.rs snapshot
    /// (GET /v5/market/orderbook), комиссия — тот же план, что у стакана потока (book.rs frozen).
    async fn quote_rest(&self, asset: &crate::core::types::Pair, side: Side) -> GatewayResult<QuoteSnapshot> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        let book = book_print::snapshot(&self.ctx, asset).await?;
        let f = book::frozen(&self.ctx, &self.fees, asset, side, book)?;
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
        self.fees.get(&self.ctx, &self.ctx.symbol(asset)?)?;
        Ok(())
    }

    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.symbols.quote.sure(ctx::ID, &req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
        // Решение 770: у ордера обмена справочник прочла prepare_order — между записью ID и ордером запроса нет.
        if !crate::venues::own_id::fixed(&req) {
            self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        }
        // Решение 688: отказ по нижнему пределу цены у продажи — новый ордер внутри предела (venues/band_sell.rs);
        // предел — в тексте отказа, иначе sellLmt (price_band.rs).
        let band = Band {
            settings: &self.ctx.settings,
            journal: &self.ctx.journal,
            venue: ctx::ID,
            post: "POST /v5/order/create",
            low: errors::low,
            spent: &AtomicU64::new(0),
        };
        let limit = |a: crate::core::types::Pair| async move { self.price_band(&a).await };
        let bids = |a: crate::core::types::Pair| async move { band_sell::bids(self.quote_snapshot(&a, Side::Sell).await) };
        let order = |r: TradeRequest| trade::trade(&self.ctx, &self.symbols, r, None);
        band_sell::trade(band, req, |a| self.band_pair(a), limit, bids, order).await
    }

    /// Решение 268: рыночная продажа — market_sell.rs (POST /v5/order/create, orderType Market).
    async fn trade_market_sell(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        crate::venues::own_id::not_market(ctx::ID, &req)?;
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        // Решение 662: лучшие цены стакана из памяти (без запроса) — для рыночного предела биржи.
        let on = crate::core::types::Pair::new(req.asset.clone(), req.cash.clone());
        let book = self.books.freeze(&self.ctx, &self.fees, &on, req.side);
        let top = crate::venues::market_cap::top(book);
        market_sell::sell(&self.ctx, &self.symbols, req, top).await
    }

    /// Решение 770: окно — venue.recv_window_ms (предел биржи не назван), метка — не больше 1 с вперёд; ордер без исполнения — 24 часа:
    /// https://bybit-exchange.github.io/docs/v5/guide , https://bybit-exchange.github.io/docs/v5/order/open-order . Окно не задано — None.
    fn order_proof(&self) -> Option<crate::gateway::order_proof::OrderProof> {
        let window_ms = self.ctx.int("venue.recv_window_ms").ok()?;
        Some(crate::gateway::order_proof::OrderProof { window_ms, ..crate::gateway::order_proof::OrderProof::new(0, 1, 24).with_same_id() })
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

    /// Решение 134: те же правила, что у настоящего ордера (order_rules::ready); пробного ордера у спота Bybit нет.
    async fn check_order(&self, req: &TradeRequest) -> GatewayResult<()> {
        self.symbols.quote.sure(ctx::ID, &req.cash)?;
        self.symbols.ensure_pair(&self.ctx, &req.cash).await?;
        order_rules::ready(&self.ctx, &self.symbols, req)
            .await
            .map(|_| ())
    }

    /// Решение 392 (t180): ценовой коридор лимитного ордера — price_band.rs (GET /v5/market/price-limit).
    async fn price_band(
        &self,
        asset: &crate::core::types::Pair,
    ) -> GatewayResult<Option<crate::gateway::price_band::PriceBand>> {
        self.symbols.quote.sure(ctx::ID, asset.cash())?;
        self.symbols.ensure_pair(&self.ctx, asset.cash()).await?;
        price_band::read(&self.ctx, &self.symbols, asset).await
    }

    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        transfers::withdraw(&self.ctx, req).await
    }

    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        transfers::withdrawal_status(&self.ctx, venue_ref).await
    }

    /// Решение 231: итог ордера с неизвестным исходом — resolve.rs.
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        resolve::trade(&self.ctx, req, p).await
    }

    /// Решение 231 (дополнение 08.11): вывод с неизвестным исходом — совпадение «ровно одна запись», resolve.rs.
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

    /// Решение 226: делистинги — метка stTag спот-пар GET /v5/market/instruments-info + анонсы delistings / Spot (delist.rs, delist_ann.rs).
    async fn delistings(&self) -> GatewayResult<crate::core::types::Delistings> {
        delist::delistings(&self.ctx, &self.symbols).await
    }

    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        account::balances(&self.ctx).await
    }

    /// Решение 113: у Bybit есть запрос баланса одной монеты (wallet-balance&coin=).
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        account::balance(&self.ctx, asset).await
    }

    /// Решение 166: удержание вывода — доступно минус «можно вывести» по счетам вывода, withdrawable.rs.
    async fn withdraw_hold(&self, quote: &str) -> GatewayResult<crate::core::types::WithdrawHold> {
        withdrawable::withdraw_hold(&self.ctx, quote).await
    }

    /// Решение 528: готовность вывода — withdrawableAmount счетов вывода (только чтение), withdraw_ready.rs.
    async fn withdraw_ready(
        &self,
        asset: &crate::core::types::Asset,
        amount: Decimal,
        wait: std::time::Duration,
    ) -> GatewayResult<crate::core::types::WithdrawReady> {
        withdraw_ready::wait(&self.ctx, asset, amount, wait).await
    }

    /// Решение 144: все счета Bybit (UNIFIED, FUND, прочие из Asset Overview) — all_balances.rs, только чтение.
    async fn account_balances(&self) -> GatewayResult<Vec<AccountBalances>> {
        all_balances::read(&self.ctx).await
    }

    /// Решение 102 для Bybit: запасной вариант — депозит на FUND → перевод на UNIFIED (venue.deposit_to_spot; по решению
    /// Тиграна 04.11 не задаётся: в кабинете депозит назначен на UNIFIED).
    /// Решение 174: роль счёта панели «Балансы» для кнопки «Продать» — названия те же, что в all_balances_parse.rs: единый торговый (UNIFIED) и «Фонд (Funding)» (FUND); deposit_to_trading — FUND → UNIFIED (fund_move.rs).
    fn account_role(&self, account: &str) -> AccountRole {
        match account {
            a if a == all_balances_parse::UNIFIED => AccountRole::Trading,
            a if a == all_balances_parse::FUND => AccountRole::ToTrading,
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
        fund_move::to_trading(&self.ctx, asset, amount).await
    }

    /// Решение 577: поиск своего внутреннего перевода в истории биржи (fund_lookup.rs).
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
        amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        wallet::withdraw_cost(&self.ctx, &self.nets, asset, network, amount).await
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

    // Решение 125: запись окна — tap.rs (кадры стакана — ws_conn.rs, лента сделок и стакан окна — feed.rs).
    async fn window_tap(
        &self,
        asset: &crate::core::types::Pair,
        sink: crate::gateway::tap::TapSink,
    ) -> GatewayResult<crate::gateway::tap::TapInfo> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        tap::start(&self.ctx, asset, sink)
    }

    async fn window_untap(&self, asset: &crate::core::types::Pair) -> GatewayResult<()> {
        crate::gateway::pair_cash::only_base(ctx::ID, asset.cash())?;
        tap::stop(&self.ctx, asset);
        Ok(())
    }

    fn decode_tap(
        &self,
        stream: crate::gateway::tap::TapStream,
        data: &crate::gateway::tap::TapData,
    ) -> GatewayResult<crate::core::types::TapDecoded> {
        tap::decode(stream, data)
    }

    /// Решение 202 (для всех бирж, Тигран 08.11): свежесть соединений и пар стаканов (ws_conn.rs, gateway/feed_reg.rs).
    /// - scheduled = false: Orderbook (https://bybit-exchange.github.io/docs/v5/websocket/public/orderbook) — «The
    ///   WebSocket will keep pushing delta messages every time the orderbook changes»; повтор снимка без изменений — только
    ///   у уровня 1 («Linear, inverse, spot level 1 data: if 3 seconds have elapsed without a change in the orderbook, a
    ///   snapshot message will be pushed again»); у остальных глубин тишина пары — не смерть;
    /// - per_pair = true: отписка одной темы — {"op":"unsubscribe"} (Connect, «Understanding WebSocket Filters:
    ///   Unsubscription»), см. ws_conn.rs;
    /// - confirm = true (решение 213): book_print.rs — по номеру u только при venue.depth_levels = 1000 (документация
    ///   связывает u REST с u потока 1000 уровней), иначе по содержимому (первые venue.depth_levels уровней ответа
    ///   GET /v5/market/orderbook и стакана в памяти, core/feed_print.rs).
    fn feed_health_for(
        &self,
        pair: Option<(&str, &crate::core::types::Pair)>,
    ) -> Option<crate::gateway::feed_health::FeedHealth> {
        Some(self.books.feed.health_for(false, true, true, pair))
    }

    /// Решение 213: версия стакана пары для подтверждения тихой пары (book_print.rs).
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
