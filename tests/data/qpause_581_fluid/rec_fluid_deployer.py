# Запись решения 581 (Fluid DEX Lite): код ядра и адреса AddressCalcs(DEPLOYER_CONTRACT, nonce) на блоке H
# через публичный узел Ethereum (только чтение). Запуск из этой папки: python rec_fluid_deployer.py (нужен rpc.py рядом).
import json,gzip,hashlib,sys
sys.path.insert(0,'../qpause_581_llamma')
from rpc import *
CORE='0xbbcb91440523216e2b87052a99f69c604a7b6e00'
H=int(rpc('eth_blockNumber',[]),16)-4
blk=rpc('eth_getBlockByNumber',[hex(H),False]); tag={'blockHash':blk['hash'],'requireCanonical':True}
code=rpc('eth_getCode',[CORE,tag])
dep=bytes.fromhex(code[2:])[9337+12:9337+32]
def calc(n):
    if n<=0x7f: data=bytes([0xd6,0x94])+dep+bytes([n])
    elif n<=0xff: data=bytes([0xd7,0x94])+dep+bytes([0x81,n])
    else: data=bytes([0xd8,0x94])+dep+bytes([0x82])+n.to_bytes(2,'big')
    return '0x'+k(data)[12:].hex()
ns=[1,2,127,128,255,256,300]
codes=batch([('eth_getCode',[calc(n),tag]) for n in ns])
out={'source':'https://ethereum-rpc.publicnode.com (только чтение)','block':H,'hash':blk['hash'],'core':CORE,'code':code,
     'nonces':[{'nonce':n,'address':calc(n),'codeBytes':(len(c)-2)//2} for n,c in zip(ns,codes)],
     'deploymentArgs':'deployments/mainnet/FluidDexLite.json args[2] = 0x4EC7b668BAF70d4A4b0FC7941a7708A07b6d45Be'}
name=f'fluid_deployer_{H}.json.gz'
with gzip.GzipFile(name,'wb',mtime=0) as f: f.write(json.dumps(out,sort_keys=True).encode())
print(name, hashlib.sha256(open(name,'rb').read()).hexdigest(), [x['codeBytes'] for x in out['nonces']])
