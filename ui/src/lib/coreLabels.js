// Файл: ui/src/lib/coreLabels.js
// Что делает: подписи данных ядра по-русски: режим системы, состояние направления на «Живом экране»,
//   шаг сделки, вердикт кандидата. Значения — как их сериализует ядро (src/api/README.md).
//   Короткое состояние для компактной строки и причина отдельно — для всплывающего окна (Issue #33).
//   pickLines — выбор исполнителя DEX «лучший из двух» (решение 123) для «Кандидатов» и плана сделки.
// Кто вызывает: components/ControlBar.svelte, components/SpreadCell.svelte, components/LiveCoinModal.svelte,
//   pages/Live.svelte, pages/Deals.svelte.
//   Решение 211: монета = адрес — ключ направления по адресу, имя монеты «NMT / NETMIND» (lib/coinNames.svelte.js).
// От чего зависит: lib/labels.js (showTime), lib/coinNames.svelte.js.
// Настройки: нет.

import { showTime } from './labels.js';
import { assetId, coinName } from './coinNames.svelte.js';

const MODE = { Stopped: 'Стоп', Running: 'В работе', Paused: 'Пауза' };
/** Режим системы. */
export const modeLabel = (m) => MODE[m] ?? m;

const STEP = {
  Buying: 'покупка',
  Transfer: 'перевод',
  Selling: 'продажа',
  Stuck: 'застрявшая монета',
  WaitingHuman: 'ждёт решения человека',
  Closed: 'закрыта',
  Halted: 'остановлена',
  TakenOver: 'у человека',
};
/** Шаг сделки. */
export const stepLabel = (s) => STEP[s] ?? s;

/** Решение 510: подписи сторон причины «нет цены». */
const SIDE = { Buy: 'покупка', Sell: 'продажа' };

/** Текст причины «нет цены» (решение 510: объект {kind, side, venue, text}; старый вид — строка). */
export const noPriceText = (r) => (typeof r === 'string' ? r : r?.text ?? '');

/** Вид причины «нет цены» (код шлюза или свой вид ядра); null — нет «нет цены». Принимает: State. */
export const noPriceKind = (s) => (s?.NoPrice && typeof s.NoPrice === 'object' ? s.NoPrice.kind : null);

/** Полная причина «нет цены»: текст ядра и строка «вид · сторона · площадка» (решение 510). */
export function noPriceFull(r) {
  if (typeof r === 'string') return r;
  const tag = [r.kind, SIDE[r.side] ?? null, r.venue].filter(Boolean).join(' · ');
  return `${r.text}\nвид: ${tag}`;
}

/**
 * Состояние направления (signal.rs State). Принимает: строку или {вариант: данные}.
 * Возвращает: {text, cls} — подпись и класс цвета.
 */
export function spreadState(s) {
  if (s === 'Below') return { text: 'ниже порога комиссий', cls: 'muted' };
  if (s === 'Holding') return { text: 'держится — ждём фильтр шума', cls: 'warn-text' };
  if (s === 'Candidate') return { text: 'кандидат — в расчёт', cls: 'ok' };
  if (s === 'Anomaly') return { text: 'аномалия — перепроверка статусов', cls: 'err' };
  if (s?.NoPrice !== undefined) return { text: `нет цены: ${noPriceText(s.NoPrice)}`, cls: 'muted' };
  if (s?.NotConfigured !== undefined) return { text: `не задано: ${s.NotConfigured}`, cls: 'unset' };
  if (s?.Cooldown) return { text: `пауза до ${showTime(s.Cooldown.until)}`, cls: 'muted' };
  // Решение 61: налоги монеты ещё не проверены — строка видна, торговли нет (текст ядра уже с причиной).
  if (s?.TaxesNotChecked !== undefined) return { text: s.TaxesNotChecked, cls: 'warn-text' };
  // Решение 528: покупка отказана «не хватает средств» — направление ждёт пополнения биржи покупки.
  if (s?.FundsWait) return { text: `ждёт пополнения ${s.FundsWait.venue} с ${showTime(s.FundsWait.since)}`, cls: 'warn-text' };
  return { text: JSON.stringify(s), cls: '' };
}

/**
 * Короткое состояние направления для строки «Живого экрана» (одно-два слова, без причины).
 * Принимает: State (строка или {вариант: данные}). Возвращает: {text, cls, icon}.
 */
export function spreadShort(s) {
  if (s === 'Below') return { text: 'ниже порога', cls: 'muted', icon: '○' };
  if (s === 'Holding') return { text: 'держится', cls: 'warn-text', icon: '◐' };
  if (s === 'Candidate') return { text: 'кандидат', cls: 'ok', icon: '●' };
  if (s === 'Anomaly') return { text: 'аномалия', cls: 'err', icon: '!' };
  if (s?.NoPrice !== undefined) return { text: 'нет цены', cls: 'muted', icon: '—' };
  if (s?.NotConfigured !== undefined) return { text: 'не задано', cls: 'unset', icon: '?' };
  if (s?.Cooldown) return { text: 'пауза', cls: 'muted', icon: '‖' };
  if (s?.TaxesNotChecked !== undefined) return { text: 'налоги не проверены', cls: 'warn-text', icon: '…' };
  if (s?.FundsWait) return { text: 'ждёт пополнения', cls: 'warn-text', icon: '‖' };
  return { text: JSON.stringify(s), cls: '', icon: '' };
}

/**
 * Причина состояния целиком (для всплывающего окна): текст ядра у NoPrice / NotConfigured,
 * «до <время>» у Cooldown. Принимает: State. Возвращает: строку или null — причины нет.
 */
export function spreadReason(s) {
  if (s?.NoPrice !== undefined) return noPriceFull(s.NoPrice);
  if (s?.NotConfigured !== undefined) return s.NotConfigured;
  if (s?.Cooldown) return `пауза до ${showTime(s.Cooldown.until)}`;
  if (s?.TaxesNotChecked !== undefined) return s.TaxesNotChecked;
  if (s?.FundsWait) return `ждёт пополнения ${s.FundsWait.venue} с ${showTime(s.FundsWait.since)}`;
  return null;
}

/** Направление строкой: «NMT / NETMIND: bingx → gate» (решение 211: имя — тикеры площадок). */
export const dirText = (d) => `${coinName(d.asset)}: ${d.buy_on} → ${d.sell_on}`;

/** Ключ направления для списков (решение 211: монета = адрес; без адреса — тикер). */
export const dirKey = (d) => `${assetId(d.asset)}|${d.buy_on}|${d.sell_on}`;

/**
 * Выбор исполнителя DEX «лучший из двух» (решение 123, exec.dex_best_of) из котировок расчёта: Quote.pick — текст
 * адаптера («KyberSwap 24.15 vs свой 24.21 USDT за 10 CAKE (с газом) → свой (+0.06)»). Принимает: Calc (или null).
 * Возвращает: строки «покупка: …» / «продажа: …»; пусто — выбора не было.
 */
export function pickLines(calc) {
  if (!calc) return [];
  return [['покупка', calc.buy_quote], ['продажа', calc.sell_quote]]
    .filter(([, q]) => q?.pick)
    .map(([side, q]) => `${side}: ${q.pick}`);
}
