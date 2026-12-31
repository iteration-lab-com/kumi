//! Declarative hypermedia and local client-state runtime (`/_kumi/ui.js`).
//!
//! Only served (and compiled into release binaries via `CAP_UI`) when at least one page in
//! the app uses interactive attributes (`data-action`, `data-state`, `data-sync-url`, or
//! `data-on:*`). Plain server-rendered pages pay zero bytes.
//!
//! Everything here is strictly Content-Security-Policy safe under `default-src 'self'`: no
//! `eval`, no `new Function`, and no inline script handlers.

/// The browser runtime served at `/_kumi/ui.js`.
pub const UI_JS: &str = r#"(()=>{
const K=e=>e&&e.nodeType==1&&(e.id||e.getAttribute('data-key'));
const morph=(a,b)=>{
if(!a||!b)return;
if(a.nodeType!=b.nodeType||a.nodeName!=b.nodeName){a.replaceWith(b.cloneNode(true));return}
if(a.nodeType!=1){if(a.nodeValue!=b.nodeValue)a.nodeValue=b.nodeValue;return}
if(a.hasAttribute('data-preserve')||a.hasAttribute('data-live-keep')||a.hasAttribute('data-island'))return;
if(a.tagName==='SCRIPT'&&a.getAttribute('type')!=='application/json')return;
const act=a===document.activeElement&&/^(INPUT|TEXTAREA|SELECT)$/.test(a.tagName);
if(act)return;
for(const x of [...a.attributes])if(!b.hasAttribute(x.name)&&!(x.name==='open'&&a.tagName==='DETAILS')&&x.name!=='data-loading')a.removeAttribute(x.name);
for(const x of b.attributes)if(a.getAttribute(x.name)!==x.value)a.setAttribute(x.name,x.value);
if(/^(INPUT|TEXTAREA|SELECT)$/.test(a.tagName)){
if(a.value!==b.value)a.value=b.value;
if('checked'in a&&a.checked!==b.checked)a.checked=b.checked;
}
const keyed=new Map();
for(const c of a.childNodes){const k=K(c);if(k)keyed.set(k,c)}
const B=[...b.childNodes];
for(let i=0;i<B.length;i++){
const q=B[i],k=K(q),r=k&&keyed.get(k),c=a.childNodes[i];
if(r){keyed.delete(k);if(r!==c)a.insertBefore(r,c||null);morph(r,q)}
else if(c&&!K(c))morph(c,q);
else a.insertBefore(q.cloneNode(true),c||null);
}
while(a.childNodes.length>B.length)a.lastChild.remove();
};

const lit=s=>{
s=s.trim();
if(s==='true')return true;
if(s==='false')return false;
if(s==='null')return null;
if((s[0]==="'"&&s.at(-1)==="'")||(s[0]==='"'&&s.at(-1)==='"'))return s.slice(1,-1);
if(s!==''&&!isNaN(Number(s)))return Number(s);
return s;
};
const evalTerm=(expr,st)=>{
expr=expr.trim();
if(!expr)return false;
if(expr[0]==='!')return !evalTerm(expr.slice(1),st);
const ne=expr.indexOf('!=');
if(ne>0)return st[expr.slice(0,ne).trim()]!=lit(expr.slice(ne+2));
const eq=expr.indexOf('==');
if(eq>0)return st[expr.slice(0,eq).trim()]==lit(expr.slice(eq+2));
return !!st[expr];
};
const evalExpr=(expr,st)=>expr.split('||').some(or=>or.split('&&').every(t=>evalTerm(t,st)));

const syncUrl=(root,st)=>{
const keys=(root.getAttribute('data-sync-url')||'').split(',').map(s=>s.trim()).filter(Boolean);
if(!keys.length||typeof history==='undefined')return;
const u=new URL(location.href);
for(const k of keys){
const v=st[k];
if(v===undefined||v===null||v===''||v===false)u.searchParams.delete(k);
else u.searchParams.set(k,String(v));
}
const next=u.pathname+(u.search?u.search:'')+u.hash;
if(next!==location.pathname+location.search+location.hash){history.replaceState(null,'',next);curLoc=u.pathname+(u.search?u.search:'')}
};

