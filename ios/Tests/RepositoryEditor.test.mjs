// Run with node --test ios/Tests/RepositoryEditor.test.mjs
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'

const html=readFileSync(new URL('../MAGS/Repository.html',import.meta.url),'utf8')
const engine=html.slice(html.indexOf('function linesOf('),html.indexOf('function textInput('))
const {reconcileText,formatOf,updateText}=vm.runInNewContext(engine+'\n;({reconcileText,formatOf,updateText})',Object.create(null))
const merge=(...args)=>JSON.parse(JSON.stringify(reconcileText(...args)))
test('preserve independent edits, identical work, trailing newline and blank files',()=>{
 assert.equal(merge('a\nb\nc\n','ONE\nb\nc\n','a\nb\nTHREE\n').join(''),'ONE\nb\nTHREE\n')
 assert.equal(merge('a\nb\n','a\nB\n','A\nb\n').join(''),'A\nB\n')
 assert.equal(merge('a\nb\n','a\n','a\nb\nc\n').join(''),'a\nc\n')
 assert.equal(merge('','x','x').join(''),'x')
 assert.equal(merge('','x','').join(''),'x')
 assert.equal(merge('a\nb\n','a\nb','A\nb\n').join(''),'A\nb')
 assert.equal(merge('a\nb\nc\n','A\nb\nD\n','A\nb\nc\n').join(''),'A\nb\nD\n')
})
test('two distinct conflicts, a nested delete, and competing insertions remain decisions',()=>{
 const a=merge('a\nb\nc\n','A\nb\nC\n','X\nb\nZ\n')
 assert.deepEqual(a.filter(x=>typeof x==='object'),[
  {from:0,end:1,original:'a\n',mine:'A\n',latest:'X\n'},
  {from:2,end:3,original:'c\n',mine:'C\n',latest:'Z\n'}])
 assert.deepEqual(merge('a\nb\nc\n','','a\nB\nc\n')[0],{from:0,end:3,original:'a\nb\nc\n',mine:'',latest:'a\nB\nc\n'})
 assert.deepEqual(merge('','first','second')[0],{from:0,end:0,original:'',mine:'first',latest:'second'})
 const long='x\n'.repeat(5000)
 assert.equal(merge(long,'y\n'.repeat(4000),'z\n'.repeat(4000)).filter(x=>typeof x==='object').length,1)
})
test('text area round trip preserves UTF-8 BOM, Unicode, and existing line endings',()=>{
 for(const s of ['','\n','\r','\r\n','\uFEFFOne\r\nTwo\r\n','hi\r\n雪\n🍎','\uFEFF','no final LF']){
  assert.equal(updateText(s,formatOf(s).display),s)
 }
 assert.equal(updateText('\uFEFFhi\r\n雪\r\n','hi\napple\n'),'\uFEFFhi\r\napple\r\n')
 assert.equal(updateText('hi\r\n雪\n🍎','hello\n雪\napple'),'hello\r\n雪\napple')
})
test('unrelated edits at every pair of lines combine independently of device order',()=>{
 const base=Array.from({length:26},(_,i)=>'line-'+i+'\n')
 for(let a=0;a<base.length;a++)for(let b=0;b<base.length;b++){
  if(a===b)continue
  const x=[...base],y=[...base],both=[...base]
  x[a]=both[a]='mine\n';y[b]=both[b]='theirs\n'
  assert.equal(merge(base.join(''),x.join(''),y.join('')).join(''),both.join(''))
 }
})

