// Файл: contracts/evmtest/curve_eth.mjs
// Что делает: T488-03 — шаг CURVE_ETH (28) исполнителя ArbExecutor v5 с ОФИЦИАЛЬНЫМ кодом Curve: curvefi/curve-factory@f389123
//   contracts/Factory.vy и contracts/implementations/plain-2/Plain2ETH.vy (vendor/curve-factory, без изменений, хеши —
//   vendor/SHA256SUMS), собранные Vyper 0.2.15 (строка «# @version» файлов) скриптом curve_eth_build.py в
//   vendor/curve-factory/build/*.json; здесь сверяется SHA-256 исходников с записанным в build/*.json. Пул — как в сети:
//   Factory(получатель комиссий) → set_plain_implementations(2, [Plain2ETH]) → deploy_plain_pool(…, [ETH 0xEeee…, COIN],
//   A 200, комиссия 0,04 %, тип 1 = ETH) — прокси create_forwarder_to + initialize; ликвидность — add_liquidity{value}.
//   Котировка — get_dy пула. Монета шага на стороне ETH — WBNB-обёртка исполнителя (world.mjs; в сетях Base / Ethereum —
//   WETH из конструктора, та же логика deposit / withdraw).
//   C1) обе стороны на коде contracts/out/ и на сборке с текстами: ETH → COIN (обёртка.withdraw → exchange{value}) и
//       COIN → ETH (approve → exchange → ETH от пула → обёртка.deposit): владелец получил ровно get_dy = tokens_bought
//       события TokenExchange, списано ровно amountIn, на исполнителе нет ни ETH, ни обёртки, ни COIN, разрешение пулу 0;
//       minOut + 1 — откат;
//   C2) двумя долями и первым шагом перед парой V2;
//   C3) защита: ethIn в data при входе не обёрткой (COIN) — откат (withdraw у COIN нет), владелец при своих; индексы
//       data не по токенам шага (ETH → COIN с i = 1) — откат; исполнитель v4 (out/v4) — «kind».
// Кто вызывает: contracts/evmtest/v5steps.mjs (из run.mjs).
// От чего зависит: lib.mjs, world.mjs, vendor/curve-factory (build/*.json).
// Настройки: нет.

import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { Interface } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';

const { check, must, view, coder } = L;
const { E18, OWNER, LP, ERC20, world, v2Step, exe, bal } = W;
const CURVE_ETH = 28;
const ETH = '0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE';
const ZERO = '0x' + '00'.repeat(20);
const vend = join(L.here, 'vendor', 'curve-factory');
/// Сборка Vyper из build/*.json; SHA-256 исходника должен совпасть с записанным (иначе сборка о другом тексте).
const built = (name) => {
  const j = JSON.parse(readFileSync(join(vend, 'build', `${name}.json`), 'utf8'));
  const sha = createHash('sha256').update(readFileSync(join(vend, j.source), 'utf8')).digest('hex');
  if (sha !== j.source_sha256) throw new Error(`НЕ ПРОШЛО: ${j.source} — SHA-256 исходника ≠ build/${name}.json`);
  return { abi: j.abi, bin: j.bytecode.slice(2), vyper: j.vyper };
};
const FAC = built('Factory');
const POOL = built('Plain2ETH');
const PI = new Interface(POOL.abi);
const EX = 'exchange(int128,int128,uint256,uint256)';
const step = (pool, tin, tout, i, j, ethIn, bps = 10000) => [CURVE_ETH, pool, tin, tout, bps, coder.encode(['int128', 'int128', 'bool'], [i, j, ethIn])];

