import { chromium } from 'playwright-core';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { get } from 'node:https';
import { lookup } from 'node:dns/promises';
import { createHash } from 'node:crypto';
import { pathToFileURL } from 'node:url';
import ipaddr from 'ipaddr.js';

export function validate(origin, op) {
  const u = new URL(origin);
  if (origin !== u.origin || u.protocol !== 'https:' || u.port ||
      !/^[a-z0-9.-]+\.[a-z]+$/.test(u.hostname) || !['read','download'].includes(op)) {
    throw Error('denied');
  }
  return new URL(op === 'download' ? '/report.csv' : '/', u);
}
// The browser never resolves a page URL. Fetch exactly one registered resource,
// pin the vetted IPv4 address, refuse redirects, scripts and secondary traffic.
async function retrieve(url) {
  const {address} = await lookup(url.hostname, {family:4});
  if (ipaddr.parse(address).range() !== 'unicast') throw Error('address');
  return new Promise((resolve,reject)=>{
    const req = get({hostname:address, path:url.pathname, servername:url.hostname,
      headers:{Host:url.hostname}, agent:false, signal:AbortSignal.timeout(8000)},res=>{
      const type = res.headers['content-type']?.split(';')[0];
      if (res.statusCode!==200 || type!==(url.pathname==='/'?'text/html':'text/csv')) {
        res.destroy(); reject(Error('response')); return;
      }
      const chunks=[]; let bytes=0;
      res.on('error',reject).on('data',chunk=>{
        bytes+=chunk.length;
        if(bytes>1024*1024) res.destroy(Error('limit')); else chunks.push(chunk);
      }).on('end',()=>resolve(Buffer.concat(chunks)));
    });
    req.on('error',reject);
  });
}
export async function isolated(url, content, inspect) {
  const dir=await mkdtemp(join(tmpdir(),'ea-browser-'));
  let context;
  try {
    context=await chromium.launchPersistentContext(join(dir,'profile'),{
      channel:'chrome', headless:true, chromiumSandbox:true, javaScriptEnabled:false,
      serviceWorkers:'block', acceptDownloads:false, downloadsPath:join(dir,'downloads'),
      args:['--disable-extensions','--disable-background-networking','--no-proxy-server','--host-resolver-rules=MAP * ~NOTFOUND'],
      env:{HOME:dir,LANG:'en_US.UTF-8',PATH:'/usr/bin:/bin'}
    });
    const page=context.pages()[0];
    await context.route('**/*',route=>{
      const r=route.request();
      if(r.url()!==url.href||r.method()!=='GET'||!r.isNavigationRequest()||r.frame()!==page.mainFrame()||r.redirectedFrom())
        return route.abort();
      return route.fulfill({body:content, contentType:'text/html',headers:{'Content-Security-Policy':"default-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'"}});
    });
    await page.goto(url.href,{timeout:6000});
    if(page.url()!==url.href) throw Error('navigation');
    return await inspect(page,dir);
  } finally {
    await context?.close();
    await rm(dir,{recursive:true,force:true});
  }
}
export async function run({origin,op}) {
  const url=validate(origin,op);
  const content=await retrieve(url);
  if(op==='download') {
    const csv=new TextDecoder('utf-8',{fatal:true}).decode(content);
    if(!/^week,quality\r?\n(?:\d{4}-W\d\d,\d{1,3}\r?\n?)+$/.test(csv)) throw Error('format');
    return {status:'verified',digest:createHash('sha256').update(content).digest('hex'),csv};
  }
  return isolated(url,content,async page=>{
    const item=page.locator('main[data-ea-report="weekly"]');
    if(await item.count()!==1 || !(await item.isVisible())) throw Error('anchor');
    return {status:'verified',digest:createHash('sha256').update(content).digest('hex')};
  });
}
if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  try {
    let request='';
    for await (const chunk of process.stdin){request+=chunk;if(request.length>2048)throw Error('size');}
    const data=JSON.parse(request);
    if(Object.keys(data).sort().join(',')!=='op,origin')throw Error('shape');
    process.stdout.write(JSON.stringify(await run(data)));
  } catch {process.stdout.write('{"status":"unavailable"}');process.exitCode=1;}
}
