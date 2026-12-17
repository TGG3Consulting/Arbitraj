// Файл: contracts/evmtest/flash.mjs
// Что делает: EVM-тест контракта-заёмщика FlashCycle (проект DEX↔DEX, 14.2; И1–И3, И5, И7, И12, И15 до развёртывания;
//   К1, К2, К10, К11) на EVM ethereumjs Cancun с пределами EIP-170 / EIP-3860 и ОФИЦИАЛЬНЫМ кодом кредиторов:
//   F1) out/flash = компиляция FlashCycle.sol по настройкам build-flash.mjs; код в сети ≤ EIP-170;
//   F2) для исполнителя v5 (out/) и v6 (out/v6/): заёмщик развёрнут кошельком (код создания с кодом исполнителя ≤ EIP-3860),
//       код заёмщика = out/flash, исполнитель = заёмщик.create(1), его код = артефакт байт в байт, owner исполнителя =
//       заёмщик, owner заёмщика = кошелёк, слоты 0 / 1 = owner / executor; у v6 движок = исполнитель.create(1) и его код;
//   F3) цикл USDT →(V2)→ COIN →(V3)→ WBNB →(V2)→ USDT на займе у каждого из четырёх видов (balancer_v2, balancer_v3 —
//       unlock(balancerV3Flash(inner)), uniswap_v4, pancake_infinity): у кошелька 0 USDT до цикла (И12), прибыль = прирост
//       USDT кошелька = CycleDone.profit, комиссия 0; minProfit = прибыль + 1 — откат «profit»; на заёмщике и исполнителе
//       ни одного токена шагов и ни одного wei (И2);
//   F4) v6: чаевые канала через executeWithTip исполнителя от заёмщика (msg.value = чаевые; получатель +чаевые, событие
//       ChannelTipPaid исполнителя); msg.value ≠ чаевые — «value»;
//   отказные сценарии (И3, И4, И5, К1, К2, И1 — у официальных кредиторов) — flash_cases.mjs (запускается отсюда).
//   Пишет tests/data/flash_v1_evm_2026-12-17/flash_evm.json (размеры кода, газ цикла по видам кредиторов и версиям).
// Кто вызывает: CI — задача flash-evm (.github/workflows/tests.yml) после contracts/build-flash.mjs:
//   `cd contracts/evmtest && npm ci && node flash.mjs`.
// От чего зависит: lib.mjs, world.mjs, flash_env.mjs, flash_cases.mjs, contracts/out/flash/*, contracts/out/, out/v6/.
// Настройки: нет.

import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { Interface, getCreateAddress } from 'ethers';
import { hexToBytes, bytesToBigInt } from '@ethereumjs/util';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import * as F from './flash_env.mjs';
import { flashCases } from './flash_cases.mjs';

const { check, view } = L;
const { E18, OWNER, OTHER, exe, bal } = W;
const AMT = 60n * E18;
const record = { solc: L.solc08.version(), sizes: {}, gas: {} };

// F1
check(F.pinned.runtime === F.FLASH.runtime && F.pinned.bin === F.FLASH.bin, 'F1: out/flash = компиляция FlashCycle.sol (build-flash.mjs)');
record.sizes.runtime = F.FLASH.runtime.length / 2;
record.sizes.creation = F.FLASH.bin.length / 2;
check(record.sizes.runtime <= 24576, `F1: код заёмщика в сети ${record.sizes.runtime} байт ≤ EIP-170`);

const slot = async (c, a, n) => bytesToBigInt(await c.sm.getContractStorage(L.addr(a), hexToBytes('0x' + n.toString(16).padStart(64, '0'))));
const same = (a, b) => a.toLowerCase() === b.toLowerCase();