const isJsonState=el=>!!(el&&el.hasAttribute&&el.hasAttribute('data-state')&&(el.getAttribute('data-state')||'').trim().startsWith('{'));
const stateRoot=el=>{let c=el;while(c){if(isJsonState(c))return c;c=c.parentNode}return null};
const own=(root,el)=>el===root||stateRoot(el)===root;
const renderState=root=>{
const st=root.__es;if(!st)return;
const all=[root,...root.querySelectorAll('[data-show],[data-text],[data-bind]')];
for(const el of all){
if(!own(root,el))continue;
const sh=el.getAttribute('data-show');
if(sh!==null){const h=!evalExpr(sh,st);el.hidden=h;if(el.tagName==='FIELDSET')el.disabled=h}
const tx=el.getAttribute('data-text');
if(tx!==null){const v=st[tx.trim()];el.textContent=v==null?'':String(v)}
const bd=el.getAttribute('data-bind');
if(bd!==null){
const v=st[bd.trim()];
if(el.type==='checkbox')el.checked=!!v;
else if(el.type==='radio')el.checked=el.value===String(v??'');
else if(el!==document.activeElement&&el.value!==String(v??''))el.value=v??'';
}
}
for(const el of [root,...root.querySelectorAll('*')]){
if(!own(root,el))continue;
for(const a of el.attributes){
if(a.name.startsWith('data-class:')){
el.classList.toggle(a.name.slice(11),evalExpr(a.value,st));
}
}
}
};

const initStates=(within=document)=>{
const roots=[];
if(within.nodeType==1&&isJsonState(within))roots.push(within);
if(within.querySelectorAll)for(const el of within.querySelectorAll('[data-state]'))if(isJsonState(el))roots.push(el);
for(const root of roots){
if(!root.__es){
let init={};
try{init=JSON.parse(root.getAttribute('data-state')||'{}')}catch{}
const keys=(root.getAttribute('data-sync-url')||'').split(',').map(s=>s.trim()).filter(Boolean);
if(keys.length){
const sp=new URLSearchParams(location.search);
for(const k of keys){
if(!sp.has(k))continue;
const raw=sp.get(k);
if(typeof init[k]==='boolean')init[k]=raw==='true'||raw==='1';
else if(typeof init[k]==='number'){const n=Number(raw);if(!isNaN(n))init[k]=n}
else init[k]=raw;
}
}
root.__es=init;
}
renderState(root);
}
};

const runStmts=(code,root)=>{
const st=root&&root.__es;if(!st)return;
for(const raw of code.split(';')){
const s=raw.trim();if(!s)continue;
if(s[0]==='!'){const k=s.slice(1).trim();st[k]=!st[k];continue}
if(s.endsWith('++')){const k=s.slice(0,-2).trim();st[k]=(Number(st[k])||0)+1;continue}
if(s.endsWith('--')){const k=s.slice(0,-2).trim();st[k]=(Number(st[k])||0)-1;continue}
const eq=s.indexOf('=');
if(eq>0){const k=s.slice(0,eq).trim();st[k]=lit(s.slice(eq+1))}
}
renderState(root);
syncUrl(root,st);
};

const parseAction=(el)=>{
const raw=(el.getAttribute('data-action')||'').trim();
const isForm=el.tagName==='FORM';
if(!raw&&isForm)return[(el.getAttribute('method')||'POST').toUpperCase(),el.getAttribute('action')||location.pathname+location.search];
const sp=raw.indexOf(' ');
if(sp>0){
const m=raw.slice(0,sp).toUpperCase();
if(/^(GET|POST|PUT|PATCH|DELETE)$/.test(m))return[m,raw.slice(sp+1).trim()];
}
return[isForm?(el.getAttribute('method')||'POST').toUpperCase():'GET',raw];
};

