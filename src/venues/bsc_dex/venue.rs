//! Файл: venues/bsc_dex/venue.rs
//! Что делает: адаптер DEX в сети BSC — реализация контракта gateway/contract.rs (функции контракта; общее состояние —
//! parts.rs). Срочность запросов к узлу (решение 61, gateway/urgency.rs): сделка, вывод, сверки перевода и стоимость
//! вывода — Trade; котировка — класс ядра или Quote; остальное — фон.
//! Кто вызывает: main.rs (через mod.rs: создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings.
//! Настройки: docs/SETTINGS.md — «Узел BSC», «DEX», «Отправка транзакций», venue.* и feed.* с областью bsc_dex;
//! exec.via_kyber, exec.dex_best_of (решение 123, «лучший из двух» — best_of/).
//! Решение 132: деньги и адрес кошелька — только у вида на счёт (venue_account.rs); без привязки — отказ (Ctx::bound).
//! Решение 770: ветка «за R» (валюта пары Cash::Token) у методов с ценой, сделкой и предпроверкой продажи — venue_sell_for.rs.
//! t78: продажа выхода сделки целиком или вывод её монеты — налоги кошелька сделки сняты (check/deal_taxes.rs).

use async_trait::async_trait;
use rust_decimal::Decimal;
use tokio::sync::mpsc;

use crate::core::types::{
    Asset, Balance, CoinNetworkInfo, Cost, DexAccountId, DexRoute, PoolDirectory, Quote,
    SendChannelInfo, Side, TradeRequest, TradeResult, Transfer, VenueId, WalletQueue,
    WithdrawRequest,
};
use crate::gateway::contract::{ConnectionCheck, DexFamily, Venue, VenueKind};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::events::MarketEvent;

use super::BscDex;
use super::{
    coins, connection, directory, exec, pools, quote, resolve, resolve_withdraw, send, wallet,
};
use crate::gateway::urgency::{self, Urgency as Class, scope};

#[async_trait]
impl Venue for BscDex {
    fn supports_settlement_withdrawal(&self) -> bool {
        let ctx = &self.p.ctx;
        let (Ok(chain), Ok(ticker)) = (ctx.text("dex.chain"), ctx.text("venue.quote_asset")) else {
            return false;
        };
        !chain.trim().is_empty()
            && !ticker.trim().is_empty()
            && super::node::chain_id::chain_id(ctx).is_ok_and(|id| id != 0)
            && crate::settings::evm_profiles::settlement_contract(
                &ctx.settings,
                ctx.place.id,
                &chain,
                &ticker,
            )
            .is_ok_and(|v| v.is_some())
    }

    async fn check_source_key(&self, source: &str) -> GatewayResult<ConnectionCheck> {
        super::ext_source::check_key(&self.p.ctx, source).await
    }

    fn slot_quote_sources(&self) -> std::collections::BTreeMap<String, Vec<String>> {
        super::fermi::prop_profile::sources(&self.p.ctx)
    }

    async fn source_quote(
        &self,
        source: &str,
        req: crate::gateway::source_quote::Request,
    ) -> GatewayResult<crate::gateway::source_quote::Preview> {
        if let Some(s) = super::ext_source::Source::by_name(source) {
            return super::ext_source::preview(&self.p, s, req).await;
        }
        if source == "tokenlon" {return super::tokenlon::preview(&self.p,req).await;}
        if source == "airswap" {return super::airswap::request(&self.p,req).await;}
        if source=="zeroex" && let Some(terms)=req.firm.as_ref().filter(|v|v.allow_trade) {
            if req.buy_amount_raw.is_some() || terms.maximum_raw.is_some() {return Err(self.p.ctx.err(ErrorCode::NotApplicable,"0x ожидает точный вход"));}
            let bound=self.p.bound(&terms.wallet);
            return super::keyed_price::preview_for(&bound.ctx,source,req,Some(&bound)).await;
        }
        if source == "textile" {
            return super::textile::request(&self.p,req).await;
        }
        if req.buy_amount_raw.is_some() || req.firm.as_ref().is_some_and(|t|t.allow_trade || t.maximum_raw.is_some()) {
            return Err(self.p.ctx.err(ErrorCode::NotApplicable,"Этот источник не принимает условия заявки Textile"));
        }
        super::source_quote::preview(&self.p.ctx, source, req).await
    }

    /// Идентификатор площадки (`bsc_dex`). Ошибок нет.
    fn id(&self) -> VenueId {
        self.p.ctx.venue()
    }

    /// Вид площадки — DEX. Ошибок нет.
    fn kind(&self) -> VenueKind {
        VenueKind::Dex
    }

    /// Решение 352: эпоха котировки DEX (signal_epoch.rs).
    fn signal_epoch(&self, asset: &crate::core::types::Pair) -> Option<String> {
        if matches!(asset.cash(), crate::core::types::Cash::Token(_)) { return None; } // решение 770: отпечаток — про расчётную монету
        if super::rfq_active::by_mode(&self.p, asset, None) { return None; }
        super::signal_epoch::of(&self.p, asset)
    }

    /// Решение 372: строгий верх курса стороны DEX без котировок (quote/bound.rs). Ошибок нет.
    fn rate_bound(&self, asset: &crate::core::types::Pair, side: Side) -> crate::gateway::rate_bound::RateBound {
        if matches!(asset.cash(), crate::core::types::Cash::Token(_)) {
            return crate::gateway::rate_bound::RateBound::na("cash", "Верх курса считается в расчётной монете площадки, а продажа — за другую валюту");
        }
        if super::rfq_active::by_mode(&self.p, asset, Some(side)) {
            return crate::gateway::rate_bound::RateBound::na("rfq", "Индикативные уровни RFQ не доказывают верх цены подписанной котировки");
        }
        super::quote::bound::rate_bound(&self.p, asset, side)
    }

    /// Решение 680: внешних источников у монеты нет — то же правило, что у quote_fills (rfq_active.rs). Ошибок нет.
    fn quote_local(&self, asset: &crate::core::types::Pair, side: Side) -> bool {
        if matches!(asset.cash(), crate::core::types::Cash::Token(_)) { return true; } // решение 770: за R — только свои пулы
        !super::rfq_active::active(&self.p, asset, Some(side))
    }

    /// Решение 132: вид адаптера на кошелёк счёта — venue_account.rs. Ошибки: NotConfigured — нет кошелька.
    fn for_account(&self, account: &DexAccountId) -> GatewayResult<std::sync::Arc<dyn Venue>> {
        self.on_account(account)
    }

    /// «Проверить подключение»: узел HTTP (eth_chainId = dex.evm_chain_id, решение 416; eth_blockNumber), узел WebSocket (newHeads), кошелёк,
    /// eth_simulateV1 — connection.rs (execution-apis src/eth, коммит 16caee27). Ошибок нет: причина — в ответе.
    async fn check_connection(&self) -> GatewayResult<ConnectionCheck> {
        Ok(connection::check(&self.p.ctx).await)
    }

    /// Монеты DEX с достоверными пулами (адрес токена — из пула, сеть BSC) — coins.rs. Ошибки: NotConfigured.
    async fn coin_networks(&self) -> GatewayResult<Vec<CoinNetworkInfo>> {
        coins::networks(&self.p.ctx, &self.p.registry)
    }

    async fn scaled_token_unit(
        &self,
        token: alloy_primitives::Address,
    ) -> GatewayResult<Option<Decimal>> {
        self.settlement_profile(token).await.map(|(_, _, m)| m)
    }

    async fn settlement_profile(
        &self,
        token: alloy_primitives::Address,
    ) -> GatewayResult<(u64, u8, Option<Decimal>)> {
        let block = self.p.heads.fresh(&self.p.ctx)?.number;
        let (decimals, scale) = self.p.scaled_units.read(&self.p.ctx, token, block).await?;
        Ok((block, decimals, scale))
    }

