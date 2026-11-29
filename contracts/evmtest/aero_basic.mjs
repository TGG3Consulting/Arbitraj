// Файл: contracts/evmtest/aero_basic.mjs
// Что делает: T488-03 — шаг AERO_BASIC (26) исполнителя ArbExecutor v5 с ОФИЦИАЛЬНЫМ кодом Aerodrome (Dromos-Labs/metadex-public
//   @79c8d5b6 — та же ссылка, что у шага в contracts/ArbExecutor.sol): V3/src/pools/{VolatilePool, StablePool}.sol, фабрики
//   V3/src/factories/{VolatilePoolFactory, StablePoolFactory, FactoryRegistry}.sol, V3/src/fees/{CustomFeeModule, FlatFeeQuoter,
//   PriorityFeeMevTaxModule}.sol, V3/src/pools/tape/PoolTape.sol и их импорты; зависимости по package.json коммита —
//   @openzeppelin/contracts 5.6.1, solady 0.1.1 (npm), nomad-xyz/ExcessivelySafeCall@81cd99ce (yarn.lock) — vendor/aerodrome
//   (lib/ — каталог node_modules; лицензии LICENSE / NOTICE репозитория рядом: часть файлов — Dromos Restricted Use 1.0 —
//   только непромышленное использование, код в сети не разворачивается), хеши — vendor/SHA256SUMS. Сборка — solc 0.8.36
//   (pragma 0.8.36), optimizer runs 10 000 (foundry.toml); evm_version prague → cancun (EVM теста; prague новых опкодов
//   компилятору не даёт). Фабрика — как PoolFactory: конструктор проверяет FeeModule.factory() и ExactOutFeeQuoter.FACTORY()
//   (их адреса — по nonce развёртывания), FactoryRegistry.registerTargetFactory → createPool → mint. Модуль пошлины MEV —
//   PriorityFeeMevTaxModule(множитель 5e6, порог 0, baseFeeFactor 0 — числа теста, не сети): пошлина = (gasprice − basefee) ·
//   множитель / 1e12 пипсов → factory.getFee: база 30 bps (default VolatilePoolFactory; CustomFeeModule без своей
//   комиссии) + ⌈пошлина / 100⌉ bps (PoolFactory.sol L282-L306).
//   A1) без пошлины (gasprice = basefee), код contracts/out/ и сборка с текстами, Volatile и Stable, обе стороны: владелец
//       получил ровно getAmountOutWithTotalFee пула при той же цене газа и вызывающем = исполнитель = amountOut события Swap,
//       списано ровно amountIn, на исполнителе пусто; minOut + 1 — откат;
//   A2) с пошлиной (gasprice = basefee + 1 gwei): пошлина > 0 (getAmountOutWithTotalFee < getAmountOut); AERO_BASIC получил
//       ровно getAmountOutWithTotalFee; шаг SOLIDLY (3, выход по getAmountOut — только база) на той же цене газа — откат K();
//       без пошлины SOLIDLY проходит;
//   A3) двумя долями и первым шагом перед парой V2; фабрика на паузе — откат IsPaused; исполнитель v4 (out/v4) — «kind».
// Кто вызывает: contracts/evmtest/v5steps.mjs (из run.mjs).
// От чего зависит: lib.mjs (call с gasPrice / baseFee), world.mjs, vendor/aerodrome.
// Настройки: нет.

import { join } from 'node:path';
import { Interface, getCreateAddress } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';

const { check, must, view } = L;
const { E18, OWNER, LP, ERC20, world, v2Step, exe, bal } = W;
const AERO = 26;
const SOLIDLY = 3;
const base = join(L.here, 'vendor', 'aerodrome');
const remap = [['V3/src/', 'V3/src/'], ['V3/', 'V3/src/'], ['@openzeppelin/contracts/', 'lib/@openzeppelin/contracts/'],
  ['@solady/', 'lib/solady/src/'], ['@nomad-xyz/src/', 'lib/@nomad-xyz/excessively-safe-call/src/']];
const opt = { optimizer: { enabled: true, runs: 10000 }, evmVersion: 'cancun' };
const C = (f, n) => L.compile(L.solc0836, base, f, n, opt, remap);
const VPOOL = C('V3/src/pools/VolatilePool.sol', 'VolatilePool');
const SPOOL = C('V3/src/pools/StablePool.sol', 'StablePool');
const VFAC = C('V3/src/factories/VolatilePoolFactory.sol', 'VolatilePoolFactory');
const SFAC = C('V3/src/factories/StablePoolFactory.sol', 'StablePoolFactory');
const REG = C('V3/src/factories/FactoryRegistry.sol', 'FactoryRegistry');
const FEE = C('V3/src/fees/CustomFeeModule.sol', 'CustomFeeModule');
const QUOTER = C('V3/src/fees/FlatFeeQuoter.sol', 'FlatFeeQuoter');
const MEV = C('V3/src/fees/PriorityFeeMevTaxModule.sol', 'PriorityFeeMevTaxModule');
const TAPE = C('V3/src/pools/tape/PoolTape.sol', 'PoolTape');
const PI = new Interface(VPOOL.abi);
const ZERO = '0x' + '00'.repeat(20);
const GWEI = 10n ** 9n;
const FREE = { gasPrice: GWEI, baseFee: GWEI };
const TAXED = { gasPrice: 2n * GWEI, baseFee: GWEI };
const step = (pool, tin, tout, bps = 10000, kind = AERO) => [kind, pool, tin, tout, bps, '0x'];

/// Фабрика (impl, art фабрики) с модулями, как требует конструктор PoolFactory. Возвращает адрес фабрики.
async function factoryOf(c, art, impl, reg, mev, tape) {
  const n = BigInt((await c.sm.getAccount(L.addr(LP))).nonce);
  const fac = getCreateAddress({ from: LP, nonce: n + 2n });
  const fm = await L.deploy(c, LP, FEE, ['address'], [fac]);
  const q = await L.deploy(c, LP, QUOTER, ['address'], [fac]);
  const cfg = [LP, LP, LP, LP, LP, reg, ZERO, tape, 100_000, fm, 50_000, mev, 50_000, q];
  const t = 'tuple(address,address,address,address,address,address,address,address,uint32,address,uint32,address,uint32,address)';
  const got = await L.deploy(c, LP, art, ['address', t], [impl, cfg]);
  if (got.toLowerCase() !== fac.toLowerCase()) throw new Error('НЕ ПРОШЛО: адрес фабрики не совпал с nonce');
  await must(c, LP, reg, REG.abi, 'registerTargetFactory', [fac]);
  return fac;
}

/// Пул фабрики fac токенов a / b с ликвидностью amt каждого от LP. Возвращает адрес.
async function poolOf(c, fac, facArt, a, b, amt) {
  const r = await must(c, LP, fac, facArt.abi, 'createPool', [a, b]);
  const pool = new Interface(facArt.abi).decodeFunctionResult('createPool', r.ret)[0];
  for (const t of [a, b]) await must(c, LP, t, ERC20.abi, 'transfer', [pool, amt]);
  await must(c, LP, pool, VPOOL.abi, 'mint', [LP]);
  return pool;
}

