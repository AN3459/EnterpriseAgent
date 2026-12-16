import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, writeFileSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { isolated,validate,stagedReport } from './worker.mjs';
test('origins and arbitrary scripts rejected',()=>{
 for(const x of ['file:///etc','https://a.test:8888','http://a.test','https://127.0.0.1','https://u@a.test','https://a.test/x'])assert.throws(()=>validate(x,'read'));
 assert.throws(()=>validate('https://a.test','eval'));
});
test('two real headless profiles on one synthetic site',async()=>{
 const url=validate('https://reports.example.test','read');
 const dirs=[];let unblock;const both=new Promise(r=>{unblock=r});
 const result=await Promise.all(['alice','bob'].map(name=>isolated(url,Buffer.from('<main>Report</main>'),async(page,dir)=>{
   assert.deepEqual(await page.context().cookies(),[]);
   await page.context().addCookies([{url:url.href,name:'account',value:name}]);
   writeFileSync(join(dir,name),name);
   dirs.push(dir);if(dirs.length===2)unblock();
   await Promise.race([both,new Promise((_,reject)=>setTimeout(reject,8000).unref())]);
   assert.equal(existsSync(join(dir,name==='alice'?'bob':'alice')),false);
   assert.equal(await page.locator('main').innerText(),'Report');
   await assert.rejects(page.goto('https://other.example.test/'));
   return (await page.context().cookies())[0].value;
 })));
 assert.deepEqual(result,['alice','bob']);assert.notEqual(...dirs);
 assert.ok(dirs.every(d=>!existsSync(d)));
});

test('hostile markup cannot run script or open a frame; failure destroys the profile',async()=>{
  const url=validate('https://reports.example.test','read');
  const html=Buffer.from(`<main>Weekly</main>
    <script>document.title="unexpected"; document.cookie="secret=1"</script>
    <iframe src="https://other.example.test/"></iframe>
    <form action="https://other.example.test/"><input type=submit></form>`);
  let profile;
  const stop=new Error('interrupted');
  await assert.rejects(isolated(url,html,async(page,dir)=>{
    profile=dir;
    assert.equal(await page.title(),'');
    assert.deepEqual(await page.context().cookies(),[]);
    assert.equal(page.frames().some(f=>f.url().startsWith('https://other.example.test')),false);
    assert.equal(await page.locator('main').innerText(),'Weekly');
    throw stop;
  }),e=>e===stop);
  assert.ok(profile && !existsSync(profile));
});

test('each replacement worker starts with a fresh account and no prior cache',async()=>{
  const url=validate('https://reports.example.test','read');
  const profiles=[];
  for(const label of ['first','second']){
    await isolated(url,Buffer.from(`<main>${label}</main>`),async(page,dir)=>{
      assert.deepEqual(await page.context().cookies(),[]);
      assert.equal(await page.locator('main').innerText(),label);
      await page.context().addCookies([{url:url.href,name:'report',value:label}]);
      profiles.push(dir);
    });
  }
  assert.notEqual(...profiles);
  assert.ok(profiles.every(dir=>!existsSync(dir)));
});

test('parallel same-name downloads are private, checked and destroyed', async()=>{
  const dirs=[];
  let proceed;
  const ready=new Promise(resolve=>{proceed=resolve});
  await Promise.all([91,77].map(score=>{
    const data=Buffer.from('week,quality\n2026-W02,'+score+'\n');
    return stagedReport(data,async(result,dir)=>{
      dirs.push(dir);
      if(dirs.length===2)proceed();
      await ready;
      const file=join(dir,'report.csv');
      assert.equal(statSync(file).mode & 0o777,0o600);
      assert.deepEqual(readFileSync(file),data);
      assert.equal(result.csv,data.toString());
    });
  }));
  assert.notEqual(...dirs);
  assert.ok(dirs.every(dir=>!existsSync(dir)));
  for(const bad of ['2026-W01,=1','2026-W00,56','2026-W02,101','2026-W02,92026-W03,8']){
    await assert.rejects(stagedReport(Buffer.from('week,quality\n'+bad),()=>assert.fail()),/format/);
  }
});
