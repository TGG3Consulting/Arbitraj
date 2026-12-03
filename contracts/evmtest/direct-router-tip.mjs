// Offline BSC replay of two mined UR calls. GitHub supplies a loopback Anvil; public
// transaction data, runtime code and touched pre-block storage come from fixtures.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { gunzipSync } from 'node:zlib';
import { setTimeout as delay } from 'node:timers/promises';
import { AbiCoder, Interface, MaxUint256, keccak256, parseUnits, toQuantity } from 'ethers';

const files = new URL('../../tests/data/bsc_ur_tip/', import.meta.url);
const read = name => readFileSync(new URL(name, files));
const state = JSON.parse(gunzipSync(read('swap-prestate.json.gz')));
const simulations = JSON.parse(read('simulation.json'));
const abi = new Interface(['function execute(bytes,bytes[],uint256) payable']);
const erc20 = new Interface(['function balanceOf(address) view returns(uint256)']);
const coder = AbiCoder.defaultAbiCoder();
const wordTypes = ['address', 'address', 'uint256'];

// This is deliberately an independent encoder. Its hash must match the exact
// bytes tested by Rust's recorded_buy_and_sale_replay_the_exact_verified_call_bytes.
function tipped(tx, simulated, impossible, previousFloor) {
  const [commands, original, deadline] = abi.decodeFunctionData('execute', tx.input);
  const inputs = [...original];
  if (impossible || previousFloor !== undefined) {
    const [owner, token] = coder.decode(wordTypes, inputs.at(-1));
    inputs[inputs.length - 1] = coder.encode(wordTypes, [owner, token, previousFloor ?? MaxUint256]);
  }
  inputs.unshift(coder.encode(wordTypes, ['0x0000000000000000000000000000000000000000', simulated.payee, simulated.tip_wei]));
  const data = abi.encodeFunctionData('execute', ['0x05' + commands.slice(2), inputs, deadline]);
  if (previousFloor === undefined) assert.equal(keccak256(data), simulated[impossible ? 'impossible_floor' : 'tip'].calldata_keccak);
  return data;
}

// All RPC goes to a newly created, private loopback process, without a fork URL.
async function replay(name, captured, port) {
  const tx = JSON.parse(read(name));
  const sample = simulations.find(x => x.hash === tx.hash);
  assert.equal(sample.block, captured.block);
  assert.equal(sample.block_hash, captured.hash);
  const childTime = Number(BigInt(captured.timestamp));
  const child = spawn('anvil', ['--host','127.0.0.1','--port',String(port),'--silent',
    '--chain-id','56','--hardfork','cancun','--number',String(Number(BigInt(captured.block))),
    '--timestamp',String(childTime - 1),'--base-fee','0','--gas-price','0'], {stdio:['ignore','ignore','inherit']});
  const exited = once(child,'exit');
  let seq = 0;
  async function rpc(method, params = []) {
    const res = await fetch('http://127.0.0.1:' + port, {method:'POST', headers:{'Content-Type':'application/json'},
      body:JSON.stringify({jsonrpc:'2.0',id:++seq,method,params}), signal:AbortSignal.timeout(5000)});
    const body = await res.json();
    if (body.error) throw new Error(method + ': ' + body.error.message);
    return body.result;
  }
  async function balances() {
    const balance = async token => BigInt(await rpc('eth_call', [{to:token,data:erc20.encodeFunctionData('balanceOf',[tx.from])},'latest']));
    return {input:await balance(captured.inputToken),out:await balance(captured.out),
      recipient:BigInt(await rpc('eth_getBalance',[sample.payee,'latest']))};
  }
  try {
    for(let i=0;;i++) {
      try { assert.equal(await rpc('eth_chainId'),'0x38'); break; }
      catch(e) { if (i === 50 || child.exitCode !== null) throw e; await delay(100); }
    }
    for (const [address, account] of Object.entries(captured.accounts)) {
      const bytecode = state.code[account.codeHash];
      assert.equal(keccak256(bytecode), '0x' + account.codeHash);
      await rpc('anvil_setCode', [address,bytecode]);
      await rpc('anvil_setBalance',[address,account.balance]);
      if (BigInt(account.nonce)) await rpc('anvil_setNonce',[address,account.nonce]);
      for(const [slot,value] of Object.entries(account.storage)) await rpc('anvil_setStorageAt',[address, slot, value]);
    }
    assert.equal(await rpc('eth_getTransactionCount',[tx.from,'latest']),captured.nonce);
    assert.equal(keccak256(await rpc('eth_getCode',[tx.to,'latest'])),sample.router_runtime_hash);
    await rpc('anvil_impersonateAccount',[tx.from]);
    const initial = await balances();
    const previousBuy = name === 'beldex-call.json' ? JSON.parse(read('beldex-buy-quantity.json')) : null;
    if (previousBuy) assert.equal(previousBuy.tx,tx.hash);
    let ordinary;
    for (const variant of ['bare','paid','reverted', ...(previousBuy ? ['old-request-floor'] : [])]) {
      const before = await rpc('evm_snapshot');
      try {
        await rpc('evm_setNextBlockTimestamp',[childTime]);
        const bare = {from:tx.from,to:tx.to,data:tx.input,value:tx.value,nonce:captured.nonce,gas:'0x2dc6c0',gasPrice:'0x0'};
        const oldFloor = variant === 'old-request-floor' ? parseUnits(previousBuy.requested_qty,previousBuy.decimals) : undefined;
        if (oldFloor !== undefined) assert(initial.out + ordinary.received < oldFloor);
        const paid = {...bare,data:tipped(tx,sample,variant === 'reverted',oldFloor),value:toQuantity(BigInt(sample.tip_wei))};
        const receiptHash = await rpc('eth_sendTransaction',[variant === 'bare' ? bare : paid]);
        let receipt;
        for (let attempt = 0; attempt < 50 && !receipt; attempt++) {
          receipt = await rpc('eth_getTransactionReceipt',[receiptHash]);
          if (!receipt) await delay(100);
        }
        assert(receipt, 'local transaction was not mined: ' + receiptHash);
        assert.equal(receipt.status, ['reverted','old-request-floor'].includes(variant) ? '0x0' : '0x1');
        const after = await balances();
        assert.equal(after.recipient - initial.recipient,variant === 'paid' ? BigInt(sample.tip_wei) : 0n);
        const flow = {spent:initial.input-after.input,received:after.out-initial.out};
        if (variant === 'bare') {
          assert(flow.spent > 0n && flow.received > 0n);
          ordinary = flow;
        } else {
          assert.deepEqual(flow,variant === 'paid' ? ordinary : {spent:0n,received:0n});
        }
        await assert.rejects(rpc('eth_sendTransaction',[variant === 'bare' ? paid : bare]),/nonce too low|nonce has already been used|NonceTooLow/i);
        assert.deepEqual(await balances(),after);
        console.log(name,variant,'gasUsed',Number(BigInt(receipt.gasUsed)),'sent',flow.spent.toString(),
          'received',flow.received.toString(),'paidWei',(after.recipient-initial.recipient).toString());
      } finally { assert.equal(await rpc('evm_revert',[before]),true); }
    }
  } finally {
    if (child.exitCode === null) child.kill();
    await exited;
  }
}
let port = 19565;
for (const [file, recorded] of Object.entries(state.cases)) await replay(file, recorded, port++);
