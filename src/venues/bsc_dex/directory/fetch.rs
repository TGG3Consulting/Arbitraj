//! Файл: venues/bsc_dex/directory/fetch.rs
//! Что делает: запросы справочника к индексатору: пулы одной монеты по страницам (не больше index.pages_per_token;
//! пустая страница, HTTP 400 на странице > 1 или страница короче index.page_size — конец списка) и список DEX сети по links.next
//! (сохраняется в SQLite и в состояние справочника). 404 по монете — сведение «индексатор не знает пулов монеты»
//! (решение 121, C2), а не ошибка.
//! Решение 435 (433-з): id DEX индексатора у площадки другой сети (не сети по умолчанию) — сразу ключ области «DEX»
//! «id@сеть» (ctx_place.rs dex_suffix): списки DEX и пулы справочника дальше живут с ключом; у сети по умолчанию
//! (bsc_dex) id — как есть.
//! Кто вызывает: directory/refresh.rs.
//! От чего зависит: ctx.rs, directory/{gt_http,gt_parse,store,mod}.rs.
//! Настройки: через вызываемые — index.* [bsc_dex].
//!
//! Эндпоинты — https://docs.coingecko.com/demo/reference/top-pools-contract-address (GET …/tokens/{address}/pools,
//! «up to 20 pools per page») и https://docs.coingecko.com/demo/reference/endpoint-overview (GET …/dexes).

use alloy_primitives::Address;
use chrono::Utc;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::due::{calls_spent, stops};
use super::gt_http::{self, Got};
use super::gt_parse::{self, IndexedPool};
use super::store;

/// Список DEX сети по всем страницам (links.next). Сбой связи — в журнал, список прежний.
/// Возвращает: true — список получен; false — неудача (404, сбой, разбор — уже в журнале; повтор — через
/// index.error_retry_s, refresh.rs). Ошибки: NotConfigured, SecretsLocked; RateLimited с исчерпанным счётом вызовов
/// поставщика (due::calls_spent — проход останавливается, в журнал пишет вызывающий).
pub async fn dexes(ctx: &Ctx, net: &str) -> GatewayResult<bool> {
    // Решение 435 (433-з): суффикс ключа области «DEX» площадки — до запросов (не задана сеть — справочника нет).
    let suffix = ctx.dex_suffix()?;
    let mut all = Vec::new();
    let mut page = 1;
    loop {
        let path = format!("/networks/{net}/dexes?page={page}");
        let body = match gt_http::get(ctx, &path, page).await {
            Ok(Got::Body(b)) => b,
            Ok(Got::PageEnd(_)) => break,
            Ok(Got::NotFound(t)) => {
                let msg =
                    format!("Список DEX: индексатор ответил 404 ({t}) — проверьте index.network");
                ctx.log(Level::Warn, "dex.index", msg, None).await;
                return Ok(false);
            }
            Err(e) if stops(&e) || calls_spent(&e) => return Err(e),
            Err(e) => {
                ctx.log(
                    Level::Warn,
                    "dex.index",
                    format!("Список DEX: {}", e.message),
                    None,
                )
                .await;
                return Ok(false);
            }
        };
        let (mut list, next) = match gt_parse::dexes(&body) {
            Ok(v) => v,
            Err(why) => {
                ctx.log(Level::Warn, "dex.index", format!("Список DEX: {why}"), None)
                    .await;
                return Ok(false);
            }
        };
        if let Some(s) = &suffix {
            list.iter_mut().for_each(|d| d.id.push_str(s));
        }
        all.extend(list);
        if !next {
            break;
        }
        page += 1;
    }
    let at = Utc::now();
    if let Err(e) = store::save_dexes(ctx, net, at, &all).await {
        ctx.log(Level::Error, "dex.index", e.message, None).await;
    }
    ctx.index.with(|s| (s.dexes_at, s.dexes) = (Some(at), all));
    Ok(true)
}

/// Ответ индексатора по монете: пулы, сколько страниц прочитано, сведение «индексатор не знает пулов монеты».
pub type TokenPools = (Vec<IndexedPool>, u32, Option<String>);

/// Пулы одной монеты по страницам. Принимает: сеть, монету, предел страниц, размер страницы.
/// Возвращает: (пулы, сколько страниц прочитано, сведение). 404 на первой странице — пулов нет и сведение
/// «индексатор не знает пулов монеты» (решение 121, C2), не ошибка. Ошибки: запрос любой страницы (пол-списка —
/// не факт; 404 на странице больше первой — тоже ошибка BadResponse), BadResponse.
pub async fn token_pools(
    ctx: &Ctx,
    net: &str,
    token: Address,
    pages: u32,
    size: usize,
) -> GatewayResult<TokenPools> {
    // Решение 435 (433-з): id DEX пулов — ключ области «DEX» площадки (у сети по умолчанию — как есть).
    let suffix = ctx.dex_suffix()?;
    let mut out = Vec::new();
    let mut read = 0;
    for page in 1..=pages {
        let path = format!(
            "/networks/{net}/tokens/{token:#x}/pools?page={page}&include=base_token,quote_token,dex"
        );
        let body = match gt_http::get(ctx, &path, page).await? {
            Got::Body(b) => b,
            Got::PageEnd(_) => break,
            Got::NotFound(t) if page == 1 => return Ok((Vec::new(), 0, Some(unknown(&t)))),
            Got::NotFound(t) => {
                let why = format!(
                    "{}: HTTP 404 на странице {page} ({path}): {t}",
                    gt_http::SOURCE
                );
                return Err(ctx.err(ErrorCode::BadResponse, why));
            }
        };
        let mut list = gt_parse::pools(&body).map_err(|w| {
            ctx.err(
                ErrorCode::BadResponse,
                format!("{}: {path}: {w}", gt_http::SOURCE),
            )
        })?;
        // Пустая страница — конец списка (как и 400 на странице > 1 и страница короче index.page_size).
        if list.is_empty() {
            break;
        }
        if let Some(s) = &suffix {
            list.iter_mut().for_each(|p| p.dex_id.push_str(s));
        }
        read = page;
        let last = list.len() < size;
        out.extend(list);
        if last {
            break;
        }
    }
    Ok((out, read, None))
}

/// Текст сведения «индексатор не знает пулов монеты» (решение 121, C2). Принимает: текст ошибки индексатора.
/// Ошибок нет.
pub fn unknown(title: &str) -> String {
    let t = if title.is_empty() {
        String::new()
    } else {
        format!(" ({title})")
    };
    format!(
        "индексатор не знает пулов монеты — HTTP 404{t}; пулы — из других источников (события создания, поиск по \
         фабрикам index.factory_scan)"
    )
}