/// Мир: world.mjs (исполнитель art) + фабрика Curve, пул ETH/COIN (по 1 000 каждого от LP), обёртка и COIN владельца.
async function env(art) {
  const e = await world(art);
  const { c, coin, w, ex } = e;
  const fac = await L.deploy(c, LP, FAC, ['address'], [LP]);
  const impl = await L.deploy(c, LP, POOL);
  await must(c, LP, fac, FAC.abi, 'set_plain_implementations', [2, [impl, ...Array(9).fill(ZERO)]]);
  const dp = 'deploy_plain_pool(string,string,address[4],uint256,uint256,uint256,uint256)';
  const r = await must(c, LP, fac, FAC.abi, dp, ['ETH/COIN', 'EC', [ETH, coin, ZERO, ZERO], 200, 4_000_000, 1, 0]);
  const pool = new Interface(FAC.abi).decodeFunctionResult(dp, r.ret)[0];
  await must(c, LP, coin, ERC20.abi, 'approve', [pool, 10n ** 30n]);
  await must(c, LP, pool, POOL.abi, 'add_liquidity(uint256[2],uint256)', [[1_000n * E18, 1_000n * E18], 0n], 1_000n * E18);
  await must(c, OWNER, w, W.WETH.abi, 'deposit', [], 1_000n * E18);
  for (const t of [w, coin]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  return { ...e, fac, pool };
}

const bought = (r, pool) => r.logs.filter((l) => l.address.toLowerCase() === pool.toLowerCase() && l.topics[0] === PI.getEvent('TokenExchange').topicHash)
  .map((l) => PI.decodeEventLog('TokenExchange', l.data, l.topics));
const dy = async (e, i, j, amt) => BigInt(await view(e.c, e.pool, POOL.abi, 'get_dy', [i, j, amt]));
/// Остатков на исполнителе нет: ни ETH, ни обёртки, ни COIN.
const empty = async (e) => (await L.balance(e.c, e.ex)) === 0n && (await bal(e.c, e.w, e.ex)) === 0n && (await bal(e.c, e.coin, e.ex)) === 0n;

/// Сценарии C1–C3. Возвращает запись (шаги C1 на коде out/). Провал — check бросает.
export async function curveEth() {
  const record = { note: `EVM ethereumjs Cancun, contracts/out v5, официальный Curve Plain2ETH (curvefi/curve-factory@f389123, Vyper ${POOL.vyper}) — contracts/evmtest/curve_eth.mjs`, cases: [] };
  console.log(`официальный Curve: Plain2ETH ${POOL.bin.length / 2} байт кода создания, Factory ${FAC.bin.length / 2}`);
  for (const [art, name] of [[W.out, 'out/'], [W.v2, 'с текстами']]) {
    const e = await env(art);
    const { c, ex, w, coin, pool } = e;
    check(BigInt(await view(c, pool, POOL.abi, 'coins', [0])) === BigInt(ETH), `CURVE_ETH (${name}): пул фабрики, coins[0] = ETH (0xEeee…)`);
    const amt = 10n * E18;
    for (const [tin, tout, i, j, ethIn, dir] of [[w, coin, 0, 1, true, 'ETH → COIN'], [coin, w, 1, 0, false, 'COIN → ETH']]) {
      const q = await dy(e, i, j, amt);
      const s = step(pool, tin, tout, i, j, ethIn);
      const bad = await L.call(c, OWNER, ex, exe(tin, amt, tout, q + 1n, [s]));
      check(!bad.ok && (art === W.out ? bad.ret === '0x' : bad.reason === 'minOut'), `CURVE_ETH ${dir} (${name}): minOut = get_dy + 1 — откат`);
      const ib = await bal(c, tin, OWNER);
      const ob = await bal(c, tout, OWNER);
      const r = await L.call(c, OWNER, ex, exe(tin, amt, tout, q, [s]));
      check(r.ok, `CURVE_ETH ${dir} (${name}): обмен прошёл (газ ${r.gas})`);
      const got = (await bal(c, tout, OWNER)) - ob;
      const ev = bought(r, pool);
      check(q > 0n && got === q && ev.length === 1 && BigInt(ev[0].tokens_bought) === q && BigInt(ev[0].tokens_sold) === amt,
        `CURVE_ETH ${dir} (${name}): владелец получил ровно get_dy = tokens_bought события TokenExchange (${got})`);
      check(ib - (await bal(c, tin, OWNER)) === amt, `CURVE_ETH ${dir} (${name}): списано ровно amountIn`);
      check((await empty(e)) && BigInt(await view(c, coin, ERC20.abi, 'allowance', [ex, pool])) === 0n,
        `CURVE_ETH ${dir} (${name}): на исполнителе нет ни ETH, ни обёртки, ни COIN; разрешение пулу 0`);
      if (art === W.out) record.cases.push({ kind: CURVE_ETH, pool, token_in: tin, token_out: tout, data: s[5], amount_in: amt.toString(), got: got.toString(), gas: r.gas.toString() });
    }
  }
  {
    const e = await env(W.v2);
    const { c, ex, w, coin, pool, usdt, pairCU } = e;
    const wb = await bal(c, w, OWNER);
    const amt = 4n * E18;
    const two = await L.call(c, OWNER, ex, exe(w, amt, coin, 1n, [step(pool, w, coin, 0, 1, true, 5000), step(pool, w, coin, 0, 1, true)]));
    const ev = bought(two, pool);
    check(two.ok && ev.length === 2 && BigInt(ev[0].tokens_sold) === amt / 2n && BigInt(ev[1].tokens_sold) === amt / 2n
      && wb - (await bal(c, w, OWNER)) === amt && (await empty(e)), 'CURVE_ETH двумя долями (50 % + остаток): на исполнителе пусто');
    const ub = await bal(c, usdt, OWNER);
    const r = await L.call(c, OWNER, ex, exe(w, E18, usdt, 1n, [step(pool, w, coin, 0, 1, true), v2Step(pairCU, coin, usdt)]));
    check(r.ok && bought(r, pool).length === 1 && (await bal(c, usdt, OWNER)) > ub && (await empty(e)),
      'CURVE_ETH первым шагом: выход COIN — исполнителю (следующий шаг), затем пара V2 → USDT владельцу');
  }
  {
    const e = await env(W.v2);
    const { c, ex, w, coin, pool } = e;
    const cb = await bal(c, coin, OWNER);
    const wrong = await L.call(c, OWNER, ex, exe(coin, E18, w, 0n, [step(pool, coin, w, 1, 0, true)]));
    check(!wrong.ok && (await bal(c, coin, OWNER)) === cb, 'CURVE_ETH: ethIn при входе не обёрткой (COIN) — откат, владелец при своих');
    const wb = await bal(c, w, OWNER);
    const idx = await L.call(c, OWNER, ex, exe(w, E18, coin, 0n, [step(pool, w, coin, 1, 0, true)]));
    check(!idx.ok && (await bal(c, w, OWNER)) === wb, 'CURVE_ETH: индексы data не по токенам шага (ETH с i = 1) — откат, владелец при своих');
  }
  {
    const e = await env(W.v4f);
    const r = await L.call(e.c, OWNER, e.ex, exe(e.w, E18, e.coin, 0n, [step(e.pool, e.w, e.coin, 0, 1, true)]));
    check(!r.ok && r.reason === 'kind', 'исполнитель v4 (out/v4): шаг CURVE_ETH (28) — откат «kind»');
  }
  return record;
}
