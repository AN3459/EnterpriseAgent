import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { isolated,validate } from './worker.mjs';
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
