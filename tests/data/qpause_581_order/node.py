# Запись решения 581 (Б1): один блок узла Ethereum — ответы на вызовы, как их задаёт загрузчик бота. Используют rec_order.py
# и order_kinds.py. Ключ ответа — (контракт, данные): вызов из multicall пишется отдельно, поэтому запись годится для
# любой раскладки вызовов по пачкам. null — откат контракта.
import sys,os
sys.path.insert(0,'../qpause_581_llamma')
import rpc as r
from rpc import sel,enc_u,k
class Block:
    def __init__(s,number):
        s.head=r.rpc('eth_getBlockByNumber',[hex(number),False]); s.head.pop('transactions',None); s.head.pop('withdrawals',None); s.head.pop('logsBloom',None)
        s.hash=s.head['hash']; s.tag={'blockHash':s.hash,'requireCanonical':True}; s.calls={}; s.code={}; s.storage={}
    def views(s,asks):
        """asks: [(адрес, данные без 0x)] → [hex | None]"""
        new=[a for a in dict.fromkeys((t.lower(),d.lower()) for t,d in asks) if a not in s.calls]
        for a,x in zip(new,r.batch([r.call(t,d,s.tag) for t,d in new]) if new else []):
            if not isinstance(x,str):
                e=(x or {}).get('error') or {}
                if e.get('code')!=3 and 'revert' not in str(e.get('message')): raise SystemExit(f'узел: {a} {x}')
                x=None
            s.calls[a]=x
        return [s.calls[(t.lower(),d.lower())] for t,d in asks]
    def view(s,t,d): return s.views([(t,d)])[0]
    def codes(s,addrs):
        for a in addrs:
            if a.lower() not in s.code: s.code[a.lower()]=r.rpc('eth_getCode',[a,s.tag])
    def slots(s,a,keys):
        for key in keys: s.storage[(a.lower(),'0x%064x'%key)]=r.rpc('eth_getStorageAt',[a,'0x%064x'%key,s.tag])
        return [int(s.storage[(a.lower(),'0x%064x'%key)],16) for key in keys]
def u(x,i=0): return int(x[2+64*i:66+64*i],16)
def s256(v): return v-2**256 if v>=2**255 else v
def adr(x,i=0): return '0x'+x[2+64*i+24:66+64*i]
def ladder(usd,dec): return [int(round(float(v)*10**6))*10**dec//10**6 for v in usd]
EIP1967=0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc
