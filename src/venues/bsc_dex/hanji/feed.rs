//! Публикует стороны Hanji по новым головам Base; при выключении снимает только собственные уровни. Сбой загрузки
//! реестра или книги — уведомление dex.hanji_book_failed с причиной (одно на смену причины); срок — hanji.book_max_age_ms.
use super::{
    book::{self, Books, Config},
    live,
    routing::Tickets,
};
use crate::gateway::events::{MarketEvent, SourceId};
use crate::venues::bsc_dex::{hashflow::availability, parts::Parts};
use alloy_primitives::Address;
use chrono::Utc;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;
#[derive(Default, Clone)]
pub(in crate::venues::bsc_dex) struct Cache {
    books: Arc<Mutex<Option<Arc<Books>>>>,
    pub(super) funds: availability::Cache,
    pub(super) tickets: Tickets,
}
impl Cache {
    pub(super) fn current(&self, p: &Parts) -> Option<Arc<Books>> {
        let b = self
            .books
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .clone()?;
        // Книга прочитана на голове опроса (book.rs load); пока следующая книга читается, голова уже на 1 блок новее —
        // книга той же или предыдущей головы годна, свежесть ограничивает срок hanji.book_max_age_ms (аудит 28.11.2026,
        // п. B: иначе между головой и новой книгой котировок нет).
        let head = p.heads.fresh(&p.ctx).ok()?.number;
        let at = b.head.number.to::<u64>();
        (b.revision == p.ctx.settings.generation()
            && b.expires > Utc::now().timestamp_millis()
            && at <= head
            && head - at <= 1)
            .then_some(b)
    }
    fn swap(&self, b: Option<Arc<Books>>) -> Option<Arc<Books>> {
        std::mem::replace(
            &mut *self.books.lock().unwrap_or_else(|x| x.into_inner()),
            b,
        )
    }
}
pub(in crate::venues::bsc_dex) async fn clear(p: &Parts, out: &mpsc::Sender<MarketEvent>) {
    if p.hanji.swap(None).is_some() {
        let _ = out
            .send(MarketEvent::RfqMarkets {
                source: SourceId::new("Hanji"),
                venue: p.ctx.venue(),
                quote: Address::ZERO,
                markets: Default::default(),
                expires_ms: 0,
            })
            .await;
    }
}
pub(in crate::venues::bsc_dex) async fn run(p: Parts, out: mpsc::Sender<MarketEvent>) {
    let mut heads = p.heads.watch();
    let mut changes = p.ctx.settings.subscribe();
    let mut registry = None;
    // Причина последнего сбоя загрузки: уведомление dex.hanji_book_failed — одно на смену причины (без спама).
    let mut failed: Option<String> = None;
    loop {
        if let Some(cfg) = Config::read(&p) {
            let revision = p.ctx.settings.generation();
            let read = async {
                // Обновление списка рынков идет отдельно от получения стаканов по блоку.
                let at = Utc::now().timestamp();
                let ttl = p
                    .ctx
                    .int("hanji.registry_refresh_s")
                    .ok()
                    .and_then(|v| i64::try_from(v).ok())
                    .filter(|v| *v > 0)
                    .ok_or("не задана hanji.registry_refresh_s")?;
                if registry
                    .as_ref()
                    .is_none_or(|(r, t, _): &(u64, i64, Vec<live::Market>)| {
                        *r != revision || at >= *t
                    })
                {
                    let markets = live::registry(&p.ctx)
                        .await
                        .map_err(|e| format!("реестр рынков: {}", e.message))?;
                    registry = Some((revision, at.saturating_add(ttl), markets));
                }
                let markets = &registry.as_ref().ok_or("реестр рынков не загружен")?.2;
                book::load(&p, cfg.clone(), markets)
                    .await
                    .map_err(|e| format!("книги: {}", e.message))
            };
            let b = match tokio::time::timeout(cfg.age, read).await {
                Ok(Ok(b)) if b.revision != p.ctx.settings.generation() => {
                    Err("сменились настройки во время чтения".to_string())
                }
                Ok(Ok(b)) if b.expires <= Utc::now().timestamp_millis() => Err(format!(
                    "книга блока {} старше hanji.book_max_age_ms ({} мс от времени блока)",
                    b.head.number,
                    cfg.age.as_millis()
                )),
                Ok(r) => r,
                Err(_) => Err(format!(
                    "чтение не уложилось в hanji.book_max_age_ms ({} мс)",
                    cfg.age.as_millis()
                )),
            };
            notice(&p, &mut failed, b.as_ref().err());
            if let Ok(b) = b {
                let mut markets = BTreeMap::new();
                for (&coin, books) in &b.by_coin {
                    let buy = books.iter().any(|v| {
                        v.direction(cfg.cash)
                            .is_some_and(|(_, levels)| !levels.is_empty())
                    });
                    let sell = books.iter().any(|v| {
                        v.direction(coin)
                            .is_some_and(|(_, levels)| !levels.is_empty())
                    });
                    if buy || sell {
                        markets.insert(coin, (buy, sell));
                    }
                }
                let expiry = b.expires;
                p.hanji.swap(Some(Arc::new(b)));
                if out
                    .send(MarketEvent::RfqMarkets {
                        source: SourceId::new("Hanji"),
                        venue: p.ctx.venue(),
                        quote: cfg.cash,
                        markets,
                        expires_ms: expiry,
                    })
                    .await
                    .is_err()
                {
                    return;
                }
            } else {
                clear(&p, &out).await;
            }
        } else {
            clear(&p, &out).await;
        }
        tokio::select! {r=heads.changed()=>{if r.is_err(){return;}},r=changes.recv()=>{if matches!(r,Err(tokio::sync::broadcast::error::RecvError::Closed)){return;}}}
    }
}

/// Что делает: уведомление dex.hanji_book_failed с причиной сбоя загрузки книги — одно на смену причины; успешная
/// загрузка сбрасывает память (следующий сбой снова уведомит). Принимает: части площадки, память причины, причину
/// (None — книга опубликована). Ошибок нет.
fn notice(p: &Parts, last: &mut Option<String>, why: Option<&String>) {
    let Some(why) = why else {
        *last = None;
        return;
    };
    if last.as_ref() == Some(why) {
        return;
    }
    *last = Some(why.clone());
    p.stats.emit(MarketEvent::Notice {
        venue: p.ctx.venue(),
        code: "dex.hanji_book_failed".into(),
        text: format!("Hanji: книга не опубликована — {why}"),
    });
}
