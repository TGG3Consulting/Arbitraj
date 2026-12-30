// Файл: ui/src/lib/coinLabels.js
// Что делает: показ типов проверки монет и пулов из src/core/types/ (check.rs, pool.rs, market.rs):
//   монета (Asset), состояние проверки (CheckState), налоги (TokenTaxes), влияние крючка (HookImpact),
//   причина чёрного списка (BlockReason), группа крючка (HookGroup). Формат — как их serde (enum: строка
//   или {вариант: данные}); числа Decimal приходят строками и показываются без пересчёта.
// Кто вызывает: components/CoinRow.svelte, pages/Manual.svelte, pages/GasStats.svelte.
// От чего зависит: lib/coinNames.svelte.js (имя монеты «NMT / NETMIND», решение 211).
// Настройки: нет.

import { coinName } from './coinNames.svelte.js';

/** Монета: имя (решение 211: тикеры площадок «NMT / NETMIND») и сокращённый адрес. Принимает: Asset. Возвращает: строку. */
export function assetLabel(a) {
  if (!a) return '';
  const c = a.bsc_contract;
  const n = coinName(a);
  return c ? `${n} · ${c.slice(0, 6)}…${c.slice(-4)}` : `${n} · адрес не сообщён`;
}

/**
 * Состояние проверки (CheckState<T>) для показа.
 * Принимает: значение serde и функцию показа T. Возвращает: {text, cls} — cls для цвета.
 */
export function checkState(s, show) {
  if (s === 'NotChecked') return { text: 'не проверено — торговли нет', cls: 'unset' };
  if (s?.OneShare !== undefined) return { text: `Только для одной акции: ${show(s.OneShare)}`, cls: '' };
  if (s?.Known !== undefined) return { text: show(s.Known), cls: '' };
  if (s?.Failed) return { text: `проверка не прошла: ${s.Failed.reason}`, cls: 'err' };
  return { text: JSON.stringify(s), cls: '' };
}

/** Налоги: «покупка 1% · продажа 2% · перевод 0%». Принимает: TokenTaxes. Возвращает: строку. */
export const taxesText = (t) => `покупка ${t.buy_pct}% · продажа ${t.sell_pct}% · перевод ${t.transfer_pct}%`;

/**
 * Лесенка стороны (решение «335 (лесенка влияния)»): «1 → 0%, 20 → 0,099%, 100 → 0,67% USDT». Ревью 4 (Н3): точка пробы
 * перед сделкой (сумма в USDT не считалась, usd = 0) — «сделка 45,23 USDT → X%»: вход в токене входа стороны (coins —
 * адаптер переводит минимальные единицы по decimals токена; токен — `token`), без hex; decimals не было в памяти —
 * «сделка (сумма не переведена) → X%». Принимает: точки HookStep, имя токена входа. Возвращает: строку или ''.
 */
const stepsText = (steps, token) =>
  (steps ?? [])
    .map((s) => {
      if (Number(s.usd) > 0) return `${s.usd} USDT → ${s.pct}%`;
      return s.coins != null ? `сделка ${s.coins} ${token} → ${s.pct}%` : `сделка (сумма не переведена) → ${s.pct}%`;
    })
    .join(', ');

/**
 * Влияние крючка: без лесенки — «покупка 0,1% · продажа 0,2%» (одно число на все суммы); с лесенкой — наибольшее по
 * стороне и точки «сумма → влияние» (котировка берёт значение ближайшей большей точки). Ревью 4 (Н3): сторона «не
 * прошла» (buy_fail / sell_fail: квотер отказал на наименьшей сумме стороны, пул работает другой стороной) —
 * «покупка: не прошла — причина». Принимает: HookImpact, имена токенов входа {buy: встречный токен пула, sell: монета}.
 * Возвращает: строку.
 */
export function impactText(i, names = { buy: 'встречного токена', sell: 'монеты' }) {
  const side = (name, pct, steps, fail, token) => {
    if (fail) return `${name}: не прошла — ${fail}`;
    const t = stepsText(steps, token);
    return t ? `${name}: до ${pct}% (${t})` : `${name} ${pct}%`;
  };
  const ladder = (i.buy?.length ?? 0) + (i.sell?.length ?? 0) > 0;
  const head = ladder ? 'влияние по суммам' : 'влияние (одно на все суммы)';
  const buy = side('покупка', i.buy_pct, i.buy, i.buy_fail, names.buy);
  const sell = side('продажа', i.sell_pct, i.sell, i.sell_fail, names.sell);
  return `${head}: ${buy} · ${sell}`;
}

const TAX = { Buy: 'покупку', Sell: 'продажу', Transfer: 'перевод' };

/** Причина чёрного списка. Принимает: BlockReason. Возвращает: строку по-русски. */
export function blockReason(r) {
  if (r === 'NotChecked') return 'проверка налогов ещё не закончена';
  if (r?.CheckFailed) return `проверка не прошла: ${r.CheckFailed.reason}`;
  if (r?.TaxAboveLimit) {
    const t = r.TaxAboveLimit;
    return `налог на ${TAX[t.tax] ?? t.tax} ${t.pct}% выше порога ${t.limit}%`;
  }
  if (r?.Manual) return `ручной чёрный список${r.Manual.note ? `: ${r.Manual.note}` : ''}`;
  return JSON.stringify(r);
}

const GROUP = {
  A: 'A — не трогает обмен и комиссию',
  B: 'B — меняет комиссию или вызывается вокруг обмена',
  C: 'C — может менять сумму обмена',
};

/** Группа крючка (решение 32). Принимает: HookGroup. Возвращает: строку. */
export const hookGroupLabel = (g) => GROUP[g] ?? g;

/** Ссылка на пул: адрес контракта, PoolId в менеджере, пара общего контракта или пара многомонетного пула. Принимает: PoolRef. Возвращает: строку. */
export function poolRefText(p) {
  if (p?.Contract) return p.Contract;
  if (p?.Singleton) return `${p.Singleton.id} в ${p.Singleton.manager}`;
  // Пара общего контракта (WooFi, решение 122 F, 3): контракт и базовая монета.
  if (p?.Member) return `${p.Member.coin} в ${p.Member.contract}`;
  // Пара многомонетного пула (решение 295): контракт и пара — у разных пар одного пула разные строки.
  if (p?.Multi) return `${p.Multi.contract} (${p.Multi.token0}/${p.Multi.token1})`;
  return JSON.stringify(p);
}

const EXCLUSION = {
  NoBscNetwork: 'нет сети BSC',
  NoContract: 'сеть BSC есть, адреса контракта нет',
  NoSpotBook: 'нет стакана: пары нет на споте или стакан ещё не пришёл',
  NoApiTrading: 'пара не торгуется через API (apiStateBuy/Sell)',
  NoUsdtAddress: 'неизвестен адрес USDT в BSC',
  NoUsdtPool: 'нет пула с USDT',
  PoolsLoading: 'пулы найдены и проверены, состояние ещё загружается (решение 61)',
};

/**
 * Причина отсева монеты на площадке (core/registry.rs, Exclusion). Принимает: строку или {вариант: данные}.
 * Возвращает: текст по-русски.
 */
export function exclusionText(e) {
  if (typeof e === 'string') return EXCLUSION[e] ?? e;
  if (e?.PairsStale !== undefined) return `справочнику пар не верим: ${e.PairsStale}`;
  // Решение 254: биржа не примет наш ордер на паре (LIMIT / timeInForce по справочнику пар биржи).
  if (e?.OrderTypeNotAccepted !== undefined) return `биржа не примет наш ордер на паре: ${e.OrderTypeNotAccepted}`;
  if (e?.PairNotTrading !== undefined) return `пара не торгуется (status ${e.PairNotTrading})`;
  if (e?.PoolsExcluded) return `все пулы исключены: ${e.PoolsExcluded.join('; ')}`;
  if (e?.NativeVsToken) return `нативная монета и токен обёртки — разные активы: ${e.NativeVsToken}`;
  if (e?.TickerConflict) return `у адреса на бирже несколько тикеров, выбрать нельзя: ${e.TickerConflict}`;
  // Аудит 28.11.2026: расчётный токен сети площадки DEX (dex.settlement_contract) не подтверждён биржами.
  if (e?.NoSettlementToken !== undefined) return `расчётный токен сети площадки DEX не подтверждён: ${e.NoSettlementToken}`;
  if (e?.IntermediateNotConfigured) return `промежуточные монеты (решение 52) не заданы: ${e.IntermediateNotConfigured}`;
  return JSON.stringify(e);
}

/**
 * Что закрыто у монеты на площадке, где она есть (presence без причин отсева): ввод, вывод, покупка или продажа
 * через API (core/registry.rs Presence: can_receive, can_send, can_buy, can_sell). Направления с закрытой стороной
 * не считаются. Принимает: элемент presence. Возвращает: массив строк (пусто — всё открыто).
 */
export function limitsText(p) {
  const out = [];
  if (!p.can_receive) out.push('ввод закрыт');
  if (!p.can_send) out.push('вывод закрыт');
  if (p.can_buy === false) out.push('покупка через API закрыта (apiStateBuy)');
  if (p.can_sell === false) out.push('продажа через API закрыта (apiStateSell)');
  return out;
}
