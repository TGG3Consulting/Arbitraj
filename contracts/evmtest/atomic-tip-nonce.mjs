// Execute five distinct, validly signed variants against identical pre-trade state.
import assert from 'node:assert/strict';
import { VM } from '@ethereumjs/vm';
import { TransactionFactory } from '@ethereumjs/tx';
import { Interface, Wallet, getBytes } from 'ethers';
import { addr, artifact, balance, deploy, fund, must } from './lib.mjs';
import { E18, ERC20, OWNER, OTHER, LP, bal, exe, v2Step, world } from './world.mjs';

const art = artifact('out/v6');
const { c, usdt, coin, w, pairCU } = await world(art, {strict: true});
const signer = Wallet.createRandom();
await fund(c, signer.address, 100n * E18);
const executor = await deploy(c, signer.address, art, ['address'], [w]);
await must(c, OWNER, usdt, ERC20.abi, 'transfer', [signer.address, 50n * E18]);
await must(c, signer.address, usdt, ERC20.abi, 'approve', [executor, 50n * E18]);
const vm = await VM.create({stateManager:c.sm, common:c.evm.common});
const nonce = Number((await c.sm.getAccount(addr(signer.address))).nonce);
const swap = exe(usdt,E18,coin,1n,[v2Step(pairCU,usdt,coin)]);
const impossible = exe(usdt,E18,coin,1000000n*E18,[v2Step(pairCU,usdt,coin)]);
const abi = new Interface(art.abi);
const pay = (data, recipient, amount) => abi.encodeFunctionData('executeWithTip',[data,recipient,amount]);
const cases = [
  {name:'bare', data:swap},
  {name:'first', data:pay(swap,OTHER,111n), value:111n},
  {name:'second', data:pay(swap,LP,333n), value:333n},
  {name:'cancel', to:signer.address, data:'0x'},
  {name:'revert', data:pay(impossible,OTHER,111n), value:111n},
];
for (const x of cases) {
  const raw = await signer.signTransaction({type:0,chainId:1,nonce,to:x.to ?? executor,
    data:x.data,value:x.value ?? 0n,gasLimit:800000n,gasPrice:10000000000n});
  x.tx = TransactionFactory.fromSerializedData(getBytes(raw), {common:vm.common});
}
const first = await balance(c,OTHER);
const second = await balance(c,LP);
const tokens = await bal(c,coin,signer.address);
for (const winner of cases) {
  await c.sm.checkpoint();
  try {
    const receipt = await vm.runTx({tx:winner.tx});
    assert.equal(Boolean(receipt.execResult.exceptionError),winner.name === 'revert');
    assert.equal((await c.sm.getAccount(addr(signer.address))).nonce,BigInt(nonce+1));
    assert.equal(await balance(c,OTHER)-first,winner.name==='first'?111n:0n);
    assert.equal(await balance(c,LP)-second,winner.name==='second'?333n:0n);
    assert.equal(await bal(c,coin,signer.address)>tokens,!['cancel','revert'].includes(winner.name));
    for (const loser of cases) {
      await assert.rejects(vm.runTx({tx:loser.tx}), /nonce/i, winner.name+' consumed the nonce for '+loser.name);
    }
    assert.equal(await balance(c,OTHER)-first,winner.name==='first'?111n:0n);
    assert.equal(await balance(c,LP)-second,winner.name==='second'?333n:0n);
  } finally {
    await c.sm.revert();
  }
}