/// Цикл на займе у кредитора вида k (мир e, данные чаевых tip). Возвращает: { r, profit } успешного вызова.
async function cycle(e, k, tip = null) {
  const { c, usdt, fl } = e;
  const l = F.loan(F.KIND[k], e.lenders[k], usdt, AMT);
  const call = exe(usdt, AMT, usdt, AMT, e.up);
  const value = tip ? tip.wei : 0n;
  const mk = (min) => tip ? F.flashData(l, call, min, tip.to, tip.wei) : F.flashData(l, call, min);
  await c.sm.checkpoint();
  const b0 = await bal(c, usdt, OWNER);
  const t = await L.call(c, OWNER, fl, mk(0n), value);
  const profit = (await bal(c, usdt, OWNER)) - b0;
  await c.sm.revert();
  check(t.ok && profit > 0n, `${k}: пробный цикл прошёл (${t.reason ?? 'ok'}), прибыль ${profit}`);
  const bad = await L.call(c, OWNER, fl, mk(profit + 1n), value);
  check(!bad.ok && bad.reason === 'profit', `${k}: minProfit = прибыль + 1 — откат «profit»`);
  const r = await L.call(c, OWNER, fl, mk(profit), value);
  const ev = F.cycleDone(r, fl);
  check(r.ok && (await bal(c, usdt, OWNER)) - b0 === profit, `${k}: цикл прошёл, кошелёк +${profit} USDT (газ ${r.gas})`);
  check(ev && same(ev.lender, e.lenders[k]) && ev.amount === AMT && ev.fee === 0n && ev.profit === profit, `${k}: CycleDone (кредитор, сумма, комиссия 0, прибыль)`);
  check((await F.dust(e, [fl, e.fex])) === 0n, `${k}: на заёмщике и исполнителе пусто (токены шагов и натив)`);
  return { r, profit };
}

for (const [name, art] of [['v5', W.out], ['v6', F.v6]]) {
  const e = await F.flashWorld(art);
  const { c, fl, fex } = e;
  // F2
  check((await F.code(c, fl)) === F.pinned.runtime, `${name}: код заёмщика в сети = out/flash (развёрнут кошельком, EIP-3860)`);
  check(same(await view(c, fl, F.FLASH.abi, 'executor'), fex), `${name}: executor() = заёмщик.create(1)`);
  check((await F.code(c, fex)) === art.runtime, `${name}: код исполнителя = артефакт байт в байт`);
  check(same(await view(c, fex, art.abi, 'owner'), fl) && same(await view(c, fl, F.FLASH.abi, 'owner'), OWNER), `${name}: owner исполнителя = заёмщик, owner заёмщика = кошелёк`);
  check((await slot(c, fl, 0)) === BigInt(OWNER) && (await slot(c, fl, 1)) === BigInt(fex), `${name}: слот 0 = кошелёк, слот 1 = исполнитель`);
  if (art === F.v6) {
    const eng = await view(c, fex, art.abi, 'engine');
    check(same(eng, getCreateAddress({ from: fex, nonce: 1 })) && (await F.code(c, eng)) === F.v6engine, 'v6: движок = исполнитель.create(1), код = артефакт');
  }
  check((await bal(c, e.usdt, OWNER)) === 0n, `${name}: у кошелька 0 USDT до циклов (И12)`);
  // F3
  record.gas[name] = {};
  for (const k of ['balancer_v2', 'balancer_v3', 'uniswap_v4', 'pancake_infinity']) {
    record.gas[name][k] = Number((await cycle(e, k)).r.gas);
  }
  if (art === F.v6) {
    // F4
    const tip = { to: OTHER, wei: 375000000000000n };
    const before = await L.balance(c, OTHER);
    const bad = await L.call(c, OWNER, fl, F.flashData(F.loan(F.KIND.uniswap_v4, e.pm, e.usdt, AMT), exe(e.usdt, AMT, e.usdt, AMT, e.up), 0n, tip.to, tip.wei), tip.wei - 1n);
    check(!bad.ok && bad.reason === 'value', 'v6: msg.value ≠ чаевые — «value»');
    const { r } = await cycle(e, 'uniswap_v4', tip);
    const topic = new Interface(art.abi).getEvent('ChannelTipPaid').topicHash;
    check((await L.balance(c, OTHER)) - before === tip.wei && r.logs.some((x) => same(x.address, fex) && x.topics[0] === topic), 'v6: чаевые executeWithTip от заёмщика — получатель +чаевые, ChannelTipPaid');
    record.gas.v6.uniswap_v4_tip = Number(r.gas);
  } else {
    record.cases = await flashCases(e);
  }
}

const dir = join(L.here, '..', '..', 'tests', 'data', 'flash_v1_evm_2026-12-17');
mkdirSync(dir, { recursive: true });
writeFileSync(join(dir, 'flash_evm.json'), JSON.stringify(record, null, 2) + '\n');
console.log('ВСЕ ПРОВЕРКИ ПРОШЛИ');
