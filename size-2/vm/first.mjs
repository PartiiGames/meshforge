// first.mjs PKGDIR NAME: a fresh process: compile, first small job, first medium job, then the same warm. One JSON line.
import fs from 'node:fs'; import {createHash} from 'node:crypto';
const [dir,name]=process.argv.slice(2), g=await import(dir+'/meshforge_wasm.js'), b=fs.readFileSync(dir+'/meshforge_wasm_bg.wasm'), now=()=>performance.now();
let t=now(); const mod=new WebAssembly.Module(b); const compile=now()-t; t=now(); g.initSync({module:mod}); const init=now()-t;
const J={small:[{op:'create_primitive',kind:'cube',name:'box'},{op:'bevel',object:'box',select:{sharper_than_deg:30},width:.04,segments:2},{op:'export_glb',objects:['box']}],
medium:[{op:'create_primitive',kind:'cube',name:'box'},{op:'subdivide',object:'box',levels:4},{op:'create_primitive',name:'cut',kind:'cube',center:[.55,.1,.02],size:.47},{op:'boolean',object:'box',with:'cut',mode:'difference'},{op:'uv_unwrap',object:'box'},{op:'decimate',object:'box',ratio:.5},{op:'export_glb',objects:['box']}]};
const h=createHash('sha256'), o={name,compile,init};
for(const k in J){const s=JSON.stringify(J[k]),x=new g.Session(); t=now(); const r=x.apply_json(s); o['first_'+k]=now()-t; if(!JSON.parse(r).ok)throw Error(r.slice(0,900)); h.update(r); x.free();
 const a=[]; for(let i=0;i<(k=='small'?60:8);i++){const y=new g.Session(); t=now(); if(y.apply_json(s)!==r)throw Error('drift'); a.push(now()-t); y.free()} a.sort((p,q)=>p-q); o['warm_'+k]=a[a.length>>2];}
o.rss=process.resourceUsage().maxRSS/1024; o.hash=h.digest('hex').slice(0,12); console.log(JSON.stringify(o));