const swapHtml=(target,html,mode,targetSel,pushUrl,finalUrl)=>{
const doc=new DOMParser().parseFromString(html,'text/html');
let src=null;
if(targetSel&&targetSel[0]==='#')src=doc.querySelector(targetSel);
if(!src&&target.id)src=doc.getElementById(target.id);
if(!src)src=doc.querySelector('[data-region],[data-live]')||doc.body;
if(mode==='none')return;
if(mode==='outer'&&src!==doc.body)target.replaceWith(src.cloneNode(true));
else if(mode==='inner')target.innerHTML=src.innerHTML;
else if(mode==='append')for(const c of [...src.childNodes])target.appendChild(c.cloneNode(true));
else if(mode==='prepend')for(const c of [...src.childNodes].reverse())target.prepend(c.cloneNode(true));
else morph(target,src);
if(pushUrl){
if(doc.title&&doc.querySelector('head>title'))document.title=doc.title;
const dest=pushUrl==='true'?finalUrl:pushUrl;
if(typeof history!=='undefined'&&dest)history.pushState({kumi:1},'',dest);
}
initStates(target.parentNode||document);
};

const pref=new Map();
let navSeq=0;
let curLoc=typeof location!=='undefined'?location.pathname+location.search:'';
const navEnabled=a=>!!(a&&(a.closest&&a.closest('[data-nav]')||document.querySelector&&document.querySelector('script[data-nav]')));
const isKeep=el=>!!(el&&el.closest&&el.closest('[data-nav="keep"]'));
const canNav=a=>{
if(!a||a.tagName!=='A'||!navEnabled(a))return null;
if((a.closest&&a.closest('[data-no-nav]'))||a.hasAttribute('data-action')||a.hasAttribute('download'))return null;
const tgt=a.getAttribute('target');
if(tgt&&tgt!=='_self')return null;
if(/\bexternal\b/i.test(a.getAttribute('rel')||''))return null;
const href=a.getAttribute('href');
if(!href||href[0]==='#')return null;
let u;try{u=new URL(href,location.href)}catch{return null}
if(u.origin!==location.origin)return null;
if(u.pathname.startsWith('/_kumi/')||u.pathname.startsWith('/static/'))return null;
if(u.pathname===location.pathname&&u.search===location.search)return null;
return u;
};
const sealed=r=>/(^|[;,])\s*sandbox\s*($|[;,\s])/i.test(r.headers.get('content-security-policy')||'');
const fetchPage=url=>fetch(url,{headers:{accept:'text/html'},credentials:'same-origin'})
.then(async r=>({ok:r.ok&&!sealed(r),url:r.url||url,ct:r.headers.get('content-type')||'',text:await r.text()}))
.catch(()=>null);
const prefetch=url=>{
const now=Date.now();
const hit=pref.get(url);
if(hit&&now-hit.at<15e3)return hit.p;
if(pref.size>=16){const first=pref.keys().next().value;if(first!==undefined)pref.delete(first)}
const p=fetchPage(url);
pref.set(url,{at:now,p});
return p;
};
const headSig=doc=>{
const out=[];
const ownUrl=u=>u[0]==='/'&&u[1]!=='/'&&!u.startsWith('/cdn-cgi/');
if(doc.querySelectorAll){
for(const l of doc.querySelectorAll('link[rel="stylesheet"]')){
const href=l.getAttribute('href')||'';
if(ownUrl(href))out.push('L:'+href);
}
for(const s of doc.querySelectorAll('script[src]')){
const src=s.getAttribute('src')||'';
if(src==='/_kumi/live.js'||src==='/_kumi/ui.js'||!ownUrl(src))continue;
out.push('S:'+src);
}
}
out.sort();
return out.join('\n');
};
const softNav=async(dest,push,keep)=>{
const seq=++navSeq;
let u;try{u=new URL(dest,location.href)}catch{location.href=dest;return}
const key=u.pathname+u.search;
const hit=pref.get(key);
pref.delete(key);
if(document.body)document.body.setAttribute('data-loading','');
try{
const res=await(hit&&Date.now()-hit.at<15e3?hit.p:fetchPage(key));
if(seq!==navSeq)return;
if(!res||!res.ok||!res.ct.includes('text/html')){location.href=dest;return}
let fu;try{fu=new URL(res.url||dest,location.href)}catch{fu=u}
if(fu.origin!==location.origin){location.href=res.url;return}
const doc=new DOMParser().parseFromString(res.text,'text/html');
const hash=u.hash||fu.hash||'';
const finalDest=fu.pathname+fu.search+hash;
if(!doc.body||!document.body||headSig(document)!==headSig(doc)){location.href=finalDest;return}
morph(document.body,doc.body);
if(doc.title&&doc.querySelector&&doc.querySelector('head>title'))document.title=doc.title;
if(typeof history!=='undefined'){
if(keep)history.replaceState({kumi:1},'',finalDest);
else if(push)history.pushState({kumi:1},'',finalDest);
}
curLoc=fu.pathname+fu.search;
if(push&&!keep){
const t=hash&&document.getElementById?document.getElementById(hash.slice(1)):null;
if(t&&t.scrollIntoView)t.scrollIntoView({behavior:'instant',block:'start'});
else if(typeof window!=='undefined'&&window.scrollTo)window.scrollTo(0,0);
}
initStates(document);
const nextLive=doc.querySelector&&doc.querySelector('script[src="/_kumi/live.js"]');
const liveEl=document.querySelector&&document.querySelector('[data-live]');
if(nextLive&&liveEl){
const lsrc=nextLive.getAttribute('data-live-src')||(fu.pathname+fu.search);
if(typeof window!=='undefined'&&window.__kumi_live)window.__kumi_live(lsrc,1);
else if(document.createElement){
const sc=document.createElement('script');
sc.src='/_kumi/live.js';sc.defer=true;
sc.setAttribute('data-live-hold','');
sc.setAttribute('data-live-src',lsrc);
document.body.appendChild(sc);
}
}else if(typeof window!=='undefined'&&window.__kumi_live){
window.__kumi_live(null);
}
if(document.dispatchEvent&&typeof CustomEvent!=='undefined'){
document.dispatchEvent(new CustomEvent('kumi:nav',{bubbles:true,detail:{url:finalDest,keep:!!keep}}));
}
}finally{
if(seq===navSeq&&document.body)document.body.removeAttribute('data-loading');
}
};
const onPref=e=>{
const a=e.target&&e.target.closest&&e.target.closest('a[href]');
const u=canNav(a);
if(u)prefetch(u.pathname+u.search);
};
document.addEventListener('pointerover',onPref);
document.addEventListener('focusin',onPref);
document.addEventListener('kumi:live',()=>pref.clear());