/// Мир: world.mjs + реестр, модуль MEV, лента, фабрики Volatile / Stable, пулы USDT/COIN (volatile) и USDT/COIN (stable).
async function env(art) {
  const e = await world(art);
  const { c, usdt, coin, ex } = e;
  const reg = await L.deploy(c, LP, REG, ['address', 'address', 'address'], [LP, ZERO, ZERO]);
  const mev = await L.deploy(c, LP, MEV, ['address', 'uint64', 'uint96', 'uint96'], [LP, 5_000_000n, 0n, 0n]);
  const tape = await L.deploy(c, LP, TAPE, ['address', 'uint32'], [LP, 60]);
  const vimpl = await L.deploy(c, LP, VPOOL);
  const simpl = await L.deploy(c, LP, SPOOL);
  const vfac = await factoryOf(c, VFAC, vimpl, reg, mev, tape);
  const sfac = await factoryOf(c, SFAC, simpl, reg, mev, tape);
  const vp = await poolOf(c, vfac, VFAC, usdt, coin, 10_000n * E18);
  const sp = await poolOf(c, sfac, SFAC, usdt, coin, 10_000n * E18);
  for (const t of [usdt, coin]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  await must(c, LP, coin, ERC20.abi, 'transfer', [OWNER, 10_000n * E18]);
  return { ...e, vfac, sfac, vp, sp };
}

/// Выход пула при цене газа g с вызывающим = исполнитель: [с пошлиной (getAmountOutWithTotalFee), только база (getAmountOut)].
async function quotes(e, pool, tin, amt, g) {
  const q = async (fn) => {
    const r = await L.call(e.c, e.ex, pool, PI.encodeFunctionData(fn, [amt, tin]), 0n, g);
    if (!r.ok) throw new Error(`${fn}: откат ${r.ret}`);
    return BigInt(r.ret);
  };
  return [await q('getAmountOutWithTotalFee(uint256,address)'), await q('getAmountOut(uint256,address)')];
}
const swaps = (r, pool) => r.logs.filter((l) => l.address.toLowerCase() === pool.toLowerCase() && l.topics[0] === PI.getEvent('Swap').topicHash)
  .map((l) => PI.decodeEventLog('Swap', l.data, l.topics));
const err = (r) => { try { return PI.parseError(r.ret)?.name ?? null; } catch { return null; } };

/// Обмен владельца через исполнитель шагом s при цене газа g; проверки A1 / A2. Возвращает полученное и газ.
async function swapCheck(e, s, tin, tout, amt, q, g, what) {
  const { c, ex } = e;
  const bad = await L.call(c, OWNER, ex, exe(tin, amt, tout, q + 1n, [s]), 0n, g);
  check(!bad.ok, `${what}: minOut = котировка + 1 — откат`);
  const ib = await bal(c, tin, OWNER);
  const ob = await bal(c, tout, OWNER);
  const r = await L.call(c, OWNER, ex, exe(tin, amt, tout, q, [s]), 0n, g);
  check(r.ok, `${what}: обмен прошёл (газ ${r.gas})`);
  const got = (await bal(c, tout, OWNER)) - ob;
  const ev = swaps(r, s[1]);
  const out = ev.length === 1 ? BigInt(ev[0].amount0Out) + BigInt(ev[0].amount1Out) : -1n;
  check(q > 0n && got === q && out === q, `${what}: владелец получил ровно getAmountOutWithTotalFee = amountOut события Swap (${got})`);
  check(ib - (await bal(c, tin, OWNER)) === amt && (await bal(c, tin, ex)) === 0n && (await bal(c, tout, ex)) === 0n,
    `${what}: списано ровно amountIn, на исполнителе пусто`);
  return { got, gas: r.gas };
}

/// Сценарии A1–A3. Возвращает запись (шаги A1 / A2 на коде out/). Провал — check бросает.
export async function aeroBasic() {
  const record = { note: 'EVM ethereumjs Cancun, contracts/out v5, официальный Aerodrome Basic (Dromos-Labs/metadex-public@79c8d5b6) — contracts/evmtest/aero_basic.mjs', cases: [] };
  console.log(`официальный Aerodrome: VolatilePool ${VPOOL.runtime.length / 2} байт, StablePool ${SPOOL.runtime.length / 2}, VolatilePoolFactory ${VFAC.runtime.length / 2}`);
  for (const [art, name] of [[W.out, 'out/'], [W.v2, 'с текстами']]) {
    const e = await env(art);
    const { usdt, coin, vp, sp } = e;
    const amt = 100n * E18;
    for (const [pool, kind] of [[vp, 'Volatile'], [sp, 'Stable']]) {
      for (const [tin, tout, dir] of [[usdt, coin, 'USDT → COIN'], [coin, usdt, 'COIN → USDT']]) {
        const [q, qb] = await quotes(e, pool, tin, amt, FREE);
        check(q === qb, `AERO_BASIC ${kind} ${dir} (${name}): без пошлины getAmountOutWithTotalFee = getAmountOut`);
        const { got, gas } = await swapCheck(e, step(pool, tin, tout), tin, tout, amt, q, FREE, `AERO_BASIC ${kind} ${dir} без пошлины (${name})`);
        if (art === W.out) record.cases.push({ kind: AERO, pool_kind: kind, pool, token_in: tin, token_out: tout, amount_in: amt.toString(), gas_price: FREE.gasPrice.toString(), base_fee: FREE.baseFee.toString(), got: got.toString(), gas: gas.toString() });
      }
    }
    for (const [tin, tout, dir] of [[usdt, coin, 'USDT → COIN'], [coin, usdt, 'COIN → USDT']]) {
      const [q, qb] = await quotes(e, vp, tin, amt, TAXED);
      check(q < qb, `AERO_BASIC Volatile ${dir} (${name}): с пошлиной MEV getAmountOutWithTotalFee (${q}) < getAmountOut (${qb})`);
      const sol = await L.call(e.c, OWNER, e.ex, exe(tin, amt, tout, 1n, [step(vp, tin, tout, 10000, SOLIDLY)]), 0n, TAXED);
      check(!sol.ok && err(sol) === 'K', `шаг SOLIDLY (3) с пошлиной MEV — откат ${err(sol)} (выход по базовой комиссии)`);
      const { got, gas } = await swapCheck(e, step(vp, tin, tout), tin, tout, amt, q, TAXED, `AERO_BASIC Volatile ${dir} с пошлиной MEV (${name})`);
      if (art === W.out) record.cases.push({ kind: AERO, pool_kind: 'Volatile', pool: vp, token_in: tin, token_out: tout, amount_in: amt.toString(), gas_price: TAXED.gasPrice.toString(), base_fee: TAXED.baseFee.toString(), got: got.toString(), gas: gas.toString() });
    }
    const [, qb] = await quotes(e, vp, usdt, amt, FREE);
    const ob = await bal(e.c, coin, OWNER);
    const sol = await L.call(e.c, OWNER, e.ex, exe(usdt, amt, coin, qb, [step(vp, usdt, coin, 10000, SOLIDLY)]), 0n, FREE);
    check(sol.ok && (await bal(e.c, coin, OWNER)) - ob === qb, `шаг SOLIDLY (3) без пошлины (${name}): проходит, получено = getAmountOut`);
  }
  {
    const e = await env(W.v2);
    const { c, ex, usdt, coin, w, pairCW, vp, vfac } = e;
    const ub = await bal(c, usdt, OWNER);
    const amt = 20n * E18;
    const two = await L.call(c, OWNER, ex, exe(usdt, amt, coin, 1n, [step(vp, usdt, coin, 5000), step(vp, usdt, coin)]), 0n, TAXED);
    const ev = swaps(two, vp);
    check(two.ok && ev.length === 2 && ub - (await bal(c, usdt, OWNER)) === amt && (await bal(c, usdt, ex)) === 0n && (await bal(c, coin, ex)) === 0n,
      'AERO_BASIC двумя долями с пошлиной MEV: второй шаг берёт вход с баланса исполнителя, на исполнителе пусто');
    const wb = await bal(c, w, OWNER);
    const r = await L.call(c, OWNER, ex, exe(usdt, 100n * E18, w, 1n, [step(vp, usdt, coin), v2Step(pairCW, coin, w)]), 0n, TAXED);
    check(r.ok && swaps(r, vp)[0]?.to.toLowerCase() === ex.toLowerCase() && (await bal(c, w, OWNER)) > wb && (await bal(c, coin, ex)) === 0n,
      'AERO_BASIC первым шагом: выход — исполнителю, затем пара V2 → WBNB владельцу');
    await must(c, LP, vfac, VFAC.abi, 'setPauseState', [true]);
    const ub2 = await bal(c, usdt, OWNER);
    const p = await L.call(c, OWNER, ex, exe(usdt, E18, coin, 0n, [step(vp, usdt, coin)]), 0n, FREE);
    check(!p.ok && err(p) === 'IsPaused' && (await bal(c, usdt, OWNER)) === ub2, `AERO_BASIC: фабрика на паузе — откат ${err(p)}, владелец при своих`);
  }
  {
    const e = await env(W.v4f);
    const r = await L.call(e.c, OWNER, e.ex, exe(e.usdt, E18, e.coin, 0n, [step(e.vp, e.usdt, e.coin)]), 0n, FREE);
    check(!r.ok && r.reason === 'kind', 'исполнитель v4 (out/v4): шаг AERO_BASIC (26) — откат «kind»');
  }
  return record;
}
