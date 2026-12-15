import {test} from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'

const html = readFileSync(new URL('../MAGS/ToolLibrary.html', import.meta.url), 'utf8')
const source = html.slice(html.indexOf('function withJobRouting('), html.indexOf('function sameFields('))
function open(rows, role) {
  const stub = {append(){}, setAttribute(){}, remove(){}, replaceChildren(){}}
  const page = {
    current:null, mobile:true, id:()=>stub, el:()=>stub, option(){}, title:role=>role,
    drawForm(){}, window:{scrollY:0, scrollTo(){}}
  }
  const openTool = vm.runInNewContext(source + '\nopenTool',page)
  openTool(rows,null,role)
  return page.current
}

test('a selected discipline requiring setup stays selected when another is available',()=>{
  const locked = {tool:'image_generate',role:'3d-modeling',available:false}
  const ready = {tool:'image_generate',role:'2d-ui-design',available:true}
  assert.equal(open([ready,locked],locked.role), locked)
  assert.equal(open([locked,ready]),ready)
})

test('explicit studio job discipline survives the automatic job router',()=>{
  const qa = {tool:'studio_job',role:'qa-telemetry',available:true,restrictions:{kind:['soak']}}
  const code = {...qa,role:'unity-systems',restrictions:{kind:['build']}}
  assert.equal(open([qa,code]).role,'auto')
  assert.equal(open([qa,code],qa.role),qa)
  assert.equal(open([qa,code],code.role),code)
})
