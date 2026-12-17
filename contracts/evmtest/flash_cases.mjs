// Файл: contracts/evmtest/flash_cases.mjs
// Что делает: отказные и граничные сценарии заёмщика FlashCycle (проект DEX↔DEX, 14.2) на мире flash_env.mjs с
//   исполнителем v5 (официальные Balancer V2 / V3, Uniswap V4, PancakeSwap Infinity):
//   C1) вход: не владелец — «owner»; msg.value ≠ чаевые — «value»; срок прошёл — «deadline»; execCall не execute / выход ≠
//       база / вход ≠ сумма займа — «call»; неизвестный вид — «kind»;
//   C2) И3: посторонний зовёт каждый из шести колбэков — «callback»; чужой займ Balancer V2 на адрес заёмщика —
//       «callback»; поддельный кредитор: повторный колбэк, колбэк не позван, данные не те, колбэк другого вида — откат;
//   C3) И1 у официальных кредиторов: контроль (возврат ровно) проходит, «вернул на 1 wei меньше» — откат (Balancer V2 /
//       V3, Uniswap V4, Infinity); цикл вернул меньше займа (обратный круг) — откат исполнителя, кошелёк при своих;
//   C4) И4: кредитор Uniswap V4 и шаг UNI_V4 того же PoolManager — откат (AlreadyUnlocked); тот же круг у Infinity — проходит;
//   C5) налоговая база (налог 1 % при выдаче займа) — «received»;
//   C6) К1 / К2: на заёмщике заранее лежат промежуточные токены шагов (COIN, WBNB), на заёмщике и исполнителе — по 1 wei
//       натива (как от selfdestruct; исполнитель выметает его заёмщику — receive открыт) — цикл проходит, всё ушло
//       кошельку, на обоих пусто (остаток на самом исполнителе исполнитель тратит следующим шагом — его не подкладываем);
//   C7) И5: комиссия Balancer V2 0,05 % (ProtocolFeesCollector, роль через Authorizer) — maxFee = комиссия − 1 — «fee»;
//       maxFee = комиссия — проходит, CycleDone.fee = mulUp(сумма, 0,05 %), сборщик комиссий +комиссия, кошелёк +прибыль.
// Кто вызывает: contracts/evmtest/flash.mjs.
// От чего зависит: lib.mjs, world.mjs, flash_env.mjs.
// Настройки: нет.

import { Interface, id } from 'ethers';
import * as L from './lib.mjs';
import * as W from './world.mjs';
import * as F from './flash_env.mjs';

const { check, must, view, coder } = L;
const { E18, OWNER, LP, OTHER, ERC20, exe, bal } = W;
const AMT = 60n * E18;
const LOAN = 'tuple(uint8,address,address,uint256,uint256,uint256)';