const doAction=async(el)=>{
const ask=el.getAttribute('data-confirm');
if(ask&&typeof confirm==='function'&&!confirm(ask))return;
let[method,url]=parseAction(el);
if(!url)return;
if(method!=='GET')pref.clear();
const targetSel=el.getAttribute('data-target');
const target=(targetSel&&document.querySelector(targetSel))||el.closest('[data-region],[data-live]')||el;
const mode=(el.getAttribute('data-swap')||'morph').toLowerCase();
const pushUrl=el.getAttribute('data-push-url');
let body=undefined;
const headers={accept:'text/html','x-kumi-partial':'1'};
const form=el.tagName==='FORM'?el:el.closest('form[data-include-form]');
if(form){
const fd=new FormData(form);
if(method==='GET'){
const u=new URL(url,location.origin);
for(const[k,v]of fd.entries())if(typeof v==='string')u.searchParams.set(k,v);
url=u.pathname+u.search;
}else if((form.getAttribute('enctype')||'').includes('multipart')){
body=fd;
}else{
body=new URLSearchParams([...fd.entries()].filter(([,v])=>typeof v==='string'));
headers['content-type']='application/x-www-form-urlencoded';
}
}else if((el.tagName==='INPUT'||el.tagName==='SELECT'||el.tagName==='TEXTAREA')&&el.name&&method==='GET'){
const u=new URL(url,location.origin);
u.searchParams.set(el.name,el.type==='checkbox'?(el.checked?'1':''):el.value);
url=u.pathname+u.search;
}
el.setAttribute('data-loading','');
target.setAttribute('data-loading','');
target.setAttribute('aria-busy','true');
try{
const r=await fetch(url,{method,headers,body,credentials:'same-origin'});
const ct=r.headers.get('content-type')||'';
if(sealed(r)){console.error('kumi: '+url+' is a sandboxed page and is not put into this one: link to it, or show it in an <iframe>');return}
if(ct.includes('text/html')){
const text=await r.text();
swapHtml(target,text,mode,targetSel,pushUrl,r.url||url);
}
}finally{
el.removeAttribute('data-loading');
target.removeAttribute('data-loading');
target.removeAttribute('aria-busy');
}
};

