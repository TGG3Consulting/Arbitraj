// Файл: contracts/evmtest/balancerv3_buf.mjs
// Что делает: T488-03 — шаг BALANCER_V3_BUF (27) исполнителя ArbExecutor v5 с ОФИЦИАЛЬНЫМ кодом хранилища Balancer V3
//   (развёрнутый код 20241204-v3-vault и WeightedPoolFactory 20241205 из balancer-deployments@b55dc2b8 — как balancerv3.mjs,
//   решение 458) и ОФИЦИАЛЬНЫМ ERC4626 OpenZeppelin 5.0.2 (vendor/openzeppelin-contracts-5.0.2) в роли обёрток пула.
//   Буферы — fixtures/BalancerV3Buf.sol (initializeBuffer + settle, как BufferRouter); котировка — тот же файл (quote:
//   WRAP → swap → UNWRAP официальным хранилищем). Курс обёрток ≠ 1: в обёртку подложен базовый токен (доход ERC4626).
//   F1) на коде contracts/out/ и на сборке с текстами: USDT → COIN (пул wUSDT/COIN, wIn), COIN → USDT (wOut), USDT → COIN
//       (пул wUSDT/wCOIN, wIn и wOut): владелец получил ровно котировку хранилища, списано ровно amountIn, события Wrap /
//       Unwrap и Swap хранилища — по шагу, на исполнителе пусто (ни базовых, ни обёрток), разрешений хранилищу нет;
//       minOut + 1 — откат;
//   F2) двумя долями и первым шагом перед парой V2;
//   F3) защита: обёртка с другим базовым токеном (wCOIN при входе USDT) — откат BalanceNotSettled, владелец при своих; буфер не
//       инициализирован — откат BufferNotInitialized; обе обёртки 0 — откат («buf» у сборки с текстами); исполнитель v4
//       (out/v4) — «kind».
// Кто вызывает: contracts/evmtest/v5steps.mjs (из run.mjs).
// От чего зависит: lib.mjs, world.mjs, balancerv3.mjs (vaultOf, poolOf), fixtures/BalancerV3Buf.sol, vendor/*.
// Настройки: нет.

import { join } from 'node:path';
import { Interface } from 'ethers';
import { hexToBytes, bytesToHex } from '@ethereumjs/util';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import { vaultOf, poolOf, WPF, LPF, VI, MONTH } from './balancerv3.mjs';

const { check, must, view, coder } = L;
const { E18, OWNER, LP, OTHER, ERC20, world, v2Step, exe, bal } = W;
const BUF = 27;
const ZERO = '0x' + '00'.repeat(20);
const remap = [['@openzeppelin/contracts/', '../vendor/openzeppelin-contracts-5.0.2/contracts/']];
const FX = join(L.here, 'fixtures');
const WRAP = L.compile(L.solc08, FX, 'BalancerV3Buf.sol', 'Erc4626Fixture', W.opt, remap);
const BLP = L.compile(L.solc08, FX, 'BalancerV3Buf.sol', 'BalancerV3BufLp', W.opt, remap);
const step = (vault, pool, tin, tout, wIn, wOut, bps = 10000) => [BUF, vault, tin, tout, bps, coder.encode(['address', 'address', 'address'], [pool, wIn, wOut])];
const err = (r) => { try { return VI.parseError(r.ret)?.name ?? null; } catch { return null; } };

/// Обёртка ERC4626 токена t: LP вносит dep, подкладывает yieldAmt (курс > 1). Возвращает адрес.
async function wrapOf(c, t, dep, yieldAmt) {
  const w = await L.deploy(c, LP, WRAP, ['address'], [t]);
  await must(c, LP, t, ERC20.abi, 'approve', [w, 10n ** 30n]);
  await must(c, LP, w, WRAP.abi, 'deposit', [dep, LP]);
  await must(c, LP, t, ERC20.abi, 'transfer', [w, yieldAmt]);
  return w;
}

