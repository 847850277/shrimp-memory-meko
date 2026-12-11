// Exercise the shipped, no-build UI against a minimal DOM and read-only API fixtures.
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import assert from 'node:assert/strict';
class Element {
  constructor(tag) { this.tag = tag; this.children = []; this.value = ''; this.textContent = ''; }
  set innerHTML(_) { throw new Error('Untrusted content must use textContent'); }
  append(...nodes) { for (const child of nodes) { child.parent = this; this.children.push(child); if (this.tag === 'select' && !this.value) this.value = child.value; } }
  replaceChildren() { this.children = []; this.value = ''; }
  querySelector(selector) { return this.children.find(n => '.' + n.className === selector); }
  remove() { this.parent.children = this.parent.children.filter(n => n !== this); }
}
const elements = Object.fromEntries(['token','load','project','status','tree'].map(id => [id, new Element(id === 'project' ? 'select' : 'div')]));
const html = readFileSync(new URL('../server/src/web/index.html', import.meta.url), 'utf8');
const script = html.split('<script>')[1].split('</script>')[0];
let failed = false;
const calls = [];
const context = {document: {getElementById: id => elements[id], createElement: tag => new Element(tag)}, fetch: async (path, options) => {
  calls.push({path, options});
  if (failed) return {ok:false,status:401};
  let data;
  if (path === '/api/v1/projects') data = {projects:['demo']};
  else if (path.endsWith('/tree')) data = {topics:[{topic_title:'Memory platform',cards:[{card_id:'card',title:'Transport',body:'<img src=x onerror=alert(1)>',rev:2,updated_at:'2026-01-01',sources:[{run_id:'original-run'}]}]}]};
  else data = {run:{source_client:'claude-code',captured_at:'2026-01-01',request:'Original request',response:'Original response'}};
  return {ok:true,json:async()=>data};
}};
runInNewContext(script, context);
await new Promise(resolve => setImmediate(resolve));
assert.equal(elements.tree.children.length, 1);
const details = elements.tree.children[0].children.find(n => n.tag === 'details');
assert.equal(details.children.find(n => n.tag === 'pre').textContent, '<img src=x onerror=alert(1)>');
await details.children.find(n => n.tag === 'button').onclick();
assert.match(details.querySelector('.run').textContent, /Original request/);
assert.match(details.querySelector('.run').textContent, /Original response/);
assert.ok(details.querySelector('.run').textContent.includes('\n\n请求\n'));
elements.token.value = 'synthetic-ui-token';
await elements.load.onclick();
assert.equal(calls.at(-1).options.headers.Authorization, 'Bearer synthetic-ui-token');
failed = true;
await elements.load.onclick();
assert.match(elements.status.textContent, /401/);
assert.ok(calls.every(c => !c.options.method || c.options.method === 'GET'));
console.log('PASS: UI project/tree/source rendering, inert content, auth and error handling');
