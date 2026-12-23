// Файл: contracts/evmtest/v4native_ur.mjs
// Что делает: решение 584 (T-584-UR-NET) — четыре клетки нативного шага Universal Router (вариант A) в EVM на КОДАХ ИЗ СЕТИ по
//   их адресам: Universal Router, Permit2, PoolManager V4 (или Vault / CLPoolManager / BinPoolManager), обёртка —
//   tests/data/v4native_codes_2026-12-23 (keccak = запись) и vendor WETH9 / WBNB. Пулы — синтетические (как v4native_env.mjs).
//   Сети: Ethereum (UR 2.1.2), BSC (UR Uniswap 2.0; UR PancakeSwap Infinity — CL и Bin).
//   U0) кодировщик v4native_urenc.mjs = записи З3 / ЗИ3 байт в байт;
//   U1) pay_first: обёртка → токен;  U2) recv_first: токен → обёртка;
//   U3) pay_next (путь): токен → нативная → другой токен — два нативных пула одним execute;
//   U4) recv_next: токен → токен (ERC-20 пул, выход на роутере) → нативная → обёртка кошельку.
//   В каждой: минимум + 1 — откат, получено = выход события Swap последнего пула = пробный выход, ETH кошелька не тронут,
//   у роутера ETH / обёртка / токены = 0.
//   Последняя строка «ВСЕ ПРОВЕРКИ ПРОШЛИ» — успех; ошибка — «НЕ ПРОШЛО: …» и код выхода ≠ 0.
// Кто вызывает: CI — .github/workflows/v7-executor.yml.
// От чего зависит: lib.mjs, world.mjs, v4native_{env, inf, urenc}.mjs, tests/data (коды и записи).
// Настройки: нет.
import { hexToBytes } from '@ethereumjs/util';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import * as N from './v4native_env.mjs';
import * as I from './v4native_inf.mjs';
import * as E from './v4native_urenc.mjs';

const { check, must } = L;
const { E18, OWNER, LP, ERC20 } = W;
const P2 = ['function approve(address token, address spender, uint160 amount, uint48 expiration)'];

/// Код из сети — на его адрес. Возвращает адрес. Ошибка — исключение (keccak ≠ записи).
async function put(c, net, name) {
  const n = N.netCode(net, name);
  await c.sm.putContractCode(L.addr(n.at), hexToBytes(n.code));
  return n.at;
}

/// Цепь сети: обёртка, токены, фикстура ликвидности, роутер и Permit2 из сети, разрешения кошелька (обёртка, оба токена).
async function world(net, router, permit2) {
  const c = await L.chain({ strict: true });
  for (const a of [OWNER, LP]) await L.fund(c, a, 10n ** 30n);
  const [weth, code] = net === 'ethereum' ? [N.WETH_AT, N.WETH9_CODE] : [I.WBNB_AT, I.WBNB_CODE];
  await c.sm.putContractCode(L.addr(weth), hexToBytes(code));
  const usdt = await L.deploy(c, LP, ERC20, ['uint256'], [10n ** 30n]);
  const coin = await L.deploy(c, LP, ERC20, ['uint256'], [10n ** 30n]);
  const lp = await L.deploy(c, LP, N.NLP);
  for (const t of [usdt, coin]) {
    await must(c, LP, t, ERC20.abi, 'transfer', [lp, 10n ** 27n]);
    await must(c, LP, t, ERC20.abi, 'transfer', [OWNER, 10n ** 24n]);
  }
  await must(c, OWNER, weth, N.WETH9_ABI, 'deposit', [], 1_000n * E18);
  const [ur, p2] = [await put(c, net, router), await put(c, `${net}_permit2`, permit2)];
  for (const t of [weth, usdt, coin]) {
    await must(c, OWNER, t, ERC20.abi, 'approve', [p2, 2n ** 256n - 1n]);
    await must(c, OWNER, p2, P2, 'approve', [t, ur, 2n ** 160n - 1n, 2n ** 48n - 1n]);
  }
  return { c, usdt, coin, lp, weth, ur };
}

