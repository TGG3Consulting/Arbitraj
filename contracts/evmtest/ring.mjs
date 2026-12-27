// Файл: contracts/evmtest/ring.mjs
// Что делает: решение 705 — модуль Ring (contracts/out/newfam/RingAdapter.json — ровно то, что размещает бот) в шаге BASIN (29)
//   исполнителя v5 с ОФИЦИАЛЬНЫМ кодом Ring: SwapV2Factory / SwapV2Pair (solc 0.5.16; Sourcify 1/0xeb2a625b704d73e82946d8d026e1f588eed06416)
//   и FewFactory / FewWrappedToken (solc 0.6.6; Sourcify 1/0x7d86394139bf1122e82fdf45bb4e3b038a4464dd) — vendor/ring, файлы без
//   изменений, хеши — vendor/SHA256SUMS (лицензия Few — BUSL-1.1: копия для теста, не для развёртывания).
//   R1) обе стороны на коде contracts/out/: владелец получил ровно выход формулы пары (997/1000), списано ровно amountIn, на модуле
//       и исполнителе пусто, разрешения — ноль; minOut + 1 — откат, владелец при своих;
//   R2) круг из двух шагов: Ring и пара V2 обратно — выход первого шага приходит исполнителю;
//   R3) защита: чужое разрешение модулю посторонний не тратит; минимум и срок проверяет и сам модуль; монета без пары — «market»,
//       без обёртки — «wrapper»; повторный вход из перевода монеты — «order»; подаренные модулю монеты обмен не трогает.
// Кто вызывает: .github/workflows/tests.yml (executor-evm). От чего зависит: lib.mjs, world.mjs, vendor/ring, fixtures/RingReentrantToken.sol.
// Настройки: нет.

import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Interface } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';

const { check, must, view } = L;
const { E18, OWNER, LP, OTHER, ERC20, world, v2Step, exe, bal, FAR } = W;
const BASIN = 29;
const built = JSON.parse(readFileSync(join(L.here, '..', 'out', 'newfam', 'RingAdapter.json'), 'utf8'));
const MODULE = { bin: built.creation, runtime: built.runtime, abi: built.abi };
const big = { optimizer: { enabled: true, runs: 999999 } };
const pairs = join(L.here, 'vendor', 'ring', 'pairs');
const wraps = join(L.here, 'vendor', 'ring', 'few');
const FACT = L.compile(L.solc05, pairs, 'contracts/SwapV2Factory.sol', 'SwapV2Factory', big);
const PAIR = L.compile(L.solc05, pairs, 'contracts/SwapV2Pair.sol', 'SwapV2Pair', big);
const FEW = L.compile(L.solc06, wraps, 'contracts/FewFactory.sol', 'FewFactory', big);
const RERING = L.compile(L.solc08, join(L.here, 'fixtures'), 'RingReentrantToken.sol', 'RingReentrantToken', W.opt);
const FW = L.compile(L.solc06, wraps, 'contracts/FewWrappedToken.sol', 'FewWrappedToken', big);
const P = new Interface(PAIR.abi);
const M = new Interface(MODULE.abi);
const step = (module, tin, tout, bps = 10000) => [BASIN, module, tin, tout, bps, '0x'];
const lower = (a) => a.toLowerCase();

/// Обёртка монеты: создаёт её при первом обращении.
async function wrapper(c, few, token) {
  await must(c, LP, few, FEW.abi, 'createToken', [token]);
  return view(c, few, FEW.abi, 'getWrappedToken', [token]);
}

/// Пара обёрток с ликвидностью amt каждой от LP. Возвращает адрес пары.
async function pairOf(c, factory, [fa, a], [fb, b], amt) {
  await must(c, LP, factory, FACT.abi, 'createPair', [fa, fb]);
  const pair = await view(c, factory, FACT.abi, 'getPair', [fa, fb]);
  for (const [fw, token] of [[fa, a], [fb, b]]) {
    await must(c, LP, token, ERC20.abi, 'approve', [fw, amt]);
    await must(c, LP, fw, FW.abi, 'wrapTo', [amt, pair]);
  }
  await must(c, LP, pair, PAIR.abi, 'mint', [LP]);
  return pair;
}

/// Выход пары по её правилу (SwapV2Pair.sol: комиссия 3/1000) при текущих резервах.
async function quote(c, pair, fin, amount) {
  const [r0, r1] = P.decodeFunctionResult('getReserves', (await L.call(c, LP, pair, P.encodeFunctionData('getReserves'))).ret).map(BigInt);
  const [ri, ro] = lower(await view(c, pair, PAIR.abi, 'token0')) === lower(fin) ? [r0, r1] : [r1, r0];
  return (amount * 997n * ro) / (ri * 1000n + amount * 997n);
}