    /// Решение 561: symbol() токенов на свежем блоке — token_symbols.rs (EIP-20, symbol OPTIONAL:
    /// https://eips.ethereum.org/EIPS/eip-20). Ошибки: NotConfigured (dex.verify_batch).
    async fn token_symbols(
        &self,
        tokens: &[alloy_primitives::Address],
    ) -> GatewayResult<Vec<crate::gateway::contract::SymbolRead>> {
        super::token_symbols::read(&self.p.ctx, tokens).await
    }

    async fn confirmed_ui_credit(
        &self,
        asset: &Asset,
        tx_hash: &str,
        raw_credited: Decimal,
    ) -> GatewayResult<Option<Decimal>> {
        self.p.ctx.bound()?;
        Ok(self
            .transfer_display_unit(asset, tx_hash, raw_credited, true)
            .await?
            .map(|(ui, _)| ui))
    }

    async fn transfer_display_unit(
        &self,
        asset: &Asset,
        hash: &str,
        raw: Decimal,
        incoming: bool,
    ) -> GatewayResult<Option<(Decimal, Decimal)>> {
        self.p.ctx.bound()?;
        wallet::scaled_credit::confirmed(&self.p, asset, hash, raw, incoming).await
    }

    /// Подписка на рынок: опрос блоков (решение 57), пулы монет (eth_subscribe logs, execution-apis subscribe.yaml), новые пулы,
    /// циклы проверок; события — в `out` (pools/market.rs). Прежние задачи подписки останавливаются.
    /// Решение 416: перед подпиской — сеть площадки (node/chain_id.rs check_start).
    /// Ошибки: NotConfigured (venue.quote_asset, dex.*, dex.chain, dex.evm_chain_id), BadResponse (узел другой сети), узел.
    async fn subscribe_market(
        &self,
        assets: Vec<crate::core::types::Pair>,
        _loaded: Vec<String>,
        out: mpsc::Sender<MarketEvent>,
    ) -> GatewayResult<()> {
        let assets: Vec<Asset> = assets.iter().map(|p| p.asset().clone()).collect();
        // Решение 132: подписка — только у основного адаптера; вид на счёт рынок не слушает.
        if self.is_bound() {
            return Err(self.p.ctx.err(
                ErrorCode::NotApplicable,
                "подписка на рынок — у адаптера DEX без привязки к кошельку",
            ));
        }
        // Исполнению через KyberSwap (exec.via_kyber) нужен тот же набор монет (адрес USDT и монет) — отдаём его
        // контексту KS. KyberSwap как площадку-цены не подписываем: цены и сигналы идут с bsc_dex.
        self.subs.subscribe(&self.p, assets.clone(), out).await?;
        self.kyber.set_assets(assets);
        Ok(())
    }

    /// Решение 579: прикрепить Площадку DEX (resubscribe.rs place) — канал ядра; cexless — у сети нет живых бирж.
    /// Ошибки: NotApplicable — площадка не жива (этап 2, Н1; ядро повторит на пересборке).
    async fn attach_place(
        &self,
        out: mpsc::Sender<MarketEvent>,
        cexless: bool,
    ) -> GatewayResult<()> {
        self.subs.attach_place(&self.p, out, cexless).await
    }

    /// Решение 579: открепить Площадку DEX (площадка выключена). Ошибок нет.
    async fn detach_place(&self) -> GatewayResult<()> {
        self.subs.detach_place(&self.p).await
    }

    /// Решение 594: котировка после своих идущих продаж других монет — quote/after.rs (только память). Ошибки: NoRoute.
    fn quote_after(&self, q: &Quote, ahead: &[crate::gateway::quote_ahead::AheadSell]) -> GatewayResult<Quote> {
        self.p.quoting().after(q, ahead)
    }

    /// Котировка на объём по пулам (своя математика — quote/, math/). Ошибки: StaleData, CoinNotChecked / CoinCheckFailed, NoRoute, NotConfigured, узел.
    async fn quote(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        // Решение 770: продажа за валюту возврата R — venue_sell_for.rs, только свои пулы.
        if let Some(q) = super::venue_sell_for::quoting(&self.p, asset.cash(), side)? {
            return scope(urgency::is_set().unwrap_or(Class::Quote), q.quote(asset, side, qty)).await;
        }
        if super::quote::vista_pricing::cash_market(&self.p) {
            return scope(
                urgency::is_set().unwrap_or(Class::Quote),
                self.p.quoting().quote(asset, side, qty),
            )
            .await;
        }
        let ordinary = async {
            let baseline = async {
                // Решение 95: финальная котировка расчёта кандидата (ядро пересчитывает найденный оптимум) при exec.via_kyber —
                // цена KyberSwap, того, кто исполнит обмен; по ней ядро решает «торговать или нет». У KyberSwap нет маршрута
                // (пул, которого он не знает) — наша котировка: исполнит наш собственный сборщик (откат в trade()).
                if crate::gateway::quote_stage::is_final()
                    && self.p.ctx.flag("exec.via_kyber").unwrap_or(false)
                {
                    // Решение 123: «лучший из двух» — KyberSwap и своя параллельно, берётся лучшая (best_of/quote.rs).
                    if super::best_of::enabled(&self.p.ctx) {
                        return super::best_of::quote::quote(&self.p, &self.kyber, asset, side, qty)
                            .await;
                    }
                    match crate::venues::kyberswap::quote::quote(&self.kyber, asset, side, qty).await {
                        Err(e) if e.code == ErrorCode::NoRoute => {}
                        Err(e) => return Err(e),
                        Ok(mut q) => {
                            // Котировка от имени площадки bsc_dex: ядро сверяет площадку стороны.
                            q.venue = self.p.ctx.venue();
                            return Ok(q);
                        }
                    }
                }
                // Котировка: ядро на пути сделки ставит Trade (расчёт кандидата, предпроверка); иначе — Quote (живой экран,
                // ниже проб налогов, выше фона).
                let class = urgency::is_set().unwrap_or(Class::Quote);
                scope(class, self.p.quoting().quote(asset, side, qty)).await
            }
            .await;
            let baseline =
                super::hashflow::routing::consider(&self.p, asset, side, qty, baseline).await;
            let baseline=super::native_rfq::routing::consider(&self.p,asset,side,qty,baseline).await;
            let baseline=super::raindex::routing::consider(&self.p,asset,side,qty,baseline).await;
            let baseline=super::epsilon::routing::consider(&self.p,asset,side,qty,baseline).await;
            let baseline=super::ext_source::consider_signed(&self.p,asset,side,qty,baseline).await;
            let baseline=super::airswap::routing::consider(&self.p,asset,side,qty,baseline).await;
            let baseline=if self.p.zeroex.has(asset){
                Box::pin(super::zeroex::routing::consider(&self.p,asset,side,qty,baseline)).await
            }else{baseline};
            let baseline=super::textile::routing::consider(&self.p,asset,side,qty,baseline).await;
            let baseline=super::gladius::routing::consider(&self.p,asset,side,qty,baseline).await;
            let baseline=super::ext_source::consider_orders(&self.p,asset,side,qty,baseline).await;
            let baseline=super::ryze::routing::consider(&self.p,asset,side,qty,baseline).await;
            let baseline = super::fermi::routing::consider(&self.p, asset, side, qty, baseline).await;
            super::hanji::routing::consider(&self.p, asset, side, qty, baseline).await
        };
        Box::pin(super::tokenlon::routing::compete(&self.p, asset, side, qty, Box::pin(ordinary))).await
    }

