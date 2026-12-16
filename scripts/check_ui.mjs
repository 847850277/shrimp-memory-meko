// Run the embedded browser script at each supported reverse-proxy mount.
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import assert from 'node:assert/strict';
class Element {
  constructor(tag) { this.tag = tag; this.children = []; this.value = ''; this.textContent = ''; }
  set innerHTML(_) { throw new Error('Use textContent for historical data'); }
  append(...nodes) { for (const child of nodes) { this.children.push(child); if (this.tag === 'select' && !this.value) this.value = child.value; } }
  replaceChildren(...nodes) { this.children = []; this.value = ''; this.append(...nodes); }
  setAttribute(key, value) { this[key] = value; }
  get text() { return this.textContent + this.children.map(child => child.text).join(''); }
}
const html = readFileSync(new URL('../server/src/web/index.html', import.meta.url), 'utf8');
const script = html.split('<script>')[1].split('</script>')[0];
const settle = () => new Promise(resolve => setImmediate(resolve));
const source = {run_id:'original-run',message_id:'m1',conversation_id:'c1',writer_agent_id:'shrimp-collector'};
const body = '<img src=x onerror=alert(1)>';
for (const [pathname,prefix] of [['/',''],['/ui',''],['/ui/',''],['/meko/','/meko'],['/meko/ui','/meko'],['/shrimp-meko/ui/','/shrimp-meko']]) {
  const elements = Object.fromEntries([...html.matchAll(/<(\w+)[^>]*\sid="([^"]+)"/g)].map(([,tag,id]) => [id,new Element(tag)]));
  let failed = false, mismatch = false;
  const calls = [];
  const base = prefix + '/api/v1/projects';
  const context = {location:{pathname},document:{getElementById:id => elements[id],createElement:tag => new Element(tag)},fetch:async(path,options)=>{
    calls.push({path,options});
    if (failed) return {ok:false,status:401};
    let data;
    if (path === base) data = {projects:['demo space']};
    else if (path === base+'/demo%20space/tree') data = {topics:[{topic_title:'Pricing',cards:[{card_id:'card',title:'Transport',body,rev:2,updated_at:'2026-01-01',sources:[source]}]}]};
    else if (path === base+'/demo%20space/runs/original-run') data = {source:mismatch ? {...source,message_id:'wrong'} : source,run:{project:'demo space',run_id:source.run_id,source_client:'claude-code',captured_at:'2026-01-01',request:'Original request',response:'Original response'}};
    else throw new Error('Unexpected API path '+path);
    return {ok:true,json:async()=>data};
  }};
  runInNewContext(script,context);
  await settle();
  assert.equal(elements.tree.children.length,1,pathname);
  assert.equal(elements.body.text,body);
  assert.match(elements.original.text,/Original request/);
  assert.match(elements.original.text,/Original response/);
  mismatch=true;
  await elements.sources.children[0].onclick();
  assert.match(elements.original.text,/mismatch/);
  elements.token.value='synthetic-ui-token';
  await elements.load.onclick();
  assert.equal(calls.at(-1).options.headers.Authorization,'Bearer synthetic-ui-token');
  failed=true;
  await elements.load.onclick();
  assert.match(elements.status.textContent,/401/);
  assert.ok(calls.every(c=>(!c.options.method || c.options.method==='GET') && c.path.startsWith(base)));
}
console.log('PASS: 6 mounts, tree, inert text, auth, source identity, errors and GET-only requests');