const e = await world(W.out, { strict: true });
const { c, ex, usdt, coin, w, pairCU } = e;
const factory = await L.deploy(c, LP, FACT, ['address'], [LP]);
const few = await L.deploy(c, LP, FEW, ['address'], [LP]);
const module = await L.deploy(c, OWNER, MODULE, ['address', 'address'], [factory, few]);
const fu = await wrapper(c, few, usdt);
const fc = await wrapper(c, few, coin);
const pair = await pairOf(c, factory, [fu, usdt], [fc, coin], 10_000n * E18);
await must(c, LP, coin, ERC20.abi, 'transfer', [OWNER, 10_000n * E18]);
for (const t of [usdt, coin]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
const allowance = (token, from, to) => view(c, token, ERC20.abi, 'allowance', [from, to]).then(BigInt);

/// На модуле и исполнителе пусто, разрешений не осталось.
async function clean(tin, tout, fin) {
  for (const t of [tin, tout, fu, fc]) for (const who of [module, ex]) if ((await bal(c, t, who)) !== 0n) return false;
  return (await allowance(tin, ex, module)) === 0n && (await allowance(tin, module, fin)) === 0n;
}

const amt = 100n * E18;
for (const [tin, tout, fin, dir] of [[usdt, coin, fu, 'USDT → COIN'], [coin, usdt, fc, 'COIN → USDT']]) {
  const q = await quote(c, pair, fin, amt);
  const was = [await bal(c, tin, OWNER), await bal(c, tout, OWNER)];
  const bad = await L.call(c, OWNER, ex, exe(tin, amt, tout, q + 1n, [step(module, tin, tout)]));
  check(!bad.ok && (await bal(c, tin, OWNER)) === was[0] && (await bal(c, tout, OWNER)) === was[1], `RING ${dir}: минимум + 1 — откат, владелец при своих`);
  const r = await L.call(c, OWNER, ex, exe(tin, amt, tout, q, [step(module, tin, tout)]));
  check(r.ok && q > 0n && (await bal(c, tout, OWNER)) - was[1] === q, `RING ${dir}: владелец получил ровно выход формулы пары (${q}, газ ${r.gas})`);
  check(was[0] - (await bal(c, tin, OWNER)) === amt && (await clean(tin, tout, fin)), `RING ${dir}: списано ровно amountIn, на модуле и исполнителе пусто, разрешения — ноль`);
}

{
  const mid = await quote(c, pair, fu, amt);
  const out = await W.v2Out(c, pairCU, coin, mid);
  const was = await bal(c, usdt, OWNER);
  // Вход и выход круга — одна монета: исполнитель меряет выход по своему балансу, а владелец — по разнице.
  const r = await L.call(c, OWNER, ex, exe(usdt, amt, usdt, 1n, [step(module, usdt, coin), v2Step(pairCU, coin, usdt)]));
  check(r.ok && (await bal(c, usdt, OWNER)) - was === out - amt && (await clean(usdt, coin, fu)),
    `RING в круге: выход первого шага ушёл исполнителю, вторая пара V2 вернула ${out}`);
}

{
  const swap = (from, to, tin, tout, amount, min, deadline = FAR) => L.call(c, from, to, M.encodeFunctionData('swapFrom', [tin, tout, amount, min, from, deadline]));
  await must(c, OWNER, usdt, ERC20.abi, 'approve', [module, 10n ** 30n]);
  const was = await bal(c, usdt, OWNER);
  const thief = await swap(OTHER, module, usdt, coin, amt, 0n);
  check(!thief.ok && (await bal(c, usdt, OWNER)) === was && (await bal(c, coin, OTHER)) === 0n, 'RING защита: разрешение владельца модулю посторонний не тратит');
  const q = await quote(c, pair, fu, amt);
  const low = await swap(OWNER, module, usdt, coin, amt, q + 1n);
  check(!low.ok && low.reason === 'payout', 'RING защита: модуль сам проверяет минимум — «payout»');
  c.ts = 100n;
  const late = await swap(OWNER, module, usdt, coin, amt, 0n, 99n);
  check(!late.ok && late.reason === 'order', 'RING защита: срок вышел — «order»');
  c.ts = undefined;
  const none = await swap(OWNER, module, usdt, w, amt, 0n);
  check(!none.ok && none.reason === 'wrapper', 'RING защита: монета без обёртки Few — «wrapper»');
  await wrapper(c, few, w);
  const lone = await swap(OWNER, module, usdt, w, amt, 0n);
  check(!lone.ok && lone.reason === 'market', 'RING защита: обёртка есть, пары нет — «market»');
  await must(c, LP, usdt, ERC20.abi, 'transfer', [module, 7n]);
  const gift = await swap(OWNER, module, usdt, coin, amt, q);
  check(gift.ok && (await bal(c, usdt, module)) === 7n, 'RING защита: чужие монеты на модуле обмен не трогает');
}

{
  const re = await L.deploy(c, LP, RERING, ['uint256'], [10n ** 30n]);
  const fr = await wrapper(c, few, re);
  const market = await pairOf(c, factory, [fr, re], [fc, coin], 1_000n * E18);
  await must(c, LP, re, RERING.abi, 'transfer', [OWNER, amt]);
  await must(c, OWNER, re, RERING.abi, 'approve', [ex, amt]);
  const again = M.encodeFunctionData('swapFrom', [coin, re, 1n, 0n, OTHER, FAR]);
  await must(c, LP, re, RERING.abi, 'armSwallow', [module, again]);
  const q = await quote(c, market, fr, amt);
  const was = await bal(c, coin, OWNER);
  const r = await L.call(c, OWNER, ex, exe(re, amt, coin, q, [step(module, re, coin)]));
  const last = await view(c, re, RERING.abi, 'lastRet');
  check(r.ok && (await bal(c, coin, OWNER)) - was === q && last.startsWith('0x08c379a0') && L.coder.decode(['string'], '0x' + last.slice(10))[0] === 'order',
    'RING защита: повторный вход из перевода монеты откатывается («order»), сам обмен — ровно по формуле');
}
console.log('RING: все проверки прошли');
