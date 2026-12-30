// large.mjs PKGDIR NAME: one large job in a fresh process. One JSON line.
import fs from 'node:fs'; import {createHash} from 'node:crypto';
const [dir,name]=process.argv.slice(2), g=await import(dir+'/meshforge_wasm.js'); g.initSync({module:new WebAssembly.Module(fs.readFileSync(dir+'/meshforge_wasm_bg.wasm'))});
const s=JSON.stringify([{op:'create_primitive',kind:'uv_sphere',name:'a',radius:1,segments:384,rings:192},{op:'displace',object:'a',noise:{seed:7,amplitude:.05,frequency:4,octaves:3}},{op:'create_primitive',kind:'uv_sphere',name:'b',radius:1,segments:384,rings:192,center:[.5,.3,.1]},{op:'boolean',object:'a',with:'b',mode:'union'},{op:'decimate',object:'a',ratio:.4},{op:'uv_unwrap',object:'a',method:'project'},{op:'export_glb',objects:['a']}]);
const x=new g.Session(), t=performance.now(), r=x.apply_json(s), large=performance.now()-t; if(!JSON.parse(r).ok) throw Error(r.slice(0,600));
console.log(JSON.stringify({name,large,rss:process.resourceUsage().maxRSS/1024,hash:createHash('sha256').update(r).digest('hex').slice(0,12)}));