/// Мир: world.mjs + хранилище, обёртки wUSDT / wCOIN с буферами, пулы wUSDT/COIN и wUSDT/wCOIN, буфер-LP.
async function env(art, initBuf = true) {
  const e = await world(art);
  const { c, usdt, coin, ex } = e;
  const vault = await vaultOf(c);
  const wpf = await L.deploy(c, LP, WPF, ['address', 'uint32', 'string', 'string'], [vault, 4n * 12n * MONTH, 'f', 'p']);
  const lp = await L.deploy(c, LP, LPF);
  const blp = await L.deploy(c, LP, BLP);
  const wU = await wrapOf(c, usdt, 50_000n * E18, 5_000n * E18);
  const wC = await wrapOf(c, coin, 50_000n * E18, 2_500n * E18);
  for (const t of [usdt, coin, wU, wC]) {
    await must(c, LP, t, ERC20.abi, 'transfer', [lp, 20_000n * E18]);
    await must(c, LP, t, ERC20.abi, 'transfer', [blp, 2_000n * E18]);
  }
  const p1 = await poolOf(c, vault, wpf, lp, wU, coin, 10_000n * E18, 1);
  const p2 = await poolOf(c, vault, wpf, lp, wU, wC, 10_000n * E18, 2);
  if (initBuf) for (const w of [wU, wC]) await must(c, LP, blp, BLP.abi, 'initBuffer', [vault, w, 1_000n * E18, 1_000n * E18]);
  for (const t of [usdt, coin]) await must(c, OWNER, t, ERC20.abi, 'approve', [ex, 10n ** 30n]);
  await must(c, LP, coin, ERC20.abi, 'transfer', [OWNER, 10_000n * E18]);
  return { ...e, vault, blp, wU, wC, p1, p2 };
}

/// Котировка хранилищем (quote при tx.origin = 0; состояние откатывается). Ошибки: исключение при откате.
async function quote(e, pool, tIn, tOut, wIn, wOut, amt) {
  await e.c.sm.checkpoint();
  const r = await e.c.evm.runCall({ caller: L.addr(OTHER), origin: L.addr(ZERO), to: L.addr(e.blp), gasLimit: 30_000_000n,
    data: hexToBytes(new Interface(BLP.abi).encodeFunctionData('quoteBuf', [e.vault, pool, tIn, tOut, wIn, wOut, amt])) });
  await e.c.sm.revert();
  if (r.execResult.exceptionError) throw new Error(`quoteBuf: откат ${bytesToHex(r.execResult.returnValue)}`);
  return BigInt(coder.decode(['uint256'], bytesToHex(r.execResult.returnValue))[0]);
}

const events = (r, vault, name) => r.logs.filter((l) => l.address.toLowerCase() === vault.toLowerCase() && l.topics[0] === VI.getEvent(name).topicHash)
  .map((l) => VI.decodeEventLog(name, l.data, l.topics));
const empty = async (e) => {
  for (const t of [e.usdt, e.coin, e.wU, e.wC]) if ((await bal(e.c, t, e.ex)) !== 0n || BigInt(await view(e.c, t, ERC20.abi, 'allowance', [e.ex, e.vault])) !== 0n) return false;
  return true;
};

