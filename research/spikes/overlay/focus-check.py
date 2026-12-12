import pathlib,subprocess,time
pathlib.Path('logs').mkdir(exist_ok=True)
with open('logs/focus-flags.log','w') as out:
    p=subprocess.Popen(['python','observer.py'],stdout=out,stderr=subprocess.STDOUT)
    try:
        time.sleep(.4)
        with open('logs/focus-overlay.log','w') as log:
            subprocess.run(['timeout','8','target/release/toolbox-overlay-spike','--cycles','1','--delay-ms','300','--open-ms','1800','--closed-ms','300'],stdout=log,stderr=subprocess.STDOUT,check=True)
    finally:p.terminate();p.wait(timeout=4)
