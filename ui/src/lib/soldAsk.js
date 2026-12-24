// Файл: ui/src/lib/soldAsk.js
// Что делает: кнопки записи «Ручного управления» с вводом суммы. Решение 621: вопрос «Продано вручную» называет площадку
//   (action.SoldManually.at); пока человек вводил сумму, она могла смениться (бот увидел отказ вывода) — вопрос задаётся
//   заново. Ядро ту же проверку делает само и сумму о прежней площадке не принимает.
// Кто вызывает: ui/src/pages/Manual.svelte (press). От чего зависит: lib/api.js. Настроек нет.
import { get } from './api.js';

/** Команда и вопрос подтверждения с введённой суммой. Принимает: кнопку, сумму. Возвращает: { action, question }. */
export function withSum(b, usdt) {
  const [[key, fields]] = Object.entries(b.action);
  return { action: { [key]: { ...fields, usdt } }, question: b.confirm.replace('{usdt}', usdt) };
}

/**
 * Та же кнопка из свежих записей, если её площадка сменилась. Принимает: кнопку, чей вопрос видел человек. Возвращает: кнопку
 * с пояснением перед вопросом или null (не сменилась, записи уже нет, сервер не ответил — решит ядро).
 */
export async function moved(b) {
  const was = b.action.SoldManually;
  if (!was?.at) return null;
  const data = await get('/api/manual').catch(() => null);
  const all = (data?.records ?? []).flatMap((r) => r.buttons);
  const now = all.find((x) => x.code === b.code && x.action.SoldManually?.deal_id === was.deal_id);
  if (!now || now.action.SoldManually.at === was.at) return null;
  return { ...now, input: `Площадка сменилась, сумма не записана.\n\n${now.input}` };
}
