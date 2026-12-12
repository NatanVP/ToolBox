#!/usr/bin/env python3
"""Bounded, reproducible experiment; writes only this spike's logs."""
import json
import os
import pathlib
import statistics
import subprocess
import threading
import time

pathlib.Path('logs').mkdir(exist_ok=True)

ROOT=pathlib.Path(__file__).resolve().parent
os.chdir(ROOT)
HZ=os.sysconf('SC_CLK_TCK')
# Nomes das duas saídas do compositor (ex.: os conectores listados por `kscreen-doctor -o`).
OUT_A=os.environ.get('SPIKE_OUTPUT_A','')
OUT_B=os.environ.get('SPIKE_OUTPUT_B','')
CASES=[
 ('full-destroy-auto',['--input','full','--hide','destroy']),
 ('empty-destroy-auto',['--input','empty','--hide','destroy']),
 ('full-unmap-auto',['--input','full','--hide','unmap']),
 ('full-explicit-B',['--input','full','--output',OUT_B]),
 ('full-explicit-A',['--input','full','--output',OUT_A]),
 ('empty-script',['--input','empty','--cursor-file','logs/cursor.tsv']),
 ('full-animate',['--input','full','--animate','--open-ms','2200','--cycles','2']),
]
def proc(pid):
    fields=pathlib.Path(f'/proc/{pid}/stat').read_text().split(') ',1)[1].split()
    rss=next(int(x.split()[1]) for x in pathlib.Path(f'/proc/{pid}/status').read_text().splitlines() if x.startswith('VmRSS:'))
    return int(fields[11])+int(fields[12]),rss

def case(name,args):
    cmd=['timeout','15','target/release/toolbox-overlay-spike','--cycles','3','--open-ms','700','--closed-ms','900',*args]
    start=time.monotonic_ns()
    app=subprocess.Popen(cmd,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True,bufsize=1)
    # timeout is parent; program pid is learned from READY.
    state={'pid':None,'phase':'startup','phase_start':time.monotonic()}
    samples=[]
    def consume():
        with open(f'logs/{name}.log','w') as out:
            out.write('COMMAND '+ ' '.join(cmd)+'\n')
            for line in app.stdout:
                out.write(line);out.flush()
                if line.startswith('READY '):state['pid']=int(line.split('pid=')[1].split()[0])
                if line.startswith(('OPEN ','HIDE ')):
                    state['phase']='open' if line.startswith('OPEN ') else 'closed'
                    state['phase_start']=time.monotonic()
    thread=threading.Thread(target=consume);thread.start()
    while app.poll() is None:
        if state['pid']:
            try:
                ticks,rss=proc(state['pid']);samples.append({'ns':time.monotonic_ns(),'phase':state['phase'],'age':time.monotonic()-state['phase_start'],'ticks':ticks,'rss_kib':rss})
            except (FileNotFoundError,ProcessLookupError,StopIteration):pass
        time.sleep(.05)
    thread.join()
    end=time.monotonic_ns()
    closed=[x for x in samples if x['phase']=='closed' and x['age']>.15]
    pairs=[(a,b) for a,b in zip(samples,samples[1:]) if a['phase']==b['phase']=='closed' and a['age']>.15 and b['age']>a['age']]
    seconds=sum((b['ns']-a['ns'])/1e9 for a,b in pairs)
    cpu=sum(b['ticks']-a['ticks'] for a,b in pairs)/HZ
    result={'name':name,'command':cmd,'exit':app.returncode,'start_ns':start,'end_ns':end,'closed_samples':len(closed),'closed_rss_min_kib':min((x['rss_kib']for x in closed),default=0),'closed_rss_max_kib':max((x['rss_kib']for x in closed),default=0),'closed_cpu_ticks':round(cpu*HZ),'closed_wall_s':round(seconds,3),'closed_cpu_percent':round(100*cpu/seconds,4)if seconds else None}
    pathlib.Path(f'logs/{name}-samples.json').write_text(json.dumps(samples))
    print(json.dumps(result),flush=True)
    return result

def main():
    with open('logs/observer.log','w') as out:
        observer=subprocess.Popen(['python','observer.py'],stdout=out,stderr=subprocess.STDOUT)
        try:
            time.sleep(.6)
            if observer.poll() is not None:raise RuntimeError('observer failed; see logs/observer.log')
            results=[case(n,a) for n,a in CASES]
            pathlib.Path('logs/results.json').write_text(json.dumps(results,indent=2))
        finally:
            observer.terminate();observer.wait(timeout=4)
if __name__=='__main__':main()
