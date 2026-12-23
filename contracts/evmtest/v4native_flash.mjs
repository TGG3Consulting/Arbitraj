// Файл: contracts/evmtest/v4native_flash.mjs
// Что делает: решение 584 (Б) — займ FlashCycle с исполнителем v7 (код в сети, out/v7) на окружении flash_env.mjs
//   (официальные Balancer V2 / V3, PoolManager Uniswap V4, Vault Infinity; пары PancakeSwap; WETH9):
//   L1) заёмщик (out/flash, код не меняется) создаёт исполнитель v7 из кода создания-аргумента: исполнитель =
//       заёмщик.create(1), его движок = исполнитель.create(1) с кодом v6, модуль = исполнитель.create(2) с кодом модуля;
//       owner исполнителя = заёмщик, owner заёмщика = кошелёк (у кошелька 0 базы);
//   L2) круг USDT →(пара V2)→ WETH →(нативный пул Uniswap V4 ETH/USDT, шаг UNI_V4 через модуль)→ USDT на займе у
//       Balancer V2, Balancer V3 и Infinity: прибыль кошельку = разности баланса, minProfit = прибыль + 1 — «profit»
//       не проходит, на заёмщике и исполнителе пусто (токены и натив);
//   L3) кредитор Uniswap V4 + шаг UNI_V4 того же PoolManager — откат AlreadyUnlocked() (как C4 flash_cases.mjs);
//   L4) дополнение И: круг USDT →(пара V2)→ WBNB →(нативный пул Infinity CL BNB/USDT, шаг INF_CL через модуль)→ USDT на
//       займе у Balancer V2 — прибыль кошельку, пусто; кредитор Infinity + шаг Infinity того же Vault — откат
//       LockerAlreadySet (бот такого кредитора не берёт: quote/flash_pick.rs исключает Vault шага).
// Кто вызывает: contracts/evmtest/v4native.mjs.
// От чего зависит: lib.mjs, world.mjs, flash_env.mjs, v4native_env.mjs, v4native_inf.mjs, contracts/out/flash/*.
// Настройки: нет.
import { getCreateAddress, id } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import * as F from './flash_env.mjs';
import * as N from './v4native_env.mjs';
import * as I from './v4native_inf.mjs';

const { check, must, view } = L;
const { E18, OWNER, LP, ERC20 } = W;
const AMT = 60n * E18;
const same = (a, b) => a.toLowerCase() === b.toLowerCase();