/// Одна клетка: build(min) — команды без проверки баланса; mgr, abi — менеджер последнего пула; side — индекс выхода.
async function cell(e, tag, build, tin, amt, tout, mgr, abi, side) {
  const { c, ur } = e;
  const before = await W.bal(c, tout, OWNER);
  const data = (m, floor) => E.execute(build(m), OWNER, tout, before + floor, W.FAR);
  await c.sm.checkpoint();
  const probe = await L.call(c, OWNER, ur, data(1n, 1n));
  const out = (await W.bal(c, tout, OWNER)) - before;
  await c.sm.revert();
  check(probe.ok && out > 0n, `${tag}: пробный обмен прошёл (${probe.reason ?? 'ok'}), выход ${out}`);
  const step = await L.call(c, OWNER, ur, data(out + 1n, out));
  check(!step.ok && step.ret.endsWith((out + 1n).toString(16).padStart(64, '0') + out.toString(16).padStart(64, '0')),
    `${tag}: минимум шага + 1 — откат «мало» (${out + 1n}, ${out})`);
  const floor = await L.call(c, OWNER, ur, data(out, out + 1n));
  check(!floor.ok && floor.ret.includes('a3281672'), `${tag}: BALANCE_CHECK_ERC20 + 1 — откат BalanceTooLow`);
  const [eth, inB] = [await L.balance(c, OWNER), await W.bal(c, tin, OWNER)];
  const r = await L.call(c, OWNER, ur, data(out, out));
  const got = (await W.bal(c, tout, OWNER)) - before;
  const ev = N.swaps(r, mgr, abi);
  check(r.ok && got === out && ev.at(-1)?.[side] === got, `${tag}: получено ${got} = выход события Swap (газ ${r.gas})`);
  check(inB - (await W.bal(c, tin, OWNER)) === amt && (await L.balance(c, OWNER)) === eth, `${tag}: списан ровно вход, ETH кошелька цел`);
  check(await N.empty(e, [ur]), `${tag}: у роутера ETH / обёртка / токены = 0`);
}

/// U1–U4: a, b — нативные пулы (token — их токен), x — пул двух ERC-20 (вход coin, выход токен a).
async function cells(e, tag, a, b, x) {
  const { c, weth, coin } = e;
  const nat = (p, ...v) => E.native(p, weth, p.token, ...v, OWNER);
  await cell(e, `${tag} U1 pay_first`, (m) => nat(a, true, E18 / 10n, m, true, true), weth, E18 / 10n, a.token, a.mgr, a.abi, 1);
  await cell(e, `${tag} U2 recv_first`, (m) => nat(a, false, E18, m, true, true), a.token, E18, weth, a.mgr, a.abi, 0);
  if (b.token !== a.token) {
    await cell(e, `${tag} U3 путь из двух нативных пулов`, (m) => [...nat(a, false, E18, 1n, true, false),
      ...nat(b, true, E.ALL, m, false, true)], a.token, E18, b.token, b.mgr, b.abi, 1);
  }
  const zf = BigInt(coin) < BigInt(a.token);
  await cell(e, `${tag} U4 recv_next`, (m) => [...E.plain(x, coin, a.token, zf, E18 / 10n, 1n),
    ...nat(a, false, E.ALL, m, false, true)], coin, E18 / 10n, weth, a.mgr, a.abi, 0);
  check(await N.empty({ ...e, c }, [e.ur]), `${tag}: у роутера пусто`);
}

/// Uniswap V4: PoolManager сети, роутер router (hop — 2.1.1+).
async function uniswap(net, router, hop, tag) {
  const e = await world(net, router, 'permit2');
  const { c, usdt, coin, lp } = e;
  const pm = await put(c, net, 'pm_uniswap_v4');
  const [kU, kC] = [N.v4Key(N.ZERO, usdt), N.v4Key(N.ZERO, coin)];
  const [u0, u1] = N.sort(usdt, coin);
  const kX = N.v4Key(u0, u1);
  await N.pool(c, pm, lp, kU, 600n, 1n);
  await N.pool(c, pm, lp, kC, 10n, 1n);
  await N.pool(c, pm, lp, kX, u0 === usdt ? 1n : 60n, u0 === usdt ? 60n : 1n);
  const p = (key, token) => ({ fam: 'v4', key, hop, token, mgr: pm, abi: N.PM.abi });
  await cells(e, tag, p(kU, usdt), p(kC, coin), p(kX));
}

/// PancakeSwap Infinity: Vault и менеджеры сети; нативные CL и Bin — один токен (USDT), путь из двух пулов — в записи ЗИ3.
async function infinity() {
  const e = await world('bsc', 'ur_pancake_infinity', 'permit2_pancake');
  const m = await I.netManagers(e.c);
  const k = await I.infPools(e.c, m.vault, e.lp, e.usdt, e.coin, 10n ** 24n, 600n, m);
  const p = (fam, key, mgr, abi) => ({ fam, key, hop: false, token: e.usdt, mgr, abi });
  const [cl, bin] = [p('infinity_cl', k.kc, m.clpm, I.CLPM.abi), p('infinity_bin', k.kb, m.binpm, I.BINPM.abi)];
  const x = p('infinity_cl', k.ke, m.clpm, I.CLPM.abi);
  await cells(e, 'BSC UR Infinity CL', cl, cl, x);
  await cells(e, 'BSC UR Infinity Bin', bin, bin, x);
}

for (const [name, hop] of [['ethereum', true], ['bsc_uniswap', false], ['bsc_infinity', false]]) {
  check(E.sameAsRecord(name, hop) >= 16, `U0: кодировщик = запись ${name} байт в байт`);
}
await uniswap('ethereum', 'ur_uniswap_2_1_2', true, 'Ethereum UR 2.1.2');
await uniswap('bsc', 'ur_uniswap', false, 'BSC UR Uniswap 2.0');
await infinity();
console.log('ВСЕ ПРОВЕРКИ ПРОШЛИ');
