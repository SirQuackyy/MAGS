import {build} from 'esbuild'
import {mkdir,copyFile,writeFile,readFile,readdir} from 'node:fs/promises'
import {dirname,resolve} from 'node:path'
import {fileURLToPath} from 'node:url'
const root=dirname(fileURLToPath(import.meta.url))
const output=resolve(root,'../../ios/MAGS/AssetViewer')
const three=resolve(root,'node_modules/three')
await mkdir(output,{recursive:true})
await build({entryPoints:[resolve(root,'model.js')],bundle:true,minify:true,format:'iife',define:{'import.meta.url':'document.baseURI'},target:'safari17',legalComments:'eof',outfile:resolve(output,'model.js')})
for(const name of ['draco_wasm_wrapper.js','draco_decoder.wasm','draco_decoder.js']){
  await copyFile(resolve(three,'examples/jsm/libs/draco/gltf',name),resolve(output,name))
}
await build({entryPoints:[resolve(root,'media.js')],bundle:true,minify:true,format:'iife',target:'safari17',define:{'import.meta.url':'document.baseURI'},legalComments:'eof',outfile:resolve(output,'media.js')})
await copyFile(resolve(root,'media.html'),resolve(output,'media.html'))

const notices=[]
for(const file of (await readdir(resolve(root,'licenses'))).sort()){
  notices.push(file+"\n"+await readFile(resolve(root,'licenses',file),'utf8'))
}
for(const [pkg,file] of Object.entries({'three':'LICENSE','@tonejs/midi':'LICENSE.md','midi-file':'LICENSE.md','codec-parser':'LICENSE','@eshaz/web-worker':'LICENSE','simple-yenc':'LICENSE','array-flatten':'LICENSE'})){
  notices.push(pkg+"\n"+await readFile(resolve(root,'node_modules',pkg,file),'utf8'))
}
notices.push('WASM Audio Decoders by Ethan Halsall. The decoder JavaScript packages are distributed under MIT. https://github.com/eshaz/wasm-audio-decoders')
await writeFile(resolve(output,'Notices.txt'),notices.join('\n\n'))