/// Сценарии C1–C7. Принимает: мир flash_env.mjs (v5). Возвращает: { fee_bv2, gas_fee_bv2 } для записи.
export async function flashCases(e) {
  const { c, usdt, coin, w, fl, fex, pm, inf, bv2, bv3 } = e;
  const v4 = (amt = AMT, max = 0n, dl = W.FAR) => F.loan(F.KIND.uniswap_v4, pm, usdt, amt, max, dl);
  const good = exe(usdt, AMT, usdt, AMT, e.up);
  const fail = async (from, data, why, text, value = 0n) => {
    const r = await L.call(c, from, fl, data, value);
    // review-1 (небл.): why — текст причины или проверка отката целиком (C3, C4 — причина, а не любой откат).
    const hit = why === null || (typeof why === 'function' ? why(r) : r.reason === why);
    check(!r.ok && hit, `${text} (${r.reason}; ${String(r.ret ?? '').slice(0, 10)})`);
  };
  // C1
  await fail(OTHER, F.flashData(v4(), good), 'owner', 'C1: не владелец — «owner»');
  await fail(OWNER, F.flashData(v4(), good), 'value', 'C1: msg.value ≠ чаевые — «value»', 1n);
  c.ts = 1000n;
  await fail(OWNER, F.flashData(v4(AMT, 0n, 999n), good), 'deadline', 'C1: срок займа прошёл — «deadline»');
  c.ts = undefined;
  await fail(OWNER, F.flashData(v4(), exe(usdt, AMT, coin, 1n, e.up)), 'call', 'C1: выход execCall ≠ база — «call»');
  await fail(OWNER, F.flashData(v4(), exe(usdt, AMT - 1n, usdt, AMT, e.up)), 'call', 'C1: вход execCall ≠ сумма займа — «call»');
  await fail(OWNER, F.flashData(v4(), W.nat(false, usdt, AMT, usdt, AMT, e.up)), 'call', 'C1: executeNative вместо execute — «call»');
  await fail(OWNER, F.flashData([9, pm, usdt, AMT, 0n, W.FAR], good), 'kind', 'C1: неизвестный вид кредитора — «kind»');
  // C2
  const d0 = coder.encode([LOAN, 'bytes', 'address', 'uint256'], [v4(), good, OTHER, 0n]);
  const FI = F.FI;
  const cbs = [['executeOperation', [usdt, AMT, 0n, fl, d0]], ['receiveFlashLoan', [[usdt], [AMT], [0n], d0]],
    ['balancerV3Flash', [d0]], ['unlockCallback', [d0]], ['lockAcquired', [d0]], ['onMorphoFlashLoan', [AMT, d0]]];
  for (const [fn, args] of cbs) {
    const r = await L.call(c, OTHER, fl, FI.encodeFunctionData(fn, args));
    check(!r.ok && r.reason === 'callback', `C2: посторонний зовёт ${fn} — «callback»`);
  }
  const V2I = new Interface(['function flashLoan(address,address[],uint256[],bytes)']);
  const alien = await L.call(c, OTHER, bv2, V2I.encodeFunctionData('flashLoan', [fl, [usdt], [AMT], d0]));
  check(!alien.ok && alien.reason === 'callback', `C2: чужой займ Balancer V2 на адрес заёмщика — «callback» (${alien.reason})`);
  for (const [mode, text] of [[0, 'повторный колбэк'], [1, 'кредитор не позвал колбэк'], [2, 'данные колбэка не те'], [3, 'колбэк другого вида']]) {
    const fake = await L.deploy(c, LP, F.FAKE, ['uint8'], [mode]);
    await must(c, LP, usdt, ERC20.abi, 'transfer', [fake, 1_000n * E18]);
    await fail(OWNER, F.flashData([F.KIND.uniswap_v4, fake, usdt, AMT, 0n, W.FAR], good), 'callback', `C2: поддельный кредитор — ${text} — «callback»`);
  }
  // C3
  const sr = await L.deploy(c, LP, F.SHORT);
  const tries = [['balancer_v2', 'bv2', (s) => [bv2, usdt, AMT, s]], ['balancer_v3', 'bv3', (s) => [bv3, usdt, AMT, s]],
    ['uniswap_v4', 'single', (s) => [pm, true, usdt, AMT, s]], ['pancake_infinity', 'single', (s) => [inf, false, usdt, AMT, s]]];
  for (const [k, fn, args] of tries) {
    const ok = await L.send(c, LP, sr, F.SHORT.abi, fn, args(0n));
    const short = await L.send(c, LP, sr, F.SHORT.abi, fn, args(1n));
    check(ok.ok && !short.ok, `C3: ${k} — возврат ровно проходит, на 1 wei меньше — откат кредитора (${short.reason})`);
  }
  const b0 = await bal(c, usdt, OWNER);
  // Исполнитель собран со strip revert (build.mjs, build-v6.mjs): его require — откат без данных; проверки заёмщика и
  // кредиторов — с текстом / своей ошибкой. Пустые данные отката = откатил исполнитель (minOut), не заёмщик.
  await fail(OWNER, F.flashData(v4(), exe(usdt, AMT, usdt, AMT, e.down)), (r) => r.ret === '0x', 'C3: цикл вернул меньше займа — откат исполнителя (без данных, strip revert)');
  check((await bal(c, usdt, OWNER)) === b0 && (await F.dust(e, [fl, fex])) === 0n, 'C3: кошелёк при своих, на заёмщике и исполнителе пусто');
  // C4
  const key = await F.v4Pool(e);
  const uni = [19, pm, usdt, coin, 10000, coder.encode([F.V4KEY], [key])];
  const circle = exe(usdt, AMT, usdt, AMT, [uni, W.v2Step(e.pairCU, coin, usdt)]);
  const already = id('AlreadyUnlocked()').slice(0, 10);
  await fail(OWNER, F.flashData(v4(), circle), (r) => String(r.ret).startsWith(already), 'C4: кредитор Uniswap V4 + шаг UNI_V4 того же PoolManager — откат AlreadyUnlocked()');
  const viaInf = await L.call(c, OWNER, fl, F.flashData(F.loan(F.KIND.pancake_infinity, inf, usdt, AMT), circle));
  check(viaInf.ok, `C4: тот же круг на займе у Infinity — проходит (${viaInf.reason ?? 'ok'})`);
  // C5
  const tax = await L.deploy(c, LP, F.TAX, ['uint256'], [10n ** 30n]);
  await must(c, LP, tax, F.TAX.abi, 'transfer', [pm, 1_000n * E18]);
  const tl = F.loan(F.KIND.uniswap_v4, pm, tax, 100n * E18);
  await fail(OWNER, F.flashData(tl, exe(tax, 100n * E18, tax, 100n * E18, [W.v2Step(e.pairCU, tax, coin)])), 'received', 'C5: налоговая база — «received»');
  // C6
  await must(c, LP, coin, ERC20.abi, 'transfer', [fl, E18]);
  await must(c, LP, w, W.WETH.abi, 'transfer', [fl, E18]);
  await L.setBalance(c, fl, 1n);
  await L.setBalance(c, fex, 1n);
  const [oc, ow, on] = [await bal(c, coin, OWNER), await bal(c, w, OWNER), await L.balance(c, OWNER)];
  const left = await L.call(c, OWNER, fl, F.flashData(F.loan(F.KIND.pancake_infinity, inf, usdt, AMT), good));
  check(left.ok, `C6: цикл с остатками токенов шагов на заёмщике и 1 wei на заёмщике и исполнителе — проходит (${left.reason ?? 'ok'})`);
  check((await bal(c, coin, OWNER)) - oc === E18 && (await bal(c, w, OWNER)) - ow === E18 && (await L.balance(c, OWNER)) - on === 2n,
    'C6: промежуточные токены и натив ушли кошельку');
  check((await F.dust(e, [fl, fex])) === 0n, 'C6: на заёмщике и исполнителе пусто');
  // C7
  const pfc = await view(c, bv2, [{ type: 'function', name: 'getProtocolFeesCollector', inputs: [], outputs: [{ type: 'address' }], stateMutability: 'view' }], 'getProtocolFeesCollector');
  const action = await view(c, pfc, F.PFC, 'getActionId', [id('setFlashLoanFeePercentage(uint256)').slice(0, 10)]);
  await must(c, LP, e.auth2, [{ type: 'function', name: 'grantRole', inputs: [{ type: 'bytes32' }, { type: 'address' }], outputs: [], stateMutability: 'nonpayable' }], 'grantRole', [action, LP]);
  const pct = 5n * 10n ** 14n;
  await must(c, LP, pfc, F.PFC, 'setFlashLoanFeePercentage', [pct]);
  const fee = (AMT * pct - 1n) / E18 + 1n; // FixedPoint.mulUp (balancer-v2-monorepo pkg/solidity-utils/contracts/math/FixedPoint.sol)
  const feeCall = exe(usdt, AMT, usdt, AMT + fee, e.up);
  const bl = (max) => F.loan(F.KIND.balancer_v2, bv2, usdt, AMT, max);
  await fail(OWNER, F.flashData(bl(fee - 1n), feeCall), 'fee', 'C7: комиссия Balancer V2 > maxFee — «fee»');
  const ob = await bal(c, usdt, OWNER);
  const cb = await bal(c, usdt, pfc);
  const paid = await L.call(c, OWNER, fl, F.flashData(bl(fee), feeCall));
  const ev = F.cycleDone(paid, fl);
  check(paid.ok && ev?.fee === fee, `C7: maxFee = комиссия — проходит, CycleDone.fee = ${fee} (${paid.reason ?? 'ok'})`);
  // Vault V2 переводит полученную комиссию сборщику (FlashLoans.sol _payFeeAmount) — сборщик +комиссия.
  check((await bal(c, usdt, pfc)) - cb === fee && (await bal(c, usdt, OWNER)) - ob === ev.profit, 'C7: сборщик комиссий +комиссия, кошелёк +прибыль');
  check((await F.dust(e, [fl, fex])) === 0n, 'C7: на заёмщике и исполнителе пусто');
  return { fee_bv2: fee.toString(), gas_fee_bv2: Number(paid.gas) };
}
