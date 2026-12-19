import json,urllib.request,urllib.error,sys,os
from Crypto.Hash import keccak
URL='https://ethereum-rpc.publicnode.com'
def k(b):
    h=keccak.new(digest_bits=256); h.update(b); return h.digest()
def sel(sig): return k(sig.encode())[:4].hex()
def rpc(method,params):
    return batch([(method,params)])[0]
def batch(reqs):
    body=[{"jsonrpc":"2.0","id":i,"method":m,"params":p} for i,(m,p) in enumerate(reqs)]
    out=[]
    n=int(os.environ.get('RPC_BATCH','50'))
    for s in range(0,len(body),n):
        r=urllib.request.Request(URL,data=json.dumps(body[s:s+n]).encode(),headers={'content-type':'application/json','user-agent':'rec/1'})
        for _ in range(10):  # 429 (лимит узла) — повтор той же пачки после паузы
            try: res=json.loads(urllib.request.urlopen(r,timeout=60).read())
            except urllib.error.HTTPError as e:
                if e.code!=429: raise
                __import__('time').sleep(5); continue
            if not any(isinstance(x.get('error'),dict) and x['error'].get('code')==429 for x in res): break
            __import__('time').sleep(3)
        __import__('time').sleep(float(os.environ.get('RPC_SLEEP','0')))
        res=sorted(res,key=lambda x:x['id'])
        out+=res
    return [x.get('result', {'error':x.get('error')}) for x in out]
def enc_u(v): return '%064x'%(v % 2**256)
def call(to,data,tag): return ("eth_call",[{"to":to,"data":'0x'+data},tag])
