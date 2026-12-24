// Файл: ui/src/lib/tickerUnit.js
// Что делает: решение 622 (К24) — подпись единицы тикера биржи на экране «Монеты»: сколько токенов контракта в одной
//   единице тикера и откуда это известно; не подтверждена или отказ по ценам — предупреждение. Данные — presence[].unit,
//   unit_refused из GET /api/coins (api/coins_units.rs).
// Кто вызывает: components/CoinRow.svelte, components/CoinTable.svelte.
// От чего зависит: ничего.
// Настройки: нет (venue.ticker_units — экран «Настройки»).

const SOURCE = { api: 'объявила биржа', owner: 'задано в venue.ticker_units' };

/**
 * Единицы тикеров монеты. Принимает: монету из GET /api/coins.
 * Возвращает: [{key, short, text, warn}] — по строке на площадку, где есть что показать.
 */
export function unitRows(c) {
  const rows = [];
  for (const p of c.presence ?? []) {
    const u = p.unit;
    if (!u && !p.unit_refused) continue;
    const known = u?.tokens != null;
    const what = known
      ? `1 ${p.ticker} = ${u.tokens} токенов (${SOURCE[u.basis] ?? u.basis})`
      : `единица тикера ${p.ticker} не подтверждена`;
    rows.push({
      key: `${p.venue}|${p.ticker}|${p.network ?? ''}`,
      short: known ? `×${u.tokens}` : 'единица?',
      text: `${p.venue}: ${what}${p.unit_refused ? ' — цены расходятся, сделок нет: проверьте venue.ticker_units' : ''}`,
      warn: !known || Boolean(p.unit_refused),
    });
  }
  return rows;
}

/** Единицы монеты одной меткой для строки таблицы. Принимает: монету. Возвращает: {short, title, warn} или null. */
export function unitMark(c) {
  const rows = unitRows(c);
  if (!rows.length) return null;
  const warn = rows.some((r) => r.warn);
  const shorts = [...new Set((warn ? rows.filter((r) => r.warn) : rows).map((r) => r.short))];
  return { short: shorts.join(' '), title: rows.map((r) => r.text).join('\n'), warn };
}