const timers=new WeakMap();
const scheduleAction=(el)=>{
const ms=Number(el.getAttribute('data-debounce')||0);
if(!ms){doAction(el);return}
clearTimeout(timers.get(el));
timers.set(el,setTimeout(()=>doAction(el),ms));
};

document.addEventListener('click',e=>{
const on=e.target.closest&&e.target.closest('[data-on\\:click]');
if(on){
const root=stateRoot(on);
if(root){
if(on.tagName==='A'&&!on.getAttribute('href'))e.preventDefault();
runStmts(on.getAttribute('data-on:click'),root);
}
}
const act=e.target.closest&&e.target.closest('[data-action]');
if(act&&act.tagName!=='FORM'&&act.tagName!=='INPUT'&&act.tagName!=='SELECT'&&act.tagName!=='TEXTAREA'){
e.preventDefault();
doAction(act);
}else if(!e.defaultPrevented&&!(e.button>0)&&!e.metaKey&&!e.ctrlKey&&!e.shiftKey&&!e.altKey){
const a=e.target.closest&&e.target.closest('a[href]');
const u=canNav(a);
if(u){e.preventDefault();softNav(u.pathname+u.search+u.hash,true,isKeep(a))}
}
const kn=typeof window!=='undefined'&&window.kumiNative;
if(kn){
const hp=e.target.closest&&e.target.closest('[data-native-haptic]');
if(hp&&kn.haptic)kn.haptic(hp.getAttribute('data-native-haptic')||'light');
const cp=e.target.closest&&e.target.closest('[data-native-copy]');
if(cp&&kn.copy)kn.copy(cp.getAttribute('data-native-copy')||'');
const sh=e.target.closest&&e.target.closest('[data-native-share-url],[data-native-share-title]');
if(sh&&kn.share){e.preventDefault();kn.share({title:sh.getAttribute('data-native-share-title')||document.title,url:sh.getAttribute('data-native-share-url')||location.href})}
const op=e.target.closest&&e.target.closest('[data-native-open]');
if(op&&kn.openExternal){e.preventDefault();kn.openExternal(op.getAttribute('data-native-open')||op.getAttribute('href')||'')}
}
});

document.addEventListener('submit',e=>{
const form=e.target;
if(!form||form.tagName!=='FORM')return;
pref.clear();
if(form.hasAttribute('data-on:submit')){
e.preventDefault();
const root=stateRoot(form);
if(root)runStmts(form.getAttribute('data-on:submit'),root);
}
if(form.hasAttribute('data-action')){
e.preventDefault();
doAction(form);
return;
}
if(!e.defaultPrevented&&navEnabled(form)&&!(form.closest&&form.closest('[data-no-nav]'))){
const m=(form.getAttribute('method')||'GET').toUpperCase();
const tgt=form.getAttribute('target');
if(m==='GET'&&(!tgt||tgt==='_self')){
const act=form.getAttribute('action')||location.pathname;
let u;try{u=new URL(act,location.href)}catch{return}
if(u.origin===location.origin&&!u.pathname.startsWith('/_kumi/')&&!u.pathname.startsWith('/static/')){
u.search='';
const fd=new FormData(form);
for(const[k,v]of fd.entries())if(typeof v==='string')u.searchParams.append(k,v);
e.preventDefault();
softNav(u.pathname+u.search+u.hash,true,isKeep(form));
}
}
}
});