/// Сценарии F1–F3. Возвращает запись (шаги F1 на коде out/). Провал — check бросает.
export async function balancerv3Buf() {
  const record = { note: 'EVM ethereumjs Cancun, contracts/out v5, официальный Vault V3 (balancer-deployments@b55dc2b8) + ERC4626 OZ 5.0.2 — contracts/evmtest/balancerv3_buf.mjs', cases: [] };
  for (const [art, name] of [[W.out, 'out/'], [W.v2, 'с текстами']]) {
    const e = await env(art);
    const { c, ex, usdt, coin, vault, wU, wC, p1, p2 } = e;
    check(await view(c, vault, VI.fragments, 'isERC4626BufferInitialized', [wU]), `BALANCER_V3_BUF (${name}): буфер wUSDT инициализирован в официальном хранилище`);
    const amt = 100n * E18;
    const cases = [
      [p1, usdt, coin, wU, coin, wU, ZERO, 'USDT → COIN (wIn)', 1, 0],
      [p1, coin, usdt, coin, wU, ZERO, wU, 'COIN → USDT (wOut)', 0, 1],
      [p2, usdt, coin, wU, wC, wU, wC, 'USDT → COIN (wIn и wOut)', 1, 1],
    ];
    for (const [pool, tin, tout, pIn, pOut, wIn, wOut, dir, nw, nu] of cases) {
      const q = await quote(e, pool, pIn, pOut, wIn, wOut, amt);
      const s = step(vault, pool, tin, tout, wIn, wOut);
      const bad = await L.call(c, OWNER, ex, exe(tin, amt, tout, q + 1n, [s]));
      check(!bad.ok && (art === W.out ? bad.ret === '0x' : bad.reason === 'minOut'), `BALANCER_V3_BUF ${dir} (${name}): minOut = котировка + 1 — откат`);
      const ib = await bal(c, tin, OWNER);
      const ob = await bal(c, tout, OWNER);
      const r = await L.call(c, OWNER, ex, exe(tin, amt, tout, q, [s]));
      check(r.ok, `BALANCER_V3_BUF ${dir} (${name}): обмен прошёл (газ ${r.gas})`);
      const got = (await bal(c, tout, OWNER)) - ob;
      const [sw, wr, uw] = ['Swap', 'Wrap', 'Unwrap'].map((n) => events(r, vault, n));
      check(q > 0n && got === q && sw.length === 1 && wr.length === nw && uw.length === nu,
        `BALANCER_V3_BUF ${dir} (${name}): владелец получил ровно котировку хранилища (${got}); Swap 1, Wrap ${nw}, Unwrap ${nu}`);
      check(ib - (await bal(c, tin, OWNER)) === amt && (nw === 0 || BigInt(wr[0].depositedUnderlying) === amt),
        `BALANCER_V3_BUF ${dir} (${name}): списано ровно amountIn${nw ? ', в буфер обёрнуто ровно оно' : ''}`);
      check(await empty(e), `BALANCER_V3_BUF ${dir} (${name}): на исполнителе пусто (базовые и обёртки), разрешений хранилищу нет`);
      if (art === W.out) record.cases.push({ kind: BUF, vault, pool, token_in: tin, token_out: tout, data: s[5], amount_in: amt.toString(), got: got.toString(), gas: r.gas.toString() });
    }
  }
  {
    const e = await env(W.v2);
    const { c, ex, usdt, coin, w, pairCW, vault, wU, p1 } = e;
    const ub = await bal(c, usdt, OWNER);
    const amt = 20n * E18;
    const two = await L.call(c, OWNER, ex, exe(usdt, amt, coin, 1n, [step(vault, p1, usdt, coin, wU, ZERO, 5000), step(vault, p1, usdt, coin, wU, ZERO)]));
    const wr = events(two, vault, 'Wrap');
    check(two.ok && wr.length === 2 && BigInt(wr[0].depositedUnderlying) === amt / 2n && BigInt(wr[1].depositedUnderlying) === amt / 2n
      && ub - (await bal(c, usdt, OWNER)) === amt && (await empty(e)), 'BALANCER_V3_BUF двумя долями (50 % + остаток): на исполнителе пусто');
    const wb = await bal(c, w, OWNER);
    const r = await L.call(c, OWNER, ex, exe(usdt, 100n * E18, w, 1n, [step(vault, p1, usdt, coin, wU, ZERO), v2Step(pairCW, coin, w)]));
    check(r.ok && (await bal(c, w, OWNER)) > wb && (await empty(e)), 'BALANCER_V3_BUF первым шагом: выход — исполнителю, затем пара V2 → WBNB владельцу');
  }
  {
    const e = await env(W.v2);
    const { c, ex, usdt, coin, vault, wC, p2 } = e;
    const ub = await bal(c, usdt, OWNER);
    // Пул wUSDT/wCOIN, вход USDT, wIn = wCOIN (базовый — COIN): хранилище берёт долг в COIN, settle — в USDT (ArbExecutor.sol, BALANCER_V3_BUF).
    const fo = await L.call(c, OWNER, ex, exe(usdt, E18, e.wU, 0n, [step(vault, p2, usdt, e.wU, wC, ZERO)]));
    check(!fo.ok && err(fo) === 'BalanceNotSettled' && (await bal(c, usdt, OWNER)) === ub,
      `BALANCER_V3_BUF: обёртка с другим базовым токеном (wCOIN при входе USDT) — откат ${err(fo)}, владелец при своих`);
    const z = await L.call(c, OWNER, ex, exe(usdt, E18, coin, 0n, [step(vault, p2, usdt, coin, ZERO, ZERO)]));
    check(!z.ok && z.reason === 'buf', 'BALANCER_V3_BUF: обе обёртки 0 — откат «buf»');
  }
  {
    const e = await env(W.v2, false);
    const r = await L.call(e.c, OWNER, e.ex, exe(e.usdt, E18, e.coin, 0n, [step(e.vault, e.p1, e.usdt, e.coin, e.wU, ZERO)]));
    check(!r.ok && err(r) === 'BufferNotInitialized', `BALANCER_V3_BUF: буфер не инициализирован — откат ${err(r)}`);
  }
  {
    const e = await env(W.v4f);
    const r = await L.call(e.c, OWNER, e.ex, exe(e.usdt, E18, e.coin, 0n, [step(e.vault, e.p1, e.usdt, e.coin, e.wU, ZERO)]));
    check(!r.ok && r.reason === 'kind', 'исполнитель v4 (out/v4): шаг BALANCER_V3_BUF (27) — откат «kind»');
  }
  return record;
}