    /// Решение 642: котировка и доля глубины подбора — с памятью (quote/size_memory/mod.rs); все прочие пути — quote, quote_fills.
    async fn quote_for_size(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Quote> {
        // Решение 770: память подбора — про расчётную монету площадки.
        if matches!(asset.cash(), crate::core::types::Cash::Token(_)) { return self.quote(asset, side, qty).await; }
        super::quote::size_memory::quote(self, asset, side, qty).await
    }
    async fn quote_fills_for_size(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Decimal> {
        if matches!(asset.cash(), crate::core::types::Cash::Token(_)) { return self.quote_fills(asset, side, qty).await; }
        super::quote::size_memory::fills(self, asset, side, qty).await
    }

    /// Решение 250: исполнимость объёма (доля глубины h) — quote/fills.rs: хватает прямого пути одного пула — ответ сразу,
    /// иначе полная котировка, как quote; финальная через KyberSwap (решение 95) — как quote. Ошибки: как у quote.
    async fn quote_fills(&self, asset: &crate::core::types::Pair, side: Side, qty: Decimal) -> GatewayResult<Decimal> {
        if let Some(q) = super::venue_sell_for::quoting(&self.p, asset.cash(), side)? {
            return scope(urgency::is_set().unwrap_or(Class::Quote), q.fills(asset, side, qty)).await;
        }
        if super::quote::vista_pricing::cash_market(&self.p) {
            return self.quote(asset, side, qty).await.map(|q| q.fillable_qty);
        }
        if super::rfq_active::active(&self.p, asset, Some(side))
            || (crate::gateway::quote_stage::is_final()
                && self.p.ctx.flag("exec.via_kyber").unwrap_or(false))
        {
            return self.quote(asset, side, qty).await.map(|q| q.fillable_qty);
        }
        let class = urgency::is_set().unwrap_or(Class::Quote);
        scope(class, self.p.quoting().fills(asset, side, qty)).await
    }

    /// Решение 344 (задача t159, ревью Б4): изломы кривых пулов маршрута по объёму монеты стороны — quote/breaks.rs (только
    /// память реестра). Ошибки: NoRoute (нет адреса монеты), NotConfigured (тикер USDT), узел (decimals).
    async fn quote_breaks(
        &self,
        asset: &crate::core::types::Pair,
        side: Side,
        route: &DexRoute,
        max_qty: Decimal,
        limit: u32,
    ) -> GatewayResult<Vec<Decimal>> {
        if let Some(q) = super::venue_sell_for::quoting(&self.p, asset.cash(), side)? {
            return super::quote::breaks::breaks(&q, asset, side, route, max_qty, limit).await;
        }
        let q = self.p.quoting();
        let mut extra = super::hanji::routing::breaks(&self.p, asset, side, max_qty);
        extra.extend(self.p.ryze.breaks(&self.p,asset,side,max_qty));
        extra.extend(super::tokenlon::routing::breaks(&self.p, asset, side, max_qty));
        extra.extend(super::native_rfq::routing::breaks(&self.p, asset, side, max_qty));
        extra.extend(super::raindex::routing::breaks(&self.p,asset,side,max_qty));
        extra.extend(super::fermi::routing::breaks(&self.p, asset, side, max_qty));
        extra.extend(super::ext_source::breaks(&self.p, asset, side, max_qty));
        extra.extend(self.p.airswap.breaks(&self.p,asset,side,max_qty));
        extra.extend(self.p.zeroex.breaks(&self.p,asset,side,max_qty));
        extra.extend(self.p.textile.breaks(&self.p,asset,side,max_qty));
        extra.extend(super::hashflow::routing::breaks(
            &self.p, asset, side, max_qty,
        ));
        extra.extend(super::gladius::routing::breaks(&self.p, asset, side, max_qty));
        if extra.is_empty() {
            return super::quote::breaks::breaks(&q, asset, side, route, max_qty, limit).await;
        }
        let mut points = if super::ext_source::route::external(route.mode) {
            vec![]
        } else {
            super::quote::breaks::breaks(&q, asset, side, route, max_qty, limit).await?
        };
        points.extend(extra);
        points.sort_unstable();
        points.dedup();
        points.truncate(limit as usize);
        Ok(points)
    }

    /// Решение 217: снимок котировки на момент решения — `Arc` записей пулов, разрешения, блок (frozen.rs). Только
    /// память. Ошибки: StaleData (блок, лента событий), NotConfigured (тикер USDT), NoRoute (нет адреса монеты).
    async fn quote_snapshot(
        &self,
        asset: &crate::core::types::Pair,
        side: Side,
    ) -> GatewayResult<crate::gateway::frozen::QuoteSnapshot> {
        let sold = super::venue_sell_for::quoting(&self.p, asset.cash(), side)?;
        Ok(std::sync::Arc::new(super::frozen::take(
            sold.unwrap_or_else(|| self.p.quoting()),
            asset,
            side,
        )?))
    }

    /// Обмен через Universal Router своей DEX (прямой) или PancakeSwap Infinity (умный) — exec/trade.rs; источники —
    /// research/flow/bsc_dex.md, раздел 5, bsc_smart_router.md. Ошибки: см. exec/trade.rs (с фактом транзакции).
    async fn trade(&self, req: TradeRequest) -> GatewayResult<TradeResult> {
        if let Some(q) = super::venue_sell_for::quoting(&self.p, &req.cash, req.side)? {
            return Box::pin(super::venue_sell_for::trade(&self.p, &q, req)).await;
        }
        let asked = req.clone();
        // Решение 222: монета сделки — по изменению баланса кошелька на блоке свопа (все пути исполнения ниже).
        // Держим крупную future сделки в куче на время действия контекста чаевых.
        let r = super::send::legacy_tip::scope(&asked, Box::pin(self.trade_logs(req))).await;
        let fact = exec::balance_fact::apply(&self.p.ctx, &self.p.tokens, r);
        // Решение 231: «исход неизвестен» с фактом транзакции — «чем найти» (хеш, nonce) для ядра (resolve.rs).
        let r = scope(Class::Trade, fact).await.map_err(resolve::attach);
        // t78: продажа выхода сделки исполнилась целиком — её налоги кошелька сделки больше не нужны (deal_taxes.rs).
        self.p.checks.forget_after_sale(&asked, &r);
        match r {
            Ok(t) => super::hashflow::record(&self.p, t).await,
            Err(e) => Err(super::hashflow::failed(&self.p, &asked, e).await),
        }
    }

    /// Перевод монеты из кошелька на адрес (ERC-20 transfer, EIP-20) — wallet/transfer.rs.
    /// Ошибки: InvalidAddress, NotConfigured, каналы, TxNotIncluded / WithdrawRejected (с фактом транзакции).
    async fn withdraw(&self, req: WithdrawRequest) -> GatewayResult<Transfer> {
        self.p.ctx.bound()?;
        super::ext_source::trade::spare(&self.p, &req.asset, req.amount).await?;
        let env = self.p.env();
        let asked = req.clone();
        let r = scope(
            Class::Trade,
            wallet::transfer::withdraw(&env, &self.p.tokens, &self.p.nonces, req),
        )
        .await
        .map_err(resolve::attach);
        // t78: монета сделки ушла с кошелька — её налоги кошелька сделки больше не нужны (deal_taxes.rs).
        self.p.checks.forget_after_withdraw(&asked, &r);
        r
    }

    /// Статус перевода из кошелька по квитанции (execution-apis transaction.yaml#L127-L165) — wallet/transfer_status.rs.
    /// Ошибки: узел, хеш не 32 байта, BadResponse.
    async fn withdrawal_status(&self, venue_ref: &str) -> GatewayResult<Transfer> {
        self.p.ctx.bound()?;
        let w = wallet::signer::address(&self.p.ctx)?;
        let work =
            wallet::transfer_status::withdrawal_status(&self.p.ctx, &self.p.tokens, venue_ref, w);
        scope(Class::Trade, work).await
    }

    /// Решение 231: своп с неизвестным исходом — квитанция по хешу; очередь кошелька снимается, итог свопа — по
    /// контексту разбора из «чем найти» (resolve.rs, exec/swap_rebuild.rs; нет контекста — человек); монета сделки — по
    /// балансу кошелька на блоке свопа (решение 222, как у trade).
    async fn resolve_trade(
        &self,
        req: TradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<TradeResult>> {
        self.p.ctx.bound()?;
        if super::venue_sell_for::is(&self.p, &req.cash) {
            return Box::pin(super::venue_sell_for::resolve(&self.p, req, p)).await;
        }
        let work = async {
            let resolved = match resolve::trade(&self.p, req.clone(), p).await {
                Ok(r) => r,
                Err(e) => return Err(super::hashflow::failed(&self.p, &req, e).await),
            };
            match resolved {
                Some(t) => {
                    let t = exec::balance_fact::apply(&self.p.ctx, &self.p.tokens, Ok(t)).await?;
                    super::hashflow::record(&self.p, t).await.map(Some)
                }
                None => Ok(None),
            }
        };
        scope(Class::Trade, work).await
    }

    /// Решение 231: перевод из кошелька с неизвестным исходом — квитанция по хешу; хеши отмен известны — и их квитанции
    /// и nonce кошелька (resolve_withdraw.rs).
    async fn resolve_withdraw(
        &self,
        req: WithdrawRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<Transfer>> {
        self.p.ctx.bound()?;
        scope(Class::Trade, resolve_withdraw::withdraw(&self.p, req, p)).await
    }

    /// Адрес кошелька; заодно регистрирует ожидаемое поступление монеты (после конца идущего обмена с ней на выходе) —
    /// wallet/inflows.rs. Ошибки: ключ кошелька, NotConfigured (у монеты нет адреса в BSC).
    async fn deposit_address(&self, asset: &Asset, _network: &str) -> GatewayResult<String> {
        // Решение 132: адрес депозита — кошелька счёта сделки; без счёта не отдаётся (монеты не уйдут не туда).
        self.p.ctx.bound()?;
        let w = wallet::signer::address(&self.p.ctx)?;
        let token = wallet::transfer::token(&self.p.ctx, asset)?;
        self.p.inflows.expect(token).await;
        Ok(w.to_string())
    }

    /// Статус зачисления; любое завершение снимает ожидаемое поступление — wallet/deposit.rs.
    async fn deposit_status(&self, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
        self.p.ctx.bound()?;
        scope(
            Class::Trade,
            wallet::deposit::status(&self.p, asset, tx_hash),
        )
        .await
    }

    fn needs_deposit_claim(&self, asset: &Asset) -> bool {
        !super::exec::native::is_native(&self.p.ctx, asset)
    }

    async fn deposit_status_for(
        &self,
        asset: &Asset,
        tx: &str,
        claim: &crate::gateway::contract::DepositClaim,
        event_amount: Option<Decimal>,
    ) -> GatewayResult<Transfer> {
        self.p.ctx.bound()?;
        scope(
            Class::Trade,
            wallet::deposit::status_for(&self.p, asset, tx, Some(claim), event_amount),
        )
        .await
    }

    /// Вывод на кошелёк не состоялся — ожидание поступления снято (wallet/deposit.rs). Ошибок нет.
    async fn deposit_abandoned(&self, asset: &Asset) -> GatewayResult<()> {
        self.p.ctx.bound()?;
        wallet::deposit::abandoned(&self.p, asset).await;
        Ok(())
    }

    /// Адрес кошелька счёта (решение 132) — wallet/signer.rs; только у вида на счёт. Ошибки: счёт не выбран, ключ.
    fn settlement_account(&self) -> GatewayResult<String> {
        self.p.ctx.bound()?;
        Ok(wallet::signer::address(&self.p.ctx)?.to_string())
    }
    async fn wallet_address(&self) -> GatewayResult<String> {
        self.p.ctx.bound()?;
        Ok(wallet::signer::address(&self.p.ctx)?.to_string())
    }

    /// Решение 622: снять и перечитать пулы, прочитанные под чужим адресом (resubscribe_reread.rs). Ошибок нет.
    async fn wallet_address_moved(&self) {
        self.subs.reread(&self.p).await;
    }

    /// Очередь транзакций кошелька (wallet/nonce.rs). Ошибок нет.
    async fn wallet_queue(&self) -> GatewayResult<WalletQueue> {
        self.p.ctx.bound()?;
        Ok(wallet::deposit::queue(&self.p).await)
    }

    /// «Снять очередь после ручной проверки» — wallet/deposit.rs. Ошибки: NotApplicable — очередь не остановлена.
    /// Решение 497 (S1): запрос и «чем найти» сделки — ордер Tristero или строка попыток кошелька (exec/restart_row.rs).
    /// Внутренний контракт (документации площадки нет).
    async fn pending_for(&self, deal: &str) -> GatewayResult<Option<(TradeRequest, crate::gateway::pending::PendingRef)>> {
        self.p.ctx.bound()?;
        super::ext_source::trade::pending(&self.p, deal).await
    }

    /// Решение 770, П7.3: уходы токена с кошелька — wallet/left.rs. Документы — там же.
    async fn left_wallet(&self, asset: &Asset, ask: &crate::gateway::left_wallet::LeftAsk) -> GatewayResult<crate::gateway::left_wallet::LeftWallet> {
        self.p.ctx.bound()?;
        let token = asset.contract.ok_or_else(|| self.p.ctx.err(ErrorCode::NotApplicable, format!("у {} нет адреса токена", asset.ticker)))?;
        wallet::left::left(&self.p, token, ask).await
    }

    /// Решение 497 (M1, Р16.1): знак человека на повторный вопрос «Продать?» — трекеру транзакции с этим nonce
    /// (wallet/queue_stall.rs answer); вопроса нет — «уже разрешилось». Документации площадки нет: внутренний контракт.
    async fn manual_gas(&self, nonce: u64, yes: bool) -> GatewayResult<String> {
        self.p.ctx.bound()?;
        if wallet::queue_stall::answer(self.p.nonces.queue_ref().stall(), nonce, yes) {
            Ok(if yes { "Принято: продажа по цене газа на момент подачи".into() } else { "Не продано: потолок газа сохранён.".into() })
        } else {
            Err(self.p.ctx.err(ErrorCode::NotApplicable, "Уже разрешилось: вопроса о газе по этому nonce нет"))
        }
    }

    async fn release_wallet_queue(&self, by: &str, pending_ok: bool) -> GatewayResult<WalletQueue> {
        self.p.ctx.bound()?;
        scope(
            Class::Trade,
            wallet::deposit::release(&self.p, by, pending_ok),
        )
        .await
    }

    /// Решение 437 (3): доля прибыли на чаевые сделок DEX ↔ DEX площадки — exec/tip_state.rs. Ошибки: NotApplicable
    /// — площадка не dex.gas_mode = eip1559_l1 (ревью 437, п. 6).
    async fn tip_share(&self) -> GatewayResult<crate::core::types::TipShare> {
        exec::tip_state::view(&self.p.ctx).await
    }

    /// Решение 437 (3): «Сбросить долю чаевых» к минимуму — exec/tip_state.rs. Ошибки: NotApplicable (не eip1559_l1).
    async fn reset_tip_share(&self, by: &str) -> GatewayResult<crate::core::types::TipShare> {
        exec::tip_state::reset(&self.p.ctx, by).await
    }

    /// Решение 439: статистика условия пулов площадки — exec/pool_cond_stat.rs. Ошибки: NotApplicable (не eip1559_l1).
    async fn pool_cond_stat(&self) -> GatewayResult<crate::core::types::PoolCondStat> {
        exec::pool_cond_stat::view(&self.p.ctx).await
    }

    /// Решение 439: «Сбросить статистику» условия пулов — exec/pool_cond_stat.rs. Ошибки: NotApplicable.
    async fn reset_pool_cond_stat(
        &self,
        by: &str,
    ) -> GatewayResult<crate::core::types::PoolCondStat> {
        exec::pool_cond_stat::reset(&self.p.ctx, by).await
    }

    /// Балансы кошелька: BNB (eth_getBalance) и известные токены (balanceOf, EIP-20) — wallet/balances.rs. Ошибки: узел, ключ.
    async fn balances(&self) -> GatewayResult<Vec<Balance>> {
        self.p.ctx.bound()?;
        wallet::balances::all(&self.p.ctx, &self.p.tokens).await
    }

    /// Баланс одного актива: 1–2 запроса к узлу вместо запроса по каждому токену (решение 113) — wallet/balances.rs.
    /// Ошибки: ключ кошелька, узел.
    async fn balance(&self, asset: &str) -> GatewayResult<Option<Balance>> {
        self.p.ctx.bound()?;
        wallet::balances::single(&self.p.ctx, &self.p.tokens, asset).await
    }

    /// Решение 579 (этап 3, Р6): баланс DEX ↔ DEX по адресу монеты — venue_cycle_balance.rs. Ошибки: ключ, узел.
    async fn cycle_balance(&self, key: &str) -> GatewayResult<Option<Balance>> {
        self.cycle_balance_of(key).await
    }

    /// Стоимость перевода: газ (пробный перевод × цена газа) и налог на перевод — wallet/transfer.rs.
    /// Ошибки: CoinNotChecked / CoinCheckFailed, узел.
    async fn withdraw_cost(
        &self,
        asset: &Asset,
        network: &str,
        amount: Decimal,
    ) -> GatewayResult<Vec<Cost>> {
        let env = self.p.env();
        scope(
            Class::Trade,
            wallet::transfer::cost(&env, &self.p.checks, asset, network, amount),
        )
        .await
    }

    /// Кнопка «Перепроверить»: налоги, крючки и сверка с квотером — только этих монет (check/recheck.rs; итоги —
    /// события CoinCheck / PoolCheck). Ошибок нет.
    async fn recheck_coins(&self, assets: Vec<Asset>) -> GatewayResult<()> {
        // Решение 211: монета — адрес контракта (у монеты без адреса пулов на DEX нет — проверять нечего).
        let coins: Vec<alloy_primitives::Address> =
            assets.into_iter().filter_map(|a| a.contract).collect();
        self.p.wake.coins(&coins);
        Ok(())
    }

    /// DEX с видом пулов из таблицы сопоставления (id области «DEX» = id DEX индексатора) — pools/families.rs; решение
    /// 128 — плюс DEX из справочника пулов и id с уже заданными настройками (вид None) — pools/dex_ids.rs. Ошибок нет.
    async fn dex_families(&self) -> GatewayResult<Vec<DexFamily>> {
        Ok(pools::families::for_ui(&self.p.ctx))
    }

    /// Решение 308: состояние фонового владельца графа маршрутов для экрана «Площадки» — pools/graph_stats.rs. Ошибок нет.
    async fn dex_graph_state(&self) -> GatewayResult<crate::core::types::DexGraphState> {
        Ok(pools::graph_stats::view(&self.p.ctx, &self.p.screen().0)) // Решение 579 (cc 12): в П — вселенная.
    }

    /// Решение 308: полная пересборка графа маршрутов со сверкой по команде (кнопка «Пересобрать граф», REST) — действующий
    /// снимок работает до замены. Ошибки: NotConfigured — dex.graph_background не «да»; VenueNotConnected — DEX не
    /// подписан на рынок (фонового владельца нет).
    async fn dex_graph_rebuild(&self, by: &str) -> GatewayResult<()> {
        // Решение 579 (cc 12): в П — граф вселенной (venue_screen.rs).
        if self.p.place.is_p() {
            return self.p.graph_rebuild_place(by);
        }
        self.graph_rebuild(by) // Решение 579, этап 3: тело дословно — venue_graph.rs (Н9).
    }

    /// Справочник пулов от индексатора (решение 58) — directory/. Ошибок нет: нет данных — пустые списки и причина.
    async fn pool_directory(&self) -> GatewayResult<PoolDirectory> {
        Ok(directory::snapshot(&self.p.ctx))
    }

    /// Пулы для экрана «Монеты» (решение 73) — pools/depth_facts.rs. Ошибки: USDT не известен, узел.
    async fn pool_depths(&self) -> GatewayResult<Vec<crate::core::types::PoolDepth>> {
        let (p, s) = (&self.p, self.p.screen()); // Решение 579 (cc 12): в П — вселенная (venue_screen.rs).
        pools::depth_facts::all(&p.ctx, &s.0, &s.1, &s.2, None).await
    }

    /// Только перечисленные пулы (решение 74: пулы маршрута в карточке сигнала) — pools/depth_facts.rs.
    /// Ошибки: USDT не известен, узел.
    async fn pool_depths_of(
        &self,
        pools: &[crate::core::types::PoolRef],
    ) -> GatewayResult<Vec<crate::core::types::PoolDepth>> {
        let (p, s) = (&self.p, self.p.screen()); // Решение 579 (cc 12): в П — вселенная (venue_screen.rs).
        pools::depth_facts::all(&p.ctx, &s.0, &s.1, &s.2, Some(pools)).await
    }

    /// Решение 563: запуск службы вселенной пулов DEX ↔ DEX площадки (venue_universe.rs). Ошибок нет.
    async fn dex_universe(&self, kick: std::sync::Arc<tokio::sync::Notify>) -> GatewayResult<()> {
        self.universe_start(kick)
    }

    /// Решение 701: вселенная без рынка бирж (Parts.alone, решение 693). Ошибок нет.
    fn cycles_on_own_pools(&self) -> bool {
        self.p.alone
    }

    /// Решение 563 (этап 7): состояние вселенной для экрана (venue_universe.rs). Ошибок нет.
    async fn dex_universe_state(&self) -> GatewayResult<serde_json::Value> {
        Ok(self.universe_state())
    }

    /// Решение 579, этап 4 (К-1): приёмка кредитора для версии заёмщика кошелька (exec/flash/proven.rs). Ошибок нет.
    fn lender_refusal(&self, lender: &str) -> Option<String> {
        exec::flash::proven::refusal(&self.p.ctx, lender)
    }

    /// Решение 566 (суд С-7-1, Б2): «Проверить подключение» кредиторов (venue_lenders.rs). Ошибки: как lenders_check.
    async fn check_lenders(&self) -> GatewayResult<Vec<ConnectionCheck>> {
        self.lenders_check().await
    }

    /// Сигналы циклов DEX ↔ DEX (решение 85, фаза сигнала): поиск циклов (quote/cycle_scan.rs) и перевод в read-тип ядра
    /// (quote/cycle_view.rs). Направление за dex_dex.enabled; выключено — пусто (газ не трогаем). Только read-поверхность:
    /// сделок не запускает (их ведёт ядро, решение 124). Ошибки: StaleData (нет свежего блока), NotConfigured (настройки цикла), узел.
    async fn dex_cycles(&self) -> GatewayResult<Vec<crate::core::types::DexCycle>> {
        // Этап 5 (решение 564): вселенная создана — проход по её графу (venue_scan.rs); иначе — прежний путь ниже.
        if let Some(r) = self.uni_cycles().await {
            return r;
        }
        let q = self.p.quoting();
        if !quote::cycle_scan::enabled(&q.ctx) {
            return Ok(Vec::new());
        }
        // Цена газа — как при котировке и отправке: eth_gasPrice с надбавкой, не ниже минимума готовых каналов.
        let fees = q.gas.for_quote(&q.ctx, &q.heads).await?;
        let gas = fees
            .wei(&q.ctx, &q.heads)
            .await?
            .max(send::planned_floor(&q.ctx)?);
        // Решение 131: поиск циклов — счёт CPU, вне рабочих потоков tokio (quote/cpu.rs).
        // Ревью 273: пулы Solidly с пределом цены газа фабрики ниже этой цены — не в циклы (quote/select.rs plan_gas).
        let mut qc = q.clone();
        qc.gas = fees;
        qc.plan_gas = Some(gas);
        // Решение 301 (дополнение — стек): работа — в кучу (quote/cpu.rs run принимает только Pin<Box<F>>).
        let found = quote::cpu::run(
            &q.ctx,
            Box::pin(async move { quote::cycle_scan::scan(&qc, gas).await }),
        )
        .await;
        // Решение 385: нарушения контроля отсева циклов — в журнал и Telegram (quote/cycle_audit.rs), и при сбое поиска.
        quote::cycle_audit::flush(&q.ctx, &self.p.stats).await;
        let signals = found?;
        let venue = self.id();
        Ok(signals
            .iter()
            .map(|s| quote::cycle_view::to_dex_cycle(&venue, s))
            .collect())
    }

    /// Решение 404: итог последнего прохода поиска циклов по базовым монетам (quote/cycle_tally.rs). Ошибок нет.
    fn dex_cycle_tally(&self) -> Vec<(String, serde_json::Value)> {
        quote::cycle_tally::last(&self.id().0)
    }

    /// «Сухая сделка DEX» (решение 121, C4): сборка своим сборщиком как для сделки и eth_simulateV1 от кошелька —
    /// exec/dry_swap.rs. Ничего не отправляет, nonce не занимает. Ошибок нет: отказ — причиной в итоге.
    async fn dex_dry_swap(
        &self,
        asset: Asset,
        side: Side,
        usdt: Decimal,
    ) -> GatewayResult<crate::core::types::DexDrySwap> {
        let q = self.p.quoting();
        // Класс Check (решение 61): ниже пути сделки, выше котировок живого экрана и фона.
        let mode = exec::executor::dry::DryMode::AsTrade;
        Ok(scope(
            Class::Check,
            exec::dry_swap::run(&q, asset, side, usdt, mode),
        )
        .await)
    }

    fn warm_presell(&self, asset: &crate::core::types::Pair) -> Option<Box<dyn Send + Sync>> {
        exec::presell_warm::candidate(&self.p, asset)
    }

    /// Решение 234: симуляция продажи до покупки — тем путём, кошельком счёта и минимумом, что у настоящей продажи
    /// (exec/presell.rs). Класс — как у котировки ядра (предпроверка сделки), иначе Check. Ничего не отправляет.
    /// Ошибки: см. exec/presell.rs.
    async fn dex_presell(
        &self,
        req: &TradeRequest,
    ) -> GatewayResult<crate::core::types::PresellOutcome> {
        // Решение 770: продажа за R проверяется тем же окружением, которым пойдёт.
        let sold = super::venue_sell_for::quoting(&self.p, &req.cash, req.side)?;
        if sold.is_some() {
            super::venue_sell_for::own(&self.p, req)?;
        }
        let q = sold.unwrap_or_else(|| self.p.quoting());
        let class = urgency::is_set().unwrap_or(Class::Check);
        scope(class, exec::presell::run(&q, req.clone())).await
    }

    /// Решение 476: разрешения (approve) продажи заранее, пока монета идёт на кошелёк сделки — exec/preapprove.rs (сборка
    /// плана как у исполнения, wallet/approve.rs lacking, отправка exec/swap_send.rs send_approvals). Ошибки: как у run.
    /// Ревью t238: путь исполнения продажи не свой сборщик (exec.via_kyber: KyberSwap / «лучший из двух»,
    /// trade_path.rs — как в trade_logs) — разрешение получит другой: NotApplicable с причиной.
    async fn dex_preapprove(
        &self,
        req: &TradeRequest,
        horizon_s: u64,
    ) -> GatewayResult<Option<Decimal>> {
        if matches!(
            req.route.as_ref().map(|r| r.mode),
            Some(
                crate::core::types::RouteMode::Rfq(_)
                    | crate::core::types::RouteMode::ZeroEx(_)
                    | crate::core::types::RouteMode::Raindex(Some(_))
                    | crate::core::types::RouteMode::NativeRfqSettlement(Some(_)) | crate::core::types::RouteMode::RaindexSettlement(Some(_))
                    | crate::core::types::RouteMode::Orderbook(_)
                    | crate::core::types::RouteMode::Slot(_)
                    | crate::core::types::RouteMode::PropSettlementSlot(Some(_))
            )
        ) {
            return Err(self.p.ctx.err(
                ErrorCode::NotApplicable,
                "Внешний исполнитель требует ранее выданное разрешение кошелька",
            ));
        }
        // Решение 770: продажа за другую валюту — всегда своим сборщиком.
        let sold = super::venue_sell_for::quoting(&self.p, &req.cash, req.side)?;
        let via_kyber = sold.is_none() && self.p.ctx.flag("exec.via_kyber").unwrap_or(false);
        let path = super::trade_path::of(req, via_kyber, super::best_of::enabled(&self.p.ctx));
        if path != super::trade_path::Path::Own {
            let why = "продажа не своим сборщиком (exec.via_kyber) — разрешение получит другой";
            return Err(self.p.ctx.err(ErrorCode::NotApplicable, why));
        }
        let (q, env) = (sold.unwrap_or_else(|| self.p.quoting()), self.p.env());
        let run = exec::preapprove::run(&q, &env, &self.p.nonces, req.clone(), horizon_s);
        scope(Class::Trade, run).await
    }

    /// «Сухая сделка DEX» через исполнитель ArbExecutor с подставленным в симуляцию кодом (решение 122, часть X) —
    /// проверка исполнителя на живой сети до развёртывания. Ничего не отправляет. Ошибок нет: отказ — причиной в итоге.
    async fn dex_dry_swap_executor(
        &self,
        asset: Asset,
        side: Side,
        usdt: Decimal,
    ) -> GatewayResult<crate::core::types::DexDrySwap> {
        let q = self.p.quoting();
        let mode = exec::executor::dry::DryMode::Executor;
        Ok(scope(
            Class::Check,
            exec::dry_swap::run(&q, asset, side, usdt, mode),
        )
        .await)
    }

    /// Расчёт цикла DEX ↔ DEX на вход (решение 124): ноги по памяти реестра (quote/cycle_legs.rs), курсы и затраты —
    /// quote/cycle_cost.rs; with_wallet — ещё баланс базовой у кошелька. Ошибки: NoRoute, NotConfigured, узел.
    async fn dex_cycle_quote(
        &self,
        cycle: &crate::core::types::DexCycle,
        input: Decimal,
        with_wallet: bool,
    ) -> GatewayResult<crate::core::types::CycleQuote> {
        // Баланс базовой — кошелька счёта циклов (решение 132).
        if with_wallet {
            self.p.ctx.bound()?;
        }
        // Этап 2б: вселенная (universe_link.rs), иначе как было; решение 579 (Р3): в П без вселенной — причина.
        let q = self.p.cycle_q()?;
        // Решение 336: точки подбора объёма ядра считаются параллельно (gateway/calc_share.rs par) — расчёт цикла
        // уходит в поток счёта (quote/cpu.rs), иначе одновременные точки шли бы одним рабочим потоком. Иначе — как раньше.
        if crate::gateway::calc_share::current().is_some_and(|s| s.par()) {
            let ctx = q.ctx.clone();
            let cycle = cycle.clone();
            let run = async move {
                let legs = quote::cycle_legs::now(&q, &cycle).await?;
                let r = quote::cycle_cost::rates(&q, cycle.base).await?;
                let cq = quote::cycle_cost::quote(&q, &legs, cycle.base, input, (r, with_wallet, cycle.flash.is_some())).await?;
                quote::cycle_loan::fill(&q, &cycle, &legs, cq).await // Этап 5: займ режима займа (решение 566).
            };
            // Решение 630: ожидание брошено — точка снимается на своём await, место счёта свободно.
            let (_lost, run) = quote::abandon::cancellable(ctx.clone(), Box::pin(run));
            return scope(Class::Quote, quote::cpu::run(&ctx, Box::pin(run))).await;
        }
        let run = async {
            let legs = quote::cycle_legs::now(&q, cycle).await?;
            let r = quote::cycle_cost::rates(&q, cycle.base).await?;
            let cq = quote::cycle_cost::quote(&q, &legs, cycle.base, input, (r, with_wallet, cycle.flash.is_some())).await?;
            quote::cycle_loan::fill(&q, cycle, &legs, cq).await // Этап 5: займ режима займа (решение 566).
        };
        scope(Class::Quote, super::node::kept_read::scope(Box::pin(run))).await
    }

    /// Сделка цикла DEX ↔ DEX (решение 124) — exec/cycle_trade.rs: свежее перечтение, исполнитель или бандл, проба,
    /// одна отправка без повторов. Ошибки: как у сделки DEX.
    async fn dex_cycle_trade(
        &self,
        req: crate::core::types::CycleTradeRequest,
    ) -> GatewayResult<crate::core::types::CycleTradeResult> {
        self.p.ctx.bound()?;
        // Этап 2б: как dex_cycles (universe_link.rs); решение 579 (Р3): в П без вселенной — причина (cycle_parts.rs).
        let (q, env) = (self.p.cycle_q()?, self.p.cycle_env());
        scope(
            Class::Trade,
            super::send::legacy_tip::scope(
                &exec::cycle_steps::trade_request(&self.p.ctx, &req),
                exec::cycle_trade::trade(&q, &env, &self.p.nonces, req),
            ),
        )
        .await
    }

    /// Решение 233 (дополнение, п. 4): цикл DEX ↔ DEX с неизвестным исходом — тем же механизмом, что своп (resolve.rs:
    /// квитанция / бандл — resolve_bundle.rs; очередь кошелька снимается при выясненном исходе), итог цикла — с курсами
    /// сделки из «чем найти» (resolve_cycle.rs). Решение 222 не применяется — как у dex_cycle_trade.
    async fn resolve_cycle(
        &self,
        req: crate::core::types::CycleTradeRequest,
        p: &crate::gateway::pending::PendingRef,
    ) -> GatewayResult<Option<crate::core::types::CycleTradeResult>> {
        self.p.ctx.bound()?;
        // Решение 579 (cc 3, Р4-Б1): в П — голова окружения цикла (cycle_parts.rs resolve_parts), иначе Parts как есть.
        let parts = self.p.resolve_parts();
        scope(Class::Trade, super::resolve_cycle::cycle(&parts, req, p)).await
    }

    /// Сухая сделка цикла (решение 124) — exec/cycle_dry.rs: сборка как у сделки и eth_simulateV1, ничего не уходит.
    /// Ошибки: только решение 579 (Р3) — в П вселенная не идёт; иначе отказ — причиной в итоге.
    async fn dex_dry_cycle(
        &self,
        req: crate::core::types::CycleTradeRequest,
        executor: bool,
    ) -> GatewayResult<crate::core::types::DexDrySwap> {
        // Решение 566: сигнал режима займа — сухая проба вызова flash заёмщика (venue_flash.rs).
        if req.cycle.flash.is_some() {
            return self.dry_flash(req, executor).await;
        }
        // Этап 2б: вселенная (universe_link.rs), иначе как было; решение 579 (Р3): в П без вселенной — причина.
        let q = self.p.cycle_q()?;
        let mode = if executor {
            exec::executor::dry::DryMode::Executor
        } else {
            exec::executor::dry::DryMode::AsTrade
        };
        Ok(scope(Class::Check, exec::cycle_dry::run(&q, req, mode)).await)
    }

    /// Оценка развёртывания исполнителя ArbExecutor (решение 122, часть X): газ, цена, стоимость, будущий адрес — ничего не
    /// отправляет. Ошибки: ключ кошелька, каналы, узел.
    async fn dex_executor_quote(&self) -> GatewayResult<crate::core::types::ExecutorDeployQuote> {
        // Решение 579 (cc 4, Н6): в П и при передаче — путь циклов (venue_executor.rs executor_quote_place); иначе
        // прежнее тело — executor_quote_market (дословно, под сторожем Т8).
        if self.p.place.is_p() || self.p.place.handing() {
            return self.executor_quote_place().await;
        }
        self.executor_quote_market().await
    }

    /// Решение 399: причина запрета развёртывания исполнителя (запись приёмки версии текущей сборки в сети площадки —
    /// решение 461 — не приняла ни одного класса или её нет; exec/executor/deploy_gate.rs). None — разрешено. Ошибок нет.
    fn dex_executor_refusal(&self) -> Option<String> {
        exec::executor::deploy_gate::for_ctx(&self.p.ctx)
    }

    /// Решение 400: классы шага исполнителя v3 и их приёмка по записи симуляции на живых пулах
    /// (exec/executor/live_proof.rs); решение 401 — сводка пробы пулов через исполнитель кошелька окружения
    /// (exec/executor/pass_view.rs). Ошибок нет.
    fn dex_executor_classes(&self) -> Vec<crate::core::types::ExecutorClassProof> {
        // Решение 579, этап 4 (cc 12): в П — пулы вселенной (venue_screen.rs); иначе прежнее тело (venue_executor.rs).
        if self.p.place.is_p() {
            self.p.executor_classes_place()
        } else {
            self.executor_classes_market()
        }
    }

    /// Развёртывание исполнителя ArbExecutor с кошелька бота (решение 122, часть X) — только по подтверждению человека:
    /// SHA-256 байткода и адрес обёртки (задача t114, 3в), которые он видел в оценке. Ошибки: QuoteMismatch (байткод или
    /// обёртка не те), ключ, каналы, узел.
    async fn dex_executor_deploy(
        &self,
        sha256: String,
        wnative: alloy_primitives::Address,
    ) -> GatewayResult<crate::core::types::ExecutorDeployed> {
        // Решение 579 (cc 4, Н6): в П и при передаче — путь циклов (executor_deploy_place); иначе прежнее тело.
        if self.p.place.is_p() || self.p.place.handing() {
            return self.executor_deploy_place(sha256, wnative).await;
        }
        self.executor_deploy_market(sha256, wnative).await
    }

    /// «Проверить подключение» исполнителя ArbExecutor (ревью 122) — exec/executor/onchain.rs. Её же зовут после
    /// развёртывания и «Записать после проверки». Ревью 272: v1 — уведомление один раз (Б5, v1_notice.rs); кошелёк
    /// строки «Пробы и сигналы» теперь годен для BNB через исполнитель — внеочередная перепроверка монеты BNB (та же,
    /// что «Перепроверить», POST /api/coins/recheck): проба её пулов перемеряет газ обёртки через исполнитель (Б3), не
    /// дожидаясь планового прохода tax.recheck_interval_s. Ошибок нет.
    async fn check_executor(&self) -> GatewayResult<ConnectionCheck> {
        let ctx = &self.p.ctx;
        let c = exec::executor::onchain::probe(ctx).await;
        let Ok(w) = ctx.wallet() else { return Ok(c) };
        if let Some(v) = w
            .executor_version
            .as_deref()
            .and_then(exec::executor::code::Version::parse)
        {
            exec::executor::v1_notice::once(ctx, &self.p.stats, v).await;
        }
        self.probe_wallet_checked(c.ok, &w).await;
        Ok(c)
    }

    // Решения 566, 571, 586: заёмщик FlashCycle, обмен выручки, разрешения — venue_flash.rs, venue_convert.rs, venue_allow.rs.
    fn allowances(&self) -> Option<&dyn crate::gateway::allowances::Allowances> { Some(self) }
    fn modules(&self) -> Option<&dyn crate::gateway::modules::Modules> { Some(self) } // Решение 610 — venue_module.rs.
    async fn dex_borrower_quote(&self) -> GatewayResult<crate::core::types::ExecutorDeployQuote> { self.borrower_quote().await }
    async fn dex_borrower_deploy(&self, sha256: String, wnative: alloy_primitives::Address) -> GatewayResult<crate::core::types::ExecutorDeployed> {
        self.borrower_deploy(sha256, wnative).await
    }
    async fn check_borrower(&self) -> GatewayResult<ConnectionCheck> { Ok(self.borrower_check().await) }
    async fn dex_convert_quote(&self, currency: &Asset, base: &Asset, qty: Decimal) -> GatewayResult<Quote> {
        self.convert_quote(currency, base, qty).await
    }
    async fn dex_convert_trade(&self, currency: &Asset, req: TradeRequest) -> GatewayResult<TradeResult> {
        self.convert_trade(currency, req).await
    }
    async fn dex_convert_resolve(&self, currency: &Asset, req: TradeRequest, pending: &crate::gateway::pending::PendingRef) -> GatewayResult<Option<TradeResult>> {
        self.convert_resolve(currency, req, pending).await
    }

    /// Каналы отправки (id области «канал») — send/channels.rs. Ошибок нет.
    async fn send_channels(&self) -> GatewayResult<Vec<SendChannelInfo>> {
        Ok(send::channels::ALL.iter()
            .filter(|ch| send::channels::compatible_ctx(&self.p.ctx, ch))
            .map(|c| c.info())
            .chain(super::closed::builders::infos(&self.p.ctx))
            .collect())
    }

    /// «Проверить подключение» канала: пустая транзакция — канал отвечает ошибкой JSON-RPC (send/check.rs; документация
    /// канала — в шапке его файла). Ошибки: неизвестный id.
    async fn check_send_channel(&self, id: &str) -> GatewayResult<ConnectionCheck> {
        send::check::check(&self.p.ctx, id).await
    }
}

impl BscDex {
    /// Сделка по пути исполнения (свой сборщик, KyberSwap, «лучший из двух»); факт — по событиям Transfer квитанции.
    /// Ошибки: см. exec/trade.rs (с фактом транзакции).
    async fn trade_logs(&self, mut req: TradeRequest) -> GatewayResult<TradeResult> {
        // Решение 132: сделка — только кошельком счёта (Ctx::bound).
        self.p.ctx.bound()?;
        if req.route.as_ref().is_some_and(|r| matches!(r.mode, crate::core::types::RouteMode::NativeRfqSettlement(_) | crate::core::types::RouteMode::RaindexSettlement(_)) || super::epsilon::routing::mixed_ticket(r).is_some()) {
            return Err(self.p.ctx.err(ErrorCode::NoRoute,"Денежный билет требует исходного расчётного шага"));
        }
        if let Some(done) = super::ext_source::trade::prior(&self.p, &req).await? {
            return Ok(done);
        }
        if !matches!(
            req.route.as_ref().map(|r| r.mode),
            Some(crate::core::types::RouteMode::Orderbook(_))
        ) && let Some(done) = super::hanji::execute::prior(&self.p, &req).await?
        {
            return Ok(done);
        }
        super::closed::stop::late(&self.p.ctx, &req)?; // решение 627: прошлая покупка вошла поздно — стоп до человека
        if super::ext_source::route::indicative(req.route.as_ref().map(|r| r.mode)) {
            let firm =
                crate::gateway::quote_stage::final_scope(self.quote(&crate::core::types::Pair::new(req.asset.clone(), req.cash.clone()), req.side, req.qty))
                    .await?;
            super::best_of::choose::within_worst(&firm, req.worst_price)
                .map_err(|why| self.p.ctx.err(ErrorCode::QuoteMismatch, why).price_moved())?;
            if firm.fillable_qty != req.qty || firm.route.as_ref().is_some_and(|r| !r.executable) {
                return Err(self.p.ctx.err(
                    ErrorCode::NoRoute,
                    "Нет подписанной котировки или обычного маршрута на весь объём",
                ));
            }
            req.route = firm.route;
        }
        if matches!(req.route.as_ref().map(|r| r.mode), Some(crate::core::types::RouteMode::PropSettlementSlot(_) | crate::core::types::RouteMode::NativeRfqSettlement(_) | crate::core::types::RouteMode::RaindexSettlement(_))) {
            return Err(self.p.ctx.err(ErrorCode::NotApplicable, "Для этого билета нужен исходный денежный шаг"));
        }
        if let Some(crate::core::types::RouteMode::Orderbook(id)) =
            req.route.as_ref().map(|r| r.mode)
        {
            return super::hanji::execute::trade(&self.p, req, id).await;
        }
        if let Some(order) = super::ext_source::trade::Order::of(&req) {
            return super::ext_source::trade::order(&self.p, req, order).await;
        }
        if let Some(crate::core::types::RouteMode::Relay(id))=req.route.as_ref().map(|r|r.mode) {return super::ryze::execute::trade(&self.p,req,id).await;}
        if let Some(crate::core::types::RouteMode::Slot(id)) = req.route.as_ref().map(|r| r.mode) {
            return super::fermi::trade(&self.p, req, id).await;
        }
        if let Some(crate::core::types::RouteMode::Rfq(id) | crate::core::types::RouteMode::ZeroEx(id) | crate::core::types::RouteMode::Raindex(Some(id))) = req.route.as_ref().map(|r| r.mode) {
            return super::hashflow::routing::trade(&self.p, req, id).await;
        }
        // Исполнение через агрегатор KyberSwap (exec.via_kyber, решение 91): маршрут и своп строит KyberSwap по
        // объёму из расчёта (req.qty, req.worst_price); сигналы, цены и подбор размера — на bsc_dex. Нет маршрута у
        // KyberSwap (пул, которого он не знает) — откат на собственный исполнитель bsc_dex по маршруту котировки.
        // Решение 247, п. Г: продажа выхода с условиями пере-замера (повтор режима застрявшей монеты, кнопка человека —
        // TradeRequest.remeasure) — своим сборщиком, не KyberSwap: у своего пути проба перед отправкой и пере-замер
        // выхода при откате по minOut (exec/executor/remeasure.rs). t81 (Тигран 10.11: согласовано): пути t78 (признак
        // Remeasure.any_executor) — как до t78; у своего сборщика при этом пере-замер остаётся (trade_path.rs).
        let via_kyber = self.p.ctx.flag("exec.via_kyber").unwrap_or(false);
        let marked = req.route.as_ref().is_some_and(|r| r.legs.iter().flat_map(|l| &l.hops)
            .any(|h| super::quote::vista_pricing::cash_marker(h.fee_mode)));
        let cash_market = super::quote::vista_pricing::cash_market(&self.p);
        let path = if cash_market || marked {
            let selected =
                super::quote::vista_pricing::terminal_cash(&self.p.registry, req.route.as_ref());
            if !selected || !cash_market || !marked {
                return Err(self.p.ctx.err(
                    ErrorCode::NoRoute,
                    "Изменился выбранный кошельком путь расчёта в ETH",
                ));
            }
            super::trade_path::Path::Own
        } else {
            super::trade_path::of(&req, via_kyber, super::best_of::enabled(&self.p.ctx))
        };
        // Решение 123: «лучший из двух» — маршрут KyberSwap и свой в один момент, исполняет лучший (best_of/trade.rs).
        if path == super::trade_path::Path::BestOf {
            return super::best_of::trade::trade(&self.p, &self.kyber, req).await;
        }
        if path == super::trade_path::Path::Kyber {
            let kyber_result = async {
                let _slot = self.p.nonces.acquire(&self.p.ctx).await?;
                let prepared =
                    crate::venues::kyberswap::trade_prep::prepare(&self.kyber, &req).await?;
                crate::venues::kyberswap::trade::execute(&self.kyber, req.clone(), prepared).await
            }
            .await;
            match kyber_result {
                Err(e) if e.code == ErrorCode::NoRoute => {}
                // Решение 121 (B7): исполнитель — в тексте ошибки, как у своего сборщика.
                Err(mut e) => {
                    e.message = format!("[KyberSwap] {}", e.message);
                    return Err(e);
                }
                other => return other,
            }
        }
        let (q, env) = (self.p.quoting(), self.p.env());
        scope(
            Class::Trade,
            exec::trade::trade(&q, &env, &self.p.nonces, req),
        )
        .await
    }
}