const onField=ev=>e=>{
const el=e.target;if(!el||!el.getAttribute)return;
const bd=el.getAttribute('data-bind');
if(bd!==null){
const root=stateRoot(el);
if(root&&root.__es){
const k=bd.trim();
const prev=root.__es[k];
if(el.type==='checkbox')root.__es[k]=el.checked;
else if(el.type==='radio'){if(el.checked)root.__es[k]=el.value}
else if(typeof prev==='number'&&el.value!==''){const n=Number(el.value);root.__es[k]=isNaN(n)?el.value:n}
else root.__es[k]=el.value;
renderState(root);
syncUrl(root,root.__es);
}
}
if(el.hasAttribute('data-action')&&(el.getAttribute('data-trigger')||'change')===ev){
scheduleAction(el);
}
};
document.addEventListener('input',onField('input'));
document.addEventListener('change',onField('change'));

document.addEventListener('keydown',e=>{
const key=e.key==='Escape'?'escape':e.key==='Enter'?'enter':'';
if(!key)return;
const attr='data-on:keydown.'+key;
for(const el of document.querySelectorAll('['+attr.replace(':','\\:').replace('.','\\.')+']')){
const root=stateRoot(el);
if(root)runStmts(el.getAttribute(attr),root);
}
});

if(typeof window!=='undefined'){
window.__kumi_morph=morph;
window.__kumi_ui_sync=initStates;
if(!window.kumiNative){
window.kumiNative={
platform:'web',isDesktop:false,isMobile:false,
app:{name:document.title||'',mode:'web'},
haptic:()=>Promise.resolve(),
copy:t=>navigator.clipboard&&navigator.clipboard.writeText?navigator.clipboard.writeText(String(t)):Promise.resolve(),
share:d=>navigator.share?navigator.share(d):Promise.resolve(),
openExternal:u=>{if(u)window.open(u,'_blank','noopener,noreferrer');return Promise.resolve()},
notify:(o)=>typeof Notification!=='undefined'&&Notification.permission==='granted'?Promise.resolve(new Notification(o&&o.title||'',o)):Promise.resolve(),
setTitle:t=>{document.title=String(t||'');return Promise.resolve()},
setBadge:()=>Promise.resolve(),
biometricAuth:()=>Promise.resolve(false),
pickFile:o=>new Promise(res=>{const i=document.createElement('input');i.type='file';if(o&&o.multiple)i.multiple=true;i.onchange=()=>{const files=Array.from(i.files||[]);if(!files.length){res(null);return}if(o&&o.readText){Promise.all(files.map(f=>f.text().then(text=>({name:f.name,path:f.name,text})))).then(res)}else{res(files.map(f=>f.name))}};i.oncancel=()=>res(null);i.click()}),
saveFile:o=>{o=o||{};const b=new Blob([String(o.text||'')],{type:'text/plain;charset=utf-8'});const u=URL.createObjectURL(b);const a=document.createElement('a');a.href=u;a.download=String(o.name||'export.txt');a.click();setTimeout(()=>URL.revokeObjectURL(u),1000);return Promise.resolve(a.download)},
storage:{
get:k=>Promise.resolve(localStorage.getItem('kumi:'+k)),
set:(k,v)=>{localStorage.setItem('kumi:'+k,String(v));return Promise.resolve()},
remove:k=>{localStorage.removeItem('kumi:'+k);return Promise.resolve()}
},
network:{online:()=>navigator.onLine!==false}
};
}
window.addEventListener&&window.addEventListener('popstate',()=>{
const nextLoc=location.pathname+location.search;
if(nextLoc===curLoc)return;
curLoc=nextLoc;
if(document.querySelector&&(document.querySelector('[data-nav]')||document.querySelector('script[data-nav]'))){
softNav(location.pathname+location.search+location.hash,false);
return;
}
const main=document.querySelector('[data-region],[data-live]');
if(!main)return;
fetch(location.pathname+location.search,{headers:{accept:'text/html','x-kumi-partial':'1'},credentials:'same-origin'})
.then(r=>r.ok&&!sealed(r)&&r.text()).then(t=>t&&swapHtml(main,t,'morph',null,null,location.href),()=>{});
});
}

const boot=()=>{initStates(document);const m=document.querySelector('meta[name="kumi-anchor"]');if(m){const t=document.getElementById(m.content);if(t)t.scrollIntoView({behavior:'instant',block:'start'})}};
if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',boot);
else boot();
})();"#;