/// Займ с исполнителем v7 сборки art (код в сети).
export async function flashV7(art) {
  const ex = { bin: art.front.bin, runtime: art.front.runtime, abi: art.front.abi };
  const e = await F.flashWorld(ex);
  const { c, fl, fex, usdt, w, pm } = e;
  check((await F.code(c, fl)) === F.pinned.runtime, 'L1: код заёмщика = out/flash (развёрнут с кодом создания v7, EIP-3860)');
  check(same(await view(c, fl, F.FLASH.abi, 'executor'), fex) && (await F.code(c, fex)) === art.front.runtime, 'L1: исполнитель = заёмщик.create(1), код фронта v7');
  const eng = getCreateAddress({ from: fex, nonce: 1 });
  const mod = getCreateAddress({ from: fex, nonce: 2 });
  check(same(await view(c, fex, art.front.abi, 'engine'), eng) && (await F.code(c, eng)) === N.v6engine, 'L1: движок = исполнитель.create(1), код v6');
  check(same(await view(c, fex, art.front.abi, 'native4'), mod) && (await F.code(c, mod)) === art.module.runtime, 'L1: модуль = исполнитель.create(2)');
  check(same(await view(c, fex, art.front.abi, 'owner'), fl) && same(await view(c, fl, F.FLASH.abi, 'owner'), OWNER), 'L1: owner исполнителя = заёмщик, заёмщика = кошелёк');
  // Нативный пул ETH/USDT дороже пары (700 против 600 USDT за WETH) — круг прибыльный.
  const lp = await L.deploy(c, LP, N.NLP);
  await must(c, LP, usdt, ERC20.abi, 'transfer', [lp, 1_000_000n * E18]);
  const key = N.v4Key(N.ZERO, usdt);
  await N.pool(c, pm, lp, key, 700n, 1n, 1_000n * E18);
  const steps = [W.v2Step(e.pair, usdt, w), N.uniStep(pm, key, w, usdt)];
  const call = N.exe(art, usdt, AMT, usdt, AMT, steps);
  check((await W.bal(c, usdt, OWNER)) === 0n, 'L1: у кошелька 0 USDT до кругов');
  for (const k of ['balancer_v2', 'balancer_v3', 'pancake_infinity']) {
    const l = F.loan(F.KIND[k], e.lenders[k], usdt, AMT);
    await c.sm.checkpoint();
    const b0 = await W.bal(c, usdt, OWNER);
    const t = await L.call(c, OWNER, fl, F.flashData(l, call, 0n));
    const profit = (await W.bal(c, usdt, OWNER)) - b0;
    await c.sm.revert();
    check(t.ok && profit > 0n, `L2 ${k}: пробный круг с нативным шагом прошёл (${t.reason ?? 'ok'}), прибыль ${profit}`);
    const bad = await L.call(c, OWNER, fl, F.flashData(l, call, profit + 1n));
    check(!bad.ok, `L2 ${k}: minProfit = прибыль + 1 — откат`);
    const r = await L.call(c, OWNER, fl, F.flashData(l, call, profit));
    const ev = F.cycleDone(r, fl);
    check(r.ok && (await W.bal(c, usdt, OWNER)) - b0 === profit && ev && ev.profit === profit, `L2 ${k}: круг прошёл, кошелёк +${profit} USDT, CycleDone (газ ${r.gas})`);
    check((await F.dust(e, [fl, fex, eng, mod])) === 0n, `L2 ${k}: на заёмщике, исполнителе, движке и модуле пусто`);
  }
  const already = id('AlreadyUnlocked()').slice(0, 10);
  const r = await L.call(c, OWNER, fl, F.flashData(F.loan(F.KIND.uniswap_v4, pm, usdt, AMT), call, 0n));
  check(!r.ok && String(r.ret).startsWith(already), 'L3: кредитор Uniswap V4 + нативный шаг UNI_V4 того же PoolManager — откат AlreadyUnlocked()');
  await infinityLoan(e, art, eng, mod);
}

/// L4: займ с нативным шагом Infinity CL (Vault займа flash_env — e.inf).
async function infinityLoan(e, art, eng, mod) {
  const { c, fl, fex, usdt, w, inf } = e;
  const lp = await L.deploy(c, LP, N.NLP);
  await must(c, LP, usdt, ERC20.abi, 'transfer', [lp, 1_000_000n * E18]);
  const { kc } = await I.infPools(c, inf, lp, usdt, null, 2_000n * E18, 700n);
  const call = N.exe(art, usdt, AMT, usdt, AMT, [W.v2Step(e.pair, usdt, w), I.infStep(I.INF_CL, inf, kc, w, usdt)]);
  const b0 = await W.bal(c, usdt, OWNER);
  const r = await L.call(c, OWNER, fl, F.flashData(F.loan(F.KIND.balancer_v2, e.lenders.balancer_v2, usdt, AMT), call, 1n));
  const ev = F.cycleDone(r, fl);
  check(r.ok && ev && (await W.bal(c, usdt, OWNER)) - b0 === ev.profit && ev.profit > 0n, `L4: круг с нативным шагом Infinity CL на займе Balancer V2 — кошелёк +${ev?.profit} USDT (газ ${r.gas})`);
  check((await F.dust(e, [fl, fex, eng, mod])) === 0n, 'L4: на заёмщике, исполнителе, движке и модуле пусто');
  const locker = id('LockerAlreadySet(address)').slice(0, 10);
  const x = await L.call(c, OWNER, fl, F.flashData(F.loan(F.KIND.pancake_infinity, inf, usdt, AMT), call, 0n));
  check(!x.ok && String(x.ret).startsWith(locker), 'L4: кредитор Infinity + нативный шаг Infinity того же Vault — откат LockerAlreadySet');
}
