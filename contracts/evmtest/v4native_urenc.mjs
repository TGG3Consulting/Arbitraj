// Файл: contracts/evmtest/v4native_urenc.mjs
// Что делает: решение 584 (T-584-UR-NET) — команды Universal Router нативного шага для EVM-теста, как их строит бот
//   (src/venues/bsc_dex/exec/swap_v4_native.rs; номера и порядок — шапка того файла), и сверка кодировщика с записями З3 / ЗИ3
//   (tests/data/v4_native_ur_*_2026-12-23, calls.json — исполненные данные; сам бот сверен с ними байт в байт тестом
//   tests/v4native_584_ur_record.rs): тест на синтетических пулах гоняет то же кодирование, что запись и бот.
// Кто вызывает: contracts/evmtest/v4native_ur.mjs.
// От чего зависит: ethers; записи tests/data.
// Настройки: нет.
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { AbiCoder, Interface, concat, toBeHex } from 'ethers';

const coder = AbiCoder.defaultAbiCoder();
const DATA = join(dirname(fileURLToPath(import.meta.url)), '..', '..', 'tests', 'data');
export const ZERO = '0x' + '00'.repeat(20);
export const THIS = '0x' + '00'.repeat(19) + '02';
export const ALL = 1n << 255n;
export const UR = new Interface(['function execute(bytes commands, bytes[] inputs, uint256 deadline) payable']);
const P2_FROM = 0x02, WRAP = 0x0b, UNWRAP = 0x0c, CHECK = 0x0e, V4 = 0x10;
const SWAP = 0x06, BIN_SWAP = 0x1c, SETTLE = 0x0b, SETTLE_ALL = 0x0c, TAKE = 0x0e, TAKE_ALL = 0x0f;
const enc = (t, v) => coder.encode(t, v);
const byte = (n) => toBeHex(n, 1);
export const V4KEY = 'tuple(address,address,uint24,int24,address)';
export const INFKEY = 'tuple(address,address,address,address,uint24,bytes32)';

/// V4_SWAP: действия [(номер, параметры)].
const plan = (acts) => [V4, enc(['bytes', 'bytes[]'], [concat(acts.map((a) => byte(a[0]))), acts.map((a) => a[1])])];

/// Обмен одного пула. p — { fam: v4 | infinity_cl | infinity_bin, key, hop } (hop — UR 2.1.1+: minHopPriceX36).
function swap(p, zf, amount, min) {
  const v4 = p.fam === 'v4';
  const t = `tuple(${v4 ? V4KEY : INFKEY},bool,uint128,uint128,${v4 && p.hop ? 'uint256,' : ''}bytes)`;
  return [p.fam === 'infinity_bin' ? BIN_SWAP : SWAP, enc([t], [[p.key, zf, amount, min, ...(v4 && p.hop ? [0n] : []), '0x']])];
}

/// Нативный шаг: pay — платим нативной (обёртка weth), иначе получаем; first / last — платит / получает кошелёк.
export function native(p, weth, token, pay, amount, min, first, last, wallet) {
  if (pay) {
    const head = first ? [[P2_FROM, enc(['address', 'address', 'uint160'], [weth, THIS, amount])]] : [];
    const take = last ? [TAKE_ALL, enc(['address', 'uint256'], [token, min])]
      : [TAKE, enc(['address', 'address', 'uint256'], [token, THIS, 0n])];
    return [...head, [UNWRAP, enc(['address', 'uint256'], [THIS, first ? amount : 0n])],
      plan([[SETTLE, enc(['address', 'uint256', 'bool'], [ZERO, ALL, false])], swap(p, true, 0n, min), take])];
  }
  const take = [TAKE, enc(['address', 'address', 'uint256'], [ZERO, THIS, 0n])];
  const acts = first ? [swap(p, false, amount, min), [SETTLE_ALL, enc(['address', 'uint256'], [token, amount])], take]
    : [[SETTLE, enc(['address', 'uint256', 'bool'], [token, ALL, false])], swap(p, false, 0n, min), take];
  return [plan(acts), [WRAP, enc(['address', 'uint256'], [last ? wallet : THIS, ALL])]];
}

/// Обычный шаг ERC-20 первым, выход — роутеру (exec/swap_v4.rs, кошелёк → роутер).
export const plain = (p, tin, tout, zf, amount, min) => [plan([swap(p, zf, amount, min),
  [SETTLE_ALL, enc(['address', 'uint256'], [tin, amount])], [TAKE, enc(['address', 'address', 'uint256'], [tout, THIS, 0n])]])];

/// execute с проверкой баланса последней командой.
export const execute = (cmds, wallet, token, floor, deadline) => {
  const all = [...cmds, [CHECK, enc(['address', 'address', 'uint256'], [wallet, token, floor])]];
  return UR.encodeFunctionData('execute', [concat(all.map((c) => byte(c[0]))), all.map((c) => c[1]), deadline]);
};

/// Сверка кодировщика с записью: нативные команды каждой клетки — байт в байт. Возвращает число клеток; ошибка — исключение.
export function sameAsRecord(name, hop) {
  const file = (f) => JSON.parse(readFileSync(join(DATA, `v4_native_ur_${name}_2026-12-23`, f + '.json'), 'utf8'));
  const [rows, calls, pools] = [file('summary'), file('calls'), file('pools').chosen];
  const find = (id) => {
    const p = pools.find((x) => x.pool_id === id);
    const key = coder.decode([p.fam === 'v4' ? V4KEY : INFKEY], p.data)[0];
    return { fam: p.fam, hop, key: [...key], weth: p.tokens[0], token: p.tokens[1] };
  };
  rows.forEach((r, i) => {
    const [cmds, inputs] = UR.decodeFunctionData('execute', calls[i].input);
    const got = [...inputs].map((x, k) => [Number('0x' + cmds.slice(2 + 2 * k, 4 + 2 * k)), x]);
    const wallet = coder.decode(['address', 'address', 'uint256'], got.at(-1)[1])[0];
    const step = (id, ...a) => { const p = find(id); return native(p, p.weth, p.token, ...a, wallet); };
    const first = r.case.endsWith('first'), amount = first ? BigInt(r.amount_in) : ALL;
    const want = r.case === 'path'
      ? [...step(r.pools[0], false, BigInt(r.amount_in), BigInt(r.quotes[0]), true, false),
        ...step(r.pools[1], true, ALL, BigInt(r.quotes[1]), false, true)]
      : step(r.pool_id, r.case.includes('pay_'), amount, BigInt(r.quoter_out), first, true);
    const skip = r.case.startsWith('tip_') || r.case.endsWith('_next') ? 1 : 0;
    if (JSON.stringify(got.slice(skip, -1)) !== JSON.stringify(want)) throw new Error(`${name} ${r.case}: кодировщик ≠ запись`);
  });
  return rows.length;
}
