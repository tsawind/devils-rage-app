import subprocess,os,time,shutil
F=os.path.abspath('mapper'); D=os.path.abspath('data')
def env(**x):
    e=dict(os.environ); e.update(APP_NAME='x',APP_ENV='production',APP_DEBUG='false',APP_KEY='0123456789abcdef0123456789abcdef',APP_URL='http://127.0.0.1:47617',LOCAL_MAPPER='true',LOCAL_MAPPER_KEY='k'*48,LOCAL_MAPPER_REVERB_PORT='18391',CONTACT_EMAIL='a@b.c',DB_CONNECTION='sqlite',DB_DATABASE=D+'\\mapper.sqlite',DB_BUSY_TIMEOUT='10000',DB_JOURNAL_MODE='wal',DB_SYNCHRONOUS='normal',DB_TRANSACTION_MODE='IMMEDIATE',CACHE_STORE='file',QUEUE_CONNECTION='sync',SESSION_DRIVER='file',BROADCAST_CONNECTION='reverb',LOG_CHANNEL='single',LOG_LEVEL='warning',LARAVEL_STORAGE_PATH=D+'\\storage',REVERB_APP_ID='local',REVERB_APP_KEY='a',REVERB_APP_SECRET='b',REVERB_HOST='127.0.0.1',REVERB_PORT='18391',REVERB_SCHEME='http',REVERB_SERVER_HOST='127.0.0.1',REVERB_SERVER_PORT='18391'); e.update(x); return e
def run(name,args,flags=0x08000000,std=subprocess.DEVNULL,e=None,secs=40):
    shutil.rmtree(D,ignore_errors=True)
    for d in ['framework/cache/data','framework/sessions','framework/views','logs','app']: os.makedirs(D+'/storage/'+d,exist_ok=True)
    cmd=[F+'\\php\\php.exe','-c',F+'\\php\\php.ini','-d','extension_dir='+F+'\\php\\ext']+args
    t=time.time()
    try:
        p=subprocess.run(cmd,cwd=F+'\\app',env=e or env(),stdin=subprocess.DEVNULL,stdout=std,stderr=subprocess.STDOUT if std==subprocess.PIPE else std,creationflags=flags,timeout=secs); r=f'exit {p.returncode}'; out=p.stdout
    except subprocess.TimeoutExpired as x: r='TIMEOUT'; out=x.stdout
    print(f'{name}: {r} {time.time()-t:.1f}s',(out or b'')[-300:],flush=True)
    if r=='TIMEOUT': subprocess.run('taskkill /F /IM php.exe',shell=True,capture_output=True)
prep=['artisan','local:prepare',F+'\\start.sqlite']
run('version',['-v'],std=subprocess.PIPE)
run('artisan list',['artisan','--version'],std=subprocess.PIPE)
run('as in the app',prep)
run('with a pipe',prep,std=subprocess.PIPE)
run('scan dir empty',prep,e=env(PHP_INI_SCAN_DIR=''))
run('scan dir empty, version',['-v'],std=subprocess.PIPE,e=env(PHP_INI_SCAN_DIR=''))
run('columns',prep,e=env(COLUMNS='100',LINES='40'))
run('columns, ansicon',prep,e=env(COLUMNS='100',LINES='40',ANSICON='100x40 (100x40)'))
run('with console',prep,flags=0)
